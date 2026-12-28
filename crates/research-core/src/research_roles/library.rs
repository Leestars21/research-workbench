//! Current personal-library proof and read-only recommendation history.
use super::{run::diary_snapshot, scoring};
use crate::{err, now, text, Core, CoreResult};
use regex::Regex;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashSet;

impl Core {
    pub(super) fn role_current_library(&self, run: &mut Value) {
        let role = run["configSnapshot"].clone();
        let request_id = text(run, "runId").to_string();
        let endpoint = self
            .zotero_base()
            .map(|url| url.to_string())
            .unwrap_or_default();
        let result = (|| -> CoreResult<Value> {
            let list = self.zotero_get_list("items/top", 20000, &request_id)?;
            let received = list.items.len();
            let complete = list.complete && !list.truncated && list.version.is_some();
            let identity = self.ensure_library_binding()?;
            let year_pattern = Regex::new(r"\d{4}").unwrap();
            let items = list.items.iter().filter(|item|!matches!(text(&item["data"],"itemType"),"attachment"|"note"|"annotation")).map(|item| {
                let data = &item["data"];
                let authors = data["creators"].as_array().into_iter().flatten().map(|creator|format!("{} {}",text(creator,"firstName"),text(creator,"lastName")).trim().to_string()).collect::<Vec<_>>();
                let year = year_pattern.find(text(data,"date")).and_then(|value|value.as_str().parse::<i64>().ok());
                json!({"id":format!("zotero-{}",text(item,"key")),"key":item["key"],"doi":data["DOI"],"title":data["title"],"authors":authors,"firstAuthorFamily":data["creators"][0]["lastName"],"year":year,"collections":data["collections"],"relations":data["relations"],"libraryIdentity":identity})
            }).collect::<Vec<_>>();
            Ok(
                json!({"items":items,"complete":complete,"inventoryVerified":complete,"libraryVersion":list.version,"libraryIdentity":identity,"libraryScope":"personal-users-0","checkedAt":now(),"source":"zotero-local-api","endpoint":endpoint,"pageCoverage":{"received":received,"total":if list.complete {json!(received)}else{Value::Null},"complete":list.complete,"truncated":list.truncated,"versionStable":list.complete && list.version.is_some()},"error":if list.version.is_none(){json!("响应缺少库版本号，不能证明当前库存完整")}else{Value::Null}}),
            )
        })();
        run["librarySnapshot"] = result.unwrap_or_else(|error|json!({"items":[],"complete":false,"inventoryVerified":false,"libraryScope":"personal-users-0","checkedAt":now(),"endpoint":endpoint,"source":"unavailable","error":error}));
        run["libraryAudit"] = json!({"scope":"personal-users-0","endpoint":endpoint,"checkedAt":run["librarySnapshot"]["checkedAt"],"libraryIdentity":run["librarySnapshot"]["libraryIdentity"],"libraryVersion":run["librarySnapshot"]["libraryVersion"],"pageCoverage":run["librarySnapshot"]["pageCoverage"],"inventoryVerified":run["librarySnapshot"]["inventoryVerified"],"error":run["librarySnapshot"]["error"],"existingAndSuspectedDefaultExcluded":true,"zoteroWritten":false});
        let scopes = role["libraryScopes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut scope_keys = HashSet::new();
        let mut scope_complete = scopes.is_empty();
        if !scopes.is_empty() {
            if let Ok(collections) = self.zotero_get_list("collections", 10000, &request_id) {
                scope_complete = collections.complete
                    && !collections.truncated
                    && collections.version.is_some()
                    && collections.version == run["librarySnapshot"]["libraryVersion"].as_i64();
                if scope_complete {
                    for collection in &collections.items {
                        let mut names = vec![text(&collection["data"], "name").to_string()];
                        let mut parent = text(&collection["data"], "parentCollection");
                        let mut seen = HashSet::new();
                        for _ in 0..40 {
                            if parent.is_empty() || !seen.insert(parent) {
                                break;
                            }
                            let Some(found) = collections
                                .items
                                .iter()
                                .find(|item| text(item, "key") == parent)
                            else {
                                scope_complete = false;
                                break;
                            };
                            names.push(text(&found["data"], "name").to_string());
                            parent = text(&found["data"], "parentCollection");
                        }
                        names.reverse();
                        let path = names.join("/").to_lowercase();
                        if scopes.iter().any(|scope| {
                            let wanted = text(scope, "path")
                                .replace('\\', "/")
                                .trim_matches('/')
                                .to_lowercase();
                            !wanted.is_empty()
                                && (path == wanted
                                    || (scope["include_descendants"] != false
                                        && path.starts_with(&format!("{wanted}/"))))
                        }) {
                            scope_keys.insert(text(collection, "key").to_string());
                        }
                    }
                }
            }
        }
        if !scope_complete {
            scope_keys.clear();
        }
        run["readingScopeSnapshot"] = json!({"complete":scope_complete,"libraryVersion":run["librarySnapshot"]["libraryVersion"],"requested":scopes,"matchedKeys":scope_keys,"checkedAt":now()});
        for paper in run["librarySnapshot"]["items"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            paper["inRoleScope"] = json!(paper["collections"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .any(|key| scope_keys.contains(key)));
        }
    }

    pub(super) fn role_verify_inventory_version(&self, run: &mut Value) -> bool {
        let result = (|| -> CoreResult<Value> {
            let version = run["librarySnapshot"]["libraryVersion"]
                .as_i64()
                .ok_or("本次未取得完整库版本")?;
            if run["librarySnapshot"]["complete"] != true
                || run["librarySnapshot"]["inventoryVerified"] == false
            {
                return Err("本次当前库存尚未完整核实，请先重新核验".into());
            }
            let endpoint = self.zotero_base()?.to_string();
            if !text(&run["librarySnapshot"], "endpoint").is_empty()
                && text(&run["librarySnapshot"], "endpoint") != endpoint
            {
                return Err("Zotero连接位置已改变，请重新核验当前库".into());
            }
            let response =
                self.zotero_api_response("items/top?limit=1&start=0", reqwest::Method::GET)?;
            if response.status != 200
                || response.version != Some(version)
                || response.total.is_none()
                || run["librarySnapshot"]["pageCoverage"]["total"]
                    .as_u64()
                    .is_some_and(|count| response.total != Some(count as usize))
            {
                return Err("Zotero库版本、数量或响应状态改变，原全库扫描不能证明此刻库存".into());
            }
            let identity = self.ensure_library_binding()?;
            if !text(&run["librarySnapshot"], "libraryIdentity").is_empty()
                && text(&run["librarySnapshot"], "libraryIdentity") != identity
            {
                return Err("Zotero库身份改变，请重新核验".into());
            }
            Ok(
                json!({"verified":true,"libraryVersion":version,"libraryIdentity":identity,"endpoint":endpoint,"total":response.total,"checkedAt":now(),"fullInventoryReused":true}),
            )
        })();
        match result {
            Ok(check) => {
                run["libraryAudit"]["finalVersionCheck"] = check;
                true
            }
            Err(error) => {
                run["libraryAudit"]["finalVersionCheck"] = json!({"verified":false,"error":error,"checkedAt":now(),"fullInventoryReused":false});
                run["librarySnapshot"]["inventoryVerified"] = json!(false);
                run["librarySnapshot"]["complete"] = json!(false);
                run["review"]["staleAfterLibraryRefresh"] = json!(true);
                let role = run["configSnapshot"].clone();
                let mut items = run["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|paper| scoring::screen(paper, &role, run))
                    .collect::<Vec<_>>();
                run["quota"] = scoring::select(&mut items, &role);
                run["items"] = json!(items);
                run["outputsStale"] = json!(run["outputs"].is_array());
                false
            }
        }
    }

    pub(super) fn role_history_snapshot(&self, run: &Value) -> CoreResult<Value> {
        let mut records = Vec::new();
        let mut sources = Vec::new();
        for file in run["configurationSnapshot"]["inputFiles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|file| file["kind"] == "history" && file["parseStatus"] == "json")
        {
            let value: Value = serde_json::from_str(text(file, "text"))
                .map_err(|error| err("历史调研资料解析", error))?;
            sources.push(json!({"id":file["id"],"path":file["path"],"sha256":file["sha256"],"readOnly":true}));
            for (key, state) in [
                ("candidates", "previously-recommended"),
                ("pending_candidates", "historical-pending"),
                (
                    "recorded_background_excluded_from_new_main_recommendations",
                    "diary-recorded",
                ),
                (
                    "other_excluded_or_unverified_leads",
                    "historical-excluded-or-unverified",
                ),
                ("items", "historical-record"),
                ("user_decisions", "user-decision"),
                ("decisions", "user-decision"),
            ] {
                for paper in value[key].as_array().into_iter().flatten() {
                    let mut record = paper.clone();
                    record["historyState"] = json!(state);
                    record["historySource"] = file["id"].clone();
                    if text(&record, "doi").is_empty() {
                        record["doi"] = paper["canonical_doi"].clone();
                    }
                    let label = if text(paper, "user_label").is_empty() {
                        text(paper, "label")
                    } else {
                        text(paper, "user_label")
                    };
                    record["explicitUserExcluded"] = json!(
                        matches!(label, "skip" | "skipped" | "exclude" | "excluded")
                            && (key == "user_decisions"
                                || key == "decisions"
                                || label == "skip"
                                || label == "skipped")
                    );
                    records.push(record);
                }
            }
            if let Some(papers) = value.as_array() {
                for paper in papers {
                    let mut record = paper.clone();
                    record["historyState"] = json!("historical-record");
                    record["historySource"] = file["id"].clone();
                    record["explicitUserExcluded"] =
                        json!(matches!(text(paper, "user_label"), "skip" | "skipped"));
                    records.push(record);
                }
            }
        }
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut query = db
            .prepare(
                "SELECT data FROM discovery_runs WHERE id<>?1 ORDER BY started_at DESC LIMIT 2001",
            )
            .map_err(|error| err("调研历史快照", error))?;
        let rows = query
            .query_map([text(run, "runId")], |row| row.get::<_, String>(0))
            .map_err(|error| err("调研历史快照", error))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| err("调研历史快照", error))?;
        let complete = rows.len() <= 2000;
        for raw in rows.iter().take(2000) {
            let saved: Value =
                serde_json::from_str(raw).map_err(|error| err("调研历史记录", error))?;
            if saved["mode"] != "role" {
                continue;
            }
            for paper in saved["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|paper| {
                    paper["selected"] == true || paper["userDecision"]["action"] == "exclude"
                        || saved["reads"].as_array().into_iter().flatten().any(|read| {
                            read["paperId"] == paper["id"] && read["status"] == "completed"
                        })
                })
            {
                let mut record = paper.clone();
                record["explicitUserExcluded"] = json!(paper["userDecision"]["action"] == "exclude");
                record["historyState"] = json!(if paper["selected"] == true {
                    "previously-recommended"
                } else {
                    "historical-reading"
                });
                record["historySource"] = saved["runId"].clone();
                record["readPreviously"] = json!(saved["reads"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|read| read["paperId"] == paper["id"]
                        && read["status"] == "completed"
                        && read["truncated"] != true
                        && read["outputTruncated"] != true));
                records.push(record);
            }
        }
        Ok(
            json!({"complete":complete,"items":records,"sources":sources,"readOnly":true,"checkedAt":now(),"diaryRecordedDoesNotMeanRead":true}),
        )
    }

    pub(super) fn role_library_refresh(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.role_run(args)?;
        let previous_state = run["state"].clone();
        if run["state"] == "running"
            || run["state"] == "cancelled"
            || run["review"]["status"] == "generating"
            || run["reads"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|read| read["status"] == "generating")
        {
            return Err("当前任务尚在执行或已取消，请先结束当前步骤或明确恢复任务".into());
        }
        {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let claimed = db
                .execute(
                    "UPDATE discovery_runs SET state='running' WHERE id=?1 AND state=?2",
                    params![text(&run, "runId"), text(&run, "state")],
                )
                .map_err(|error| err("当前库存重查锁", error))?;
            if claimed != 1 {
                return Err("任务状态已变化，请刷新后再核验库存".into());
            }
        }
        if !run["libraryHistory"].is_array() {
            run["libraryHistory"] = json!([]);
        }
        let previous = run["librarySnapshot"].clone();
        run["libraryHistory"].as_array_mut().unwrap().push(previous);
        self.role_current_library(&mut run);
        run["historySnapshot"] = self.role_history_snapshot(&run).unwrap_or_else(|error|json!({"complete":false,"items":[],"error":error,"readOnly":true}));
        run["diarySnapshot"] = diary_snapshot(text(&run["configSnapshot"], "diaryPath"));
        let role = run["configSnapshot"].clone();
        let before_selected = run["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|paper| paper["selected"] == true)
            .map(|paper| paper["id"].clone())
            .collect::<HashSet<_>>();
        let mut items = run["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|paper| scoring::screen(paper, &role, &run))
            .collect::<Vec<_>>();
        run["quota"] = scoring::select(&mut items, &role);
        let after_selected = items
            .iter()
            .filter(|paper| paper["selected"] == true)
            .map(|paper| paper["id"].clone())
            .collect::<HashSet<_>>();
        let expected = run["review"]["selectedCandidateIds"]
            .as_array()
            .map(|ids| ids.iter().cloned().collect::<HashSet<_>>())
            .unwrap_or(before_selected);
        if expected != after_selected {
            run["review"]["staleAfterLibraryRefresh"] = json!(true);
            run["review"]["standardOutputsComplete"] = json!(false);
        } else if run["librarySnapshot"]["inventoryVerified"] == true
            && run["review"]["sectionsValidated"] == true
        {
            run["review"]["staleAfterLibraryRefresh"] = json!(false);
            run["review"]["standardOutputsComplete"] = json!(true);
        }
        run["items"] = json!(items);
        run["state"] = previous_state;
        run["libraryRefreshedAt"] = json!(now());
        run["outputsStale"] = json!(run["outputs"].is_array());
        self.save_role_run(&run)?;
        self.role_candidate_snapshot(args)
    }
}
