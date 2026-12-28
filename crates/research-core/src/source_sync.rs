//! Complete, versioned Zotero cache commits. No remote write operation is implemented here.

use crate::{err, id, now, text, zotero, Core, CoreResult};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const ITEM_CAP: usize = 50_000;
const RECONCILE_SECONDS: i64 = 600;

impl Core {
    pub(crate) fn zotero_capabilities(&self) -> CoreResult<Value> {
        let read = self.zotero_api_response("items?limit=1", reqwest::Method::GET)?;
        let incremental = self.zotero_api_response(
            &format!("items?since={}&limit=1", read.version.unwrap_or(0)),
            reqwest::Method::GET,
        )?;
        let deleted = self.zotero_api_response("deleted?since=0", reqwest::Method::GET)?;
        let options = self.zotero_api_response("items", reqwest::Method::OPTIONS)?;
        let key = read
            .value
            .as_array()
            .and_then(|items| items.first())
            .map(|item| text(item, "key"))
            .filter(|key| zotero::valid_key(key));
        let item_options = match key {
            Some(key) => self
                .zotero_api_response(&format!("items/{key}"), reqwest::Method::OPTIONS)
                .ok(),
            None => None,
        };
        let child = match key {
            Some(key) => self
                .zotero_api_response(
                    &format!("items/{key}/children?limit=1"),
                    reqwest::Method::GET,
                )
                .ok(),
            None => None,
        };
        let notes =
            self.zotero_api_response("items?itemType=note&limit=1", reqwest::Method::GET)?;
        let annotations =
            self.zotero_api_response("items?itemType=annotation&limit=1", reqwest::Method::GET)?;
        let advertised_create = options
            .allow
            .iter()
            .any(|method| method.eq_ignore_ascii_case("POST"));
        let advertised_update = item_options.as_ref().is_some_and(|result| {
            result
                .allow
                .iter()
                .any(|method| method.eq_ignore_ascii_case("PUT"))
        });
        let advertised_delete = item_options.as_ref().is_some_and(|result| {
            result
                .allow
                .iter()
                .any(|method| method.eq_ignore_ascii_case("DELETE"))
        });
        let capability = |status: u16| json!({"status":if (200..300).contains(&status){"supported"}else if status==404||status==405{"not-supported"}else if status==401||status==403{"authorization-required"}else{"unavailable"},"httpStatus":status,"verification":"read-only-probe"});
        let mut incremental_capability = capability(incremental.status);
        let parameter_verified = read.version.is_some()
            && incremental
                .value
                .as_array()
                .is_some_and(|items| items.is_empty())
            && incremental.total.unwrap_or(0) == 0;
        incremental_capability["parameterVerified"] = json!(parameter_verified);
        if (200..300).contains(&incremental.status) && !parameter_verified {
            incremental_capability["status"] = json!("unverified-parameter");
        }
        let write = |advertised: bool| json!({"status":if advertised{"advertised"}else{"unverified"},"verification":"OPTIONS Allow only; real write not performed","authorized":false});
        let object_read = |response: &zotero::ApiResponse, kind: &str| {
            let found = response.value.as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|item| text(&item["data"], "itemType") == kind)
            });
            json!({"status":if (200..300).contains(&response.status) && found{"supported"}else if (200..300).contains(&response.status){"unverified-no-object"}else{"unavailable"},"httpStatus":response.status,"verification":if found{"read-only-object-probe"}else{"list endpoint only; no matching object verified"}})
        };
        let base = self.zotero_base()?;
        let info = self
            .local_http
            .get(base.join("api/").map_err(|e| err("Zotero能力地址", e))?)
            .timeout(std::time::Duration::from_secs(3))
            .send()
            .ok();
        let version = info
            .as_ref()
            .and_then(|response| response.headers().get("x-zotero-version"))
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let public_info = info
            .and_then(|response| response.json::<Value>().ok())
            .unwrap_or(Value::Null);
        let conditional = public_info["supportsVersionChecking"].as_bool();
        Ok(json!({
            "library":self.zotero_library_identity(),"libraryIdentity":self.ensure_library_binding()?,"version":version,
            "metadataRead":capability(read.status),"childrenRead":child.as_ref().map(|r|capability(r.status)),
            "incrementalRead":incremental_capability,"deletionsRead":capability(deleted.status),
            "serverVersion":read.version,"notes":{"read":object_read(&notes,"note"),"create":write(advertised_create),"update":write(advertised_update)},
            "annotations":{"read":object_read(&annotations,"annotation"),"create":write(advertised_create),"update":write(advertised_update),"delete":write(advertised_delete)},
            "conditionalUpdate":{"status":match conditional{Some(true)=>"advertised",Some(false)=>"not-supported",None=>"unverified"},"verification":"public API info only; conditional write not performed"},
            "writeAuthorization":{"authorized":false,"mechanism":if public_info["writesEnabled"].is_boolean(){"advertised-local-api"}else{"unverified"}},
            "allowedMethods":options.allow,"mode":"read-only","checkedAt":now(),
            "deletionFallback":"complete-library-key-reconciliation","groupLibraries":"not-supported"
        }))
    }

    pub(crate) fn zotero_sync_status(&self) -> CoreResult<Value> {
        let library = self.ensure_library_binding()?;
        let (version, mut state) = self.read_sync_state(&library)?;
        state["libraryIdentity"] = json!(library);
        state["checkpoint"] = json!(version);
        Ok(state)
    }

    pub(crate) fn zotero_sync_pause(&self, paused: bool) -> CoreResult<Value> {
        let library = self.ensure_library_binding()?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| err("同步暂停事务", e))?;
        let (version, mut state) = read_sync_state_in(&tx, &library)?;
        state["paused"] = json!(paused);
        state["status"] = json!(if paused { "paused" } else { "idle" });
        state["operationId"] = Value::Null;
        write_sync_state(&tx, &library, version, &state)?;
        tx.commit().map_err(|e| err("同步暂停提交", e))?;
        Ok(json!({"libraryIdentity":library,"checkpoint":version,"state":state,"paused":paused}))
    }

    pub(crate) fn zotero_sync(&self, args: &Value) -> CoreResult<Value> {
        let scope = text(args, "libraryScope");
        if !scope.is_empty() && !matches!(scope, "personal" | "personal-users-0")
            || args
                .get("groupId")
                .is_some_and(|value| !value.is_null() && value != "")
            || args["libraryId"].as_u64().is_some_and(|value| value > 1)
        {
            return Err("Zotero同步当前仅支持个人库；未把群组请求改为个人库结果".into());
        }
        let request_id = text(args, "requestId");
        let operation = id("sync");
        let mut library = self.ensure_library_binding()?;
        let (_, state) = self.read_sync_state(&library)?;
        if state["paused"] == true && args["manual"] != true {
            return Ok(json!({"status":"paused","state":state}));
        }
        if self.cancelled(request_id) {
            self.cancel_finish(request_id);
            return Ok(
                json!({"status":"cancelled","checkpoint":state["checkpoint"],"operationId":operation}),
            );
        }
        if args["force"] != true
            && chrono::DateTime::parse_from_rfc3339(text(&state, "nextRetryAt"))
                .is_ok_and(|at| at > chrono::Utc::now())
        {
            return Ok(json!({"status":"waiting-retry","state":state}));
        }
        // Identify the running instance before selecting its persisted checkpoint.
        let probe = match self.zotero_api_response("items?limit=1", reqwest::Method::GET) {
            Ok(probe) => probe,
            Err(error) => {
                self.sync_failure(&library, "", "", &error, args["manual"] == true)?;
                self.cancel_finish(request_id);
                return Ok(
                    json!({"status":"failed","error":error,"checkpoint":self.read_sync_state(&library)?.0,"source":"cache"}),
                );
            }
        };
        if let Err(error) = zotero::require_success(probe.status) {
            self.sync_failure(&library, "", "", &error, args["manual"] == true)?;
            self.cancel_finish(request_id);
            return Ok(
                json!({"status":"failed","error":error,"checkpoint":self.read_sync_state(&library)?.0,"source":"cache"}),
            );
        }
        library = self.ensure_library_binding()?;
        let checkpoint = {
            let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let tx = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|e| err("同步登记", e))?;
            let (version, mut state) = read_sync_state_in(&tx, &library)?;
            if state["paused"] == true && args["manual"] != true {
                return Ok(json!({"status":"paused","state":state}));
            }
            state["status"] = json!("running");
            state["operationId"] = json!(operation);
            state["startedAt"] = json!(now());
            write_sync_state(&tx, &library, version, &state)?;
            tx.commit().map_err(|e| err("同步登记提交", e))?;
            version
        };
        let outcome =
            self.sync_collect_commit(args, &library, &operation, checkpoint, probe.version);
        let was_cancelled = self.cancelled(request_id);
        self.cancel_finish(request_id);
        match outcome {
            Ok(result) => Ok(result),
            Err(error) => {
                let cancelled = was_cancelled || error.contains("已取消");
                self.sync_failure(
                    &library,
                    &operation,
                    if cancelled { "cancelled" } else { "" },
                    &error,
                    args["manual"] == true,
                )?;
                Ok(
                    json!({"status":if cancelled{"cancelled"}else{"failed"},"error":error,"checkpoint":self.read_sync_state(&library)?.0,"operationId":operation,"source":"cache"}),
                )
            }
        }
    }

    fn read_sync_state(&self, library: &str) -> CoreResult<(i64, Value)> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        read_sync_state_in(&db, library)
    }

    fn sync_failure(
        &self,
        library: &str,
        operation: &str,
        cancelled: &str,
        error: &str,
        manual: bool,
    ) -> CoreResult<()> {
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| err("同步失败记录", e))?;
        let (version, mut state) = read_sync_state_in(&tx, library)?;
        if (!operation.is_empty() && text(&state, "operationId") != operation)
            || state["paused"] == true && !manual
        {
            return Ok(());
        }
        let failures = state["failureCount"]
            .as_u64()
            .unwrap_or(0)
            .saturating_add(1);
        let delay = (1u64 << failures.min(8)).min(300);
        state["status"] = json!(if cancelled.is_empty() {
            "failed"
        } else {
            "cancelled"
        });
        state["lastError"] = json!(error);
        state["failureCount"] = json!(failures);
        state["nextRetryAt"] =
            json!((chrono::Utc::now() + chrono::Duration::seconds(delay as i64)).to_rfc3339());
        write_sync_state(&tx, library, version, &state)?;
        tx.commit().map_err(|e| err("同步失败提交", e))
    }

    fn sync_collect_commit(
        &self,
        args: &Value,
        library: &str,
        operation: &str,
        checkpoint: i64,
        observed_version: Option<i64>,
    ) -> CoreResult<Value> {
        let request_id = text(args, "requestId");
        if observed_version.is_some_and(|version| version < checkpoint) {
            return Err(
                "Zotero库版本低于保存的检查点，可能恢复了旧库；未以旧版本覆盖缓存，请核对库与备份"
                    .into(),
            );
        }
        let incremental = checkpoint > 0 && observed_version.is_some();
        let path = if incremental {
            format!("items?since={checkpoint}")
        } else {
            "items".into()
        };
        let response = self.zotero_get_list(&path, ITEM_CAP, request_id)?;
        if response.truncated {
            return Err("Zotero同步条目超过读取上限，检查点未推进".into());
        }
        require_same_version(observed_version, response.version)?;
        let version = response.version;
        let mut items = response.items;
        let collections = self.zotero_get_list("collections", 10_000, request_id)?;
        if collections.truncated {
            return Err("Zotero分类响应不完整，检查点未推进".into());
        }
        require_same_version(version, collections.version)?;
        if self.cancelled(request_id) {
            return Err("Zotero同步已取消，检查点保留".into());
        }
        let deletions =
            self.zotero_api_response(&format!("deleted?since={checkpoint}"), reqwest::Method::GET)?;
        let mut removed = HashSet::new();
        let mut deletion_method = "not-checked";
        let mut reconciled = false;
        if (200..300).contains(&deletions.status) {
            require_same_version(version, deletions.version)?;
            let keys = deletions.value["items"]
                .as_array()
                .ok_or("Zotero删除响应缺少 items 数组，未推进检查点")?;
            for key in keys {
                let key = key
                    .as_str()
                    .filter(|key| zotero::valid_key(key))
                    .ok_or("Zotero删除响应包含无效 key")?;
                removed.insert(key.to_string());
            }
            deletion_method = "deleted-endpoint";
        } else if deletions.status == 404 || deletions.status == 405 {
            let (_, state) = self.read_sync_state(library)?;
            let due = chrono::DateTime::parse_from_rfc3339(text(&state, "lastReconciledAt"))
                .map(|at| {
                    chrono::Utc::now().signed_duration_since(at).num_seconds() >= RECONCILE_SECONDS
                })
                .unwrap_or(true);
            if !incremental || due || args["reconcile"] == true {
                let keys = if !incremental {
                    items
                        .iter()
                        .map(|item| text(item, "key").to_string())
                        .collect()
                } else {
                    let versions =
                        self.zotero_api_response("items?format=versions", reqwest::Method::GET)?;
                    if versions.status == 200 && versions.value.is_object() {
                        require_same_version(version, versions.version)?;
                        let map = versions.value.as_object().unwrap();
                        if map.len() > ITEM_CAP
                            || versions.total.is_some_and(|total| total != map.len())
                            || map.iter().any(|(key, revision)| {
                                !zotero::valid_key(key) || revision.as_i64().is_none()
                            })
                        {
                            return Err("Zotero完整键集合不完整或格式无效，未据此标记删除".into());
                        }
                        map.keys().cloned().collect::<HashSet<_>>()
                    } else if versions.status == 404
                        || versions.status == 405
                        || versions.status == 200
                    {
                        let full = self.zotero_get_list("items", ITEM_CAP, request_id)?;
                        if full.truncated {
                            return Err("Zotero完整核对达到上限，未据此标记删除".into());
                        }
                        require_same_version(version, full.version)?;
                        let keys = full
                            .items
                            .iter()
                            .map(|item| text(item, "key").to_string())
                            .collect();
                        items = full.items;
                        keys
                    } else {
                        zotero::require_success(versions.status)?;
                        unreachable!()
                    }
                };
                let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
                let mut statement=db.prepare("SELECT zotero_key,metadata FROM papers WHERE zotero_key<>'' UNION ALL SELECT key,data FROM attachments").map_err(|e|err("同步已知键",e))?;
                let known = statement
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                    .map_err(|e| err("同步已知键", e))?;
                for row in known {
                    let (key, data) = row.map_err(|e| err("同步已知键", e))?;
                    let data: Value =
                        serde_json::from_str(&data).map_err(|e| err("同步已知键JSON", e))?;
                    if !text(&data, "libraryIdentity").is_empty()
                        && data["libraryIdentity"] != library
                    {
                        return Err(
                            "同步缓存中存在其他库的条目，请使用独立工作区；未覆盖或删除历史库内容"
                                .into(),
                        );
                    }
                    if !keys.contains(&key) {
                        removed.insert(key);
                    }
                }
                deletion_method = "complete-key-reconciliation";
                reconciled = true;
            } else {
                deletion_method = "reconciliation-scheduled";
            }
        } else {
            zotero::require_success(deletions.status)?;
        }
        if self.cancelled(request_id) {
            return Err("Zotero同步已取消，检查点保留".into());
        }
        // Parents of new attachment changes must be known before the one database transaction.
        let mut parents = HashSet::new();
        for item in &items {
            if !matches!(text(&item["data"], "itemType"), "attachment" | "note") {
                continue;
            }
            let parent = text(&item["data"], "parentItem");
            if !parent.is_empty() {
                parents.insert(parent.to_string());
            }
        }
        for parent in parents {
            if items.iter().any(|item| item["key"] == parent) {
                continue;
            }
            let known = self
                .db
                .lock()
                .map_err(|_| "SQLite锁失效".to_string())?
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM papers WHERE zotero_key=?1)",
                    [&parent],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(|e| err("同步父文献", e))?;
            if !known {
                let parent_response =
                    self.zotero_api_response(&format!("items/{parent}"), reqwest::Method::GET)?;
                zotero::require_success(parent_response.status)?;
                // A single-object header is that object's clientVersion, not the library
                // checkpoint. The final list probe still confirms the library snapshot.
                if version
                    .zip(parent_response.version)
                    .is_some_and(|(library, item)| item > library)
                {
                    return Err("Zotero父条目读取期间版本发生变化，未推进检查点".into());
                }
                items.push(parent_response.value);
            }
        }
        // Resolve linked-file locations before taking the database transaction lock,
        // and before the final Zotero version check.
        self.resolve_zotero_file_urls(&mut items)?;
        let final_probe = self.zotero_api_response("items?limit=1", reqwest::Method::GET)?;
        zotero::require_success(final_probe.status)?;
        require_same_version(version, final_probe.version)?;
        if self.ensure_library_binding()? != library {
            return Err("同步期间库身份发生变化，未提交响应".into());
        }
        let data_dir = self.zotero_data_dir();
        let mut changed_papers = Vec::new();
        let mut journal_papers = Vec::new();
        let mut changed_attachments = Vec::new();
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| err("增量同步事务", e))?;
        let (current_version, mut state) = read_sync_state_in(&tx, library)?;
        if current_version != checkpoint
            || text(&state, "operationId") != operation
            || state["paused"] == true && args["manual"] != true
        {
            return Ok(
                json!({"status":"superseded","checkpoint":current_version,"operationId":operation}),
            );
        }
        if self.cancelled(request_id) {
            return Err("Zotero同步已取消，检查点保留".into());
        }
        let mut added = 0usize;
        let mut updated = 0usize;
        let mut attachment_changes = 0usize;
        let mut note_changes = 0usize;
        let mut collection_changes = 0usize;
        let mut removed_count = 0usize;
        for item in items.iter().filter(|item| {
            !matches!(
                text(&item["data"], "itemType"),
                "attachment" | "note" | "annotation"
            ) && text(&item["data"], "parentItem").is_empty()
        }) {
            let mut paper = zotero::project_paper(item);
            paper["libraryIdentity"] = json!(library);
            let previous = zotero::cached_paper_for_zotero(&tx,&paper)?;
            let changed = match previous {
                None => {added+=1;true},
                Some((_,previous,_,_)) => {
                    let old:Value=serde_json::from_str(&previous).map_err(|error|err("文献变化计数",error))?;
                    if old["version"].as_i64().zip(paper["version"].as_i64()).is_some_and(|(old,new)|old>new) {continue;}
                    let snapshot=old["sourceMetadata"]["zotero-local-api"].as_object();
                    let changed = old["zoteroStatus"]=="deleted" || paper.as_object().unwrap().iter().filter(|(key,_)|key.as_str()!="source").any(|(key,value)| {
                        let previous=snapshot.and_then(|snapshot|snapshot.get(key)).or_else(||old.get(key)).unwrap_or(&Value::Null);
                        if key=="doi" {crate::normalized_doi(previous.as_str().unwrap_or(""))!=crate::normalized_doi(value.as_str().unwrap_or(""))}else{previous!=value}
                    });
                    if changed {updated+=1;} changed
                }
            };
            if changed {let paper=zotero::save_zotero_paper_in(&tx,paper)?;journal_papers.push(paper["id"].clone());changed_papers.push(paper["id"].clone());}
        }
        let mut children = HashMap::<String, Vec<Value>>::new();
        for item in &items {
            if !matches!(text(&item["data"], "itemType"), "attachment" | "note") {
                continue;
            }
            let parent = text(&item["data"], "parentItem");
            if parent.is_empty() {
                continue;
            }
            let paper_id: Option<String> = tx
                .query_row("SELECT id FROM papers WHERE zotero_key=?1", [parent], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(|e| err("同步子条目父身份", e))?;
            if let Some(paper_id) = paper_id {
                if let Some(child) =
                    zotero::project_child(item, &paper_id, library, data_dir.as_deref())
                {
                    let previous:Option<String>=tx.query_row("SELECT data FROM attachments WHERE key=?1",[text(&child,"key")],|row|row.get(0)).optional().map_err(|error|err("附件变化计数",error))?;
                    if previous.as_deref().and_then(|data|serde_json::from_str::<Value>(data).ok()).as_ref()==Some(&child) {continue;}
                    if text(&child, "itemType") == "attachment" {
                        attachment_changes+=1;
                        changed_attachments
                            .push(json!({"paperId":paper_id,"attachmentKey":child["key"]}));
                    } else {note_changes+=1;}
                    if !changed_papers.iter().any(|id|id.as_str()==Some(&paper_id)) {changed_papers.push(json!(paper_id));}
                    children.entry(paper_id).or_default().push(child);
                }
            }
        }
        for (paper, values) in children {
            zotero::cache_children(&tx, library, &paper, &values, version, false)?;
        }
        let collection_values = collections
            .items
            .iter()
            .map(|item| zotero::project_collection(item, library))
            .collect::<Vec<_>>();
        for collection in &collection_values {
            let old:Option<String>=tx.query_row("SELECT data FROM collections WHERE key=?1",[text(collection,"key")],|row|row.get(0)).optional().map_err(|error|err("分类变化计数",error))?;
            if old.as_deref().and_then(|data|serde_json::from_str::<Value>(data).ok()).as_ref()!=Some(collection) {collection_changes+=1;}
        }
        zotero::cache_collections(&tx, library, &collection_values, version, true)?;
        for key in &removed {
            let known:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM papers WHERE zotero_key=?1 AND json_extract(metadata,'$.zoteroStatus') IS NOT 'deleted') OR EXISTS(SELECT 1 FROM attachments WHERE key=?1)",[key],|row|row.get(0)).map_err(|error|err("移除条目计数",error))?;
            if known {removed_count+=1;}
            mark_removed_item(&tx, library, key, version)?;
        }
        state["status"] = json!(if version.is_some() {
            "synced"
        } else {
            "version-unavailable"
        });
        state["failureCount"] = json!(0);
        state["lastError"] = Value::Null;
        state["nextRetryAt"] = Value::Null;
        state["lastSyncedAt"] = json!(now());
        state["deletionMethod"] = json!(deletion_method);
        state["incremental"] = json!(incremental);
        state["itemsProcessed"] = json!(items.len());
        state["collectionsProcessed"] = json!(collection_values.len());
        state["removedKeys"] = json!(removed);
        let counts=json!({"added":added,"updated":updated,"removed":removed_count,"attachments":attachment_changes,"notes":note_changes,"collections":collection_changes});
        state["lastCounts"]=counts.clone();
        if reconciled {
            state["lastReconciledAt"] = json!(now());
        }
        let next = version.unwrap_or(checkpoint);
        write_sync_state(&tx, library, next, &state)?;
        if self.cancelled(request_id) {
            return Err("Zotero同步已取消，检查点保留".into());
        }
        tx.commit().map_err(|e| err("增量同步提交", e))?;
        drop(db);
        let mut checks = Vec::new();
        for attachment in args["attachments"].as_array().into_iter().flatten() {
            let mut check = attachment.clone();
            check["forceHash"] = json!(true);
            checks.push(match self.source_check(&check) {
                Ok(result) => result,
                Err(error) => json!({"usable":false,"error":error}),
            });
        }
        Ok(
            json!({"status":state["status"],"libraryIdentity":library,"checkpoint":next,"previousCheckpoint":checkpoint,"operationId":operation,"state":state,"counts":counts,"changedPaperIds":changed_papers,"journalPaperIds":journal_papers,"changedAttachments":changed_attachments,"removedKeys":removed,"sourceChecks":checks,"source":"zotero-local-api"}),
        )
    }
}

fn require_same_version(expected: Option<i64>, actual: Option<i64>) -> CoreResult<()> {
    if expected != actual {
        return Err("Zotero同步：读取期间服务端库版本变化或丢失，未推进检查点；请稍后重试".into());
    }
    Ok(())
}

fn read_sync_state_in(db: &rusqlite::Connection, library: &str) -> CoreResult<(i64, Value)> {
    let row: Option<(i64, String)> = db
        .query_row(
            "SELECT version,data FROM zotero_sync_state WHERE library_identity=?1",
            [library],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| err("同步检查点", e))?;
    match row {
        Some((version, data)) => Ok((
            version,
            serde_json::from_str(&data).map_err(|e| err("同步状态JSON", e))?,
        )),
        None => Ok((
            0,
            json!({"status":"idle","paused":false,"checkpoint":0,"failureCount":0}),
        )),
    }
}

fn write_sync_state(
    db: &rusqlite::Connection,
    library: &str,
    version: i64,
    state: &Value,
) -> CoreResult<()> {
    let mut state = state.clone();
    state["checkpoint"] = json!(version);
    state["libraryIdentity"] = json!(library);
    db.execute("INSERT INTO zotero_sync_state(library_identity,version,data,updated_at) VALUES(?1,?2,?3,?4) ON CONFLICT(library_identity) DO UPDATE SET version=excluded.version,data=excluded.data,updated_at=excluded.updated_at",params![library,version,state.to_string(),now()]).map_err(|e|err("同步状态保存",e))?;
    Ok(())
}

fn mark_removed_item(
    db: &rusqlite::Connection,
    library: &str,
    key: &str,
    version: Option<i64>,
) -> CoreResult<()> {
    let attachment: Option<(String, String)> = db
        .query_row(
            "SELECT paper_id,data FROM attachments WHERE key=?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| err("删除附件核对", e))?;
    if let Some((paper, data)) = attachment {
        let data: Value = serde_json::from_str(&data).map_err(|e| err("删除附件核对JSON", e))?;
        if !text(&data, "libraryIdentity").is_empty() && data["libraryIdentity"] != library {
            return Err("删除核对库身份不一致，未移除其他库缓存".into());
        }
        if !version
            .zip(data["version"].as_i64())
            .is_some_and(|(incoming, old)| incoming < old)
        {
            super::mark_source_in(db, library, &paper, key, "deleted")?;
            db.execute("DELETE FROM attachments WHERE key=?1", [key])
                .map_err(|e| err("删除附件缓存", e))?;
        }
    }
    let paper: Option<(String, String)> = db
        .query_row(
            "SELECT id,metadata FROM papers WHERE zotero_key=?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| err("删除文献核对", e))?;
    if let Some((id, data)) = paper {
        let mut data: Value =
            serde_json::from_str(&data).map_err(|e| err("删除文献核对JSON", e))?;
        if !text(&data, "libraryIdentity").is_empty() && data["libraryIdentity"] != library {
            return Err("删除文献核对库身份不一致，未覆盖历史资料".into());
        }
        if !version
            .zip(data["version"].as_i64())
            .is_some_and(|(incoming, old)| incoming < old)
        {
            data["zoteroStatus"] = json!("deleted");
            data["zoteroStatusAt"] = json!(now());
            db.execute(
                "UPDATE papers SET metadata=?1 WHERE id=?2",
                params![data.to_string(), id],
            )
            .map_err(|e| err("删除文献状态保存", e))?;
            let mut stmt = db
                .prepare("SELECT key FROM attachments WHERE paper_id=?1")
                .map_err(|e| err("删除文献附件", e))?;
            let keys = stmt
                .query_map([&id], |r| r.get::<_, String>(0))
                .map_err(|e| err("删除文献附件", e))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| err("删除文献附件", e))?;
            drop(stmt);
            for key in keys {
                super::mark_source_in(db, library, &id, &key, "deleted")?;
            }
        }
    }
    Ok(())
}
