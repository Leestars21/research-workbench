//! Read-only inventory of every locally synchronized paper, including papers without a
//! summary. Filtering and ordering happen before pagination; scanning never calls a model.
use crate::{err, text, Core, CoreResult};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Storage timestamps also change when notes or conversations are linked. Generation
/// order uses only the run's creation, retry and actual step timestamps.
fn generation_timestamp(run: &Value) -> i64 {
    let own = ["createdAt", "retriedAt", "finishedAt"].into_iter().filter_map(|field| run[field].as_str());
    let steps = run["steps"].as_array().into_iter().flatten().flat_map(|step| [step["startedAt"].as_str(),step["finishedAt"].as_str()]).flatten();
    own.chain(steps).filter_map(|value|chrono::DateTime::parse_from_rfc3339(value).ok()).map(|value|value.timestamp_millis()).max().unwrap_or(0)
}

fn summary_timestamp(summary: &Value) -> i64 {
    chrono::DateTime::parse_from_rfc3339(text(summary,"createdAt")).map(|value|value.timestamp_millis()).unwrap_or(0)
}

impl Core {
    pub(super) fn summary_library(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let read = |sql: &str| -> CoreResult<Vec<Value>> {
            let mut statement = db.prepare(sql).map_err(|error| err("总结文献清单", error))?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))
                .map_err(|error| err("总结文献清单", error))?;
            rows.map(|row| {
                let data = row.map_err(|error| err("总结文献清单", error))?;
                serde_json::from_str(&data).map_err(|error| err("总结文献记录", error))
            }).collect()
        };
        let collections = read("SELECT data FROM collections ORDER BY key")?;
        let sync = read("SELECT data FROM zotero_sync_state WHERE library_identity=COALESCE((SELECT json_extract(value,'$.identity') FROM settings WHERE key='zoteroLibraryBinding'),'')")?.into_iter().next().unwrap_or(Value::Null);
        let complete_snapshot = !text(&sync,"lastSyncedAt").is_empty() && sync["checkpoint"].as_i64().unwrap_or(0) > 0;
        let sync_status = text(&sync,"status");
        let stale = ["failed","cancelled","running","waiting-retry","version-unavailable"].contains(&sync_status);
        let coverage = json!({"completeSnapshot":complete_snapshot,"partial":!complete_snapshot||stale,"lastSyncedAt":sync["lastSyncedAt"],"status":if sync_status.is_empty(){"not-synced"}else{sync_status},"checkpoint":sync["checkpoint"],"error":sync["lastError"],"paused":sync["paused"]});
        let mut collection_keys = HashSet::new();
        let collection = text(args, "collectionKey");
        if !collection.is_empty() {
            collection_keys.insert(collection.to_string());
            if args["includeSubcollections"] == true {
                loop {
                    let mut changed = false;
                    for entry in &collections {
                        if collection_keys.contains(text(entry, "parentKey")) {
                            changed |= collection_keys.insert(text(entry, "key").to_string());
                        }
                    }
                    if !changed { break; }
                }
            }
        }
        let template = text(args, "templateId");
        let mut summaries: HashMap<String, Value> = HashMap::new();
        let mut history_templates: HashMap<String, Value> = HashMap::new();
        for record in read("SELECT json_set(data,'$.id',id,'$.paperId',paper_id,'$.status',status,'$.version',version,'$.createdAt',created_at,'$.updatedAt',updated_at) FROM summaries ORDER BY created_at DESC,version DESC,id DESC")? {
            let template_id = text(&record["template"],"id");
            if !template_id.is_empty() { history_templates.entry(template_id.to_string()).or_insert(record["template"].clone()); }
            if template.is_empty() || text(&record["template"], "id") == template {
                summaries.entry(text(&record, "paperId").to_string()).or_insert(record);
            }
        }
        let mut runs: HashMap<String, Value> = HashMap::new();
        let mut run_records = read("SELECT json_set(data,'$.id',id,'$.paperId',paper_id,'$.status',status,'$.createdAt',created_at,'$.updatedAt',updated_at) FROM summary_runs WHERE status NOT IN ('done','superseded')")?;
        run_records.sort_by(|left,right|generation_timestamp(right).cmp(&generation_timestamp(left)).then_with(||text(left,"id").cmp(text(right,"id"))));
        for record in run_records {
            let template_id = text(&record["template"],"id");
            if !template_id.is_empty() { history_templates.entry(template_id.to_string()).or_insert(record["template"].clone()); }
            if template.is_empty() || text(&record["template"], "id") == template {
                let paper_id = text(&record, "paperId").to_string();
                let active = record["status"] == "running" && crate::reading::owner_alive(&record) == Some(true);
                let existing_active = runs.get(&paper_id).is_some_and(|prior| prior["status"] == "running" && crate::reading::owner_alive(prior) == Some(true));
                if !runs.contains_key(&paper_id) || (active && !existing_active) { runs.insert(paper_id, record); }
            }
        }
        let mut plugin_notes: HashMap<String, Value> = HashMap::new();
        if template.is_empty() {
            for note in read("SELECT data FROM attachments WHERE json_extract(data,'$.itemType')='note' ORDER BY json_extract(data,'$.dateModified') DESC,key")? {
                if note["origin"]["kind"] == "ai-summary-note" && note["origin"]["reusableAsSummary"] == true {
                    plugin_notes.entry(text(&note, "paperId").to_string()).or_insert(note);
                }
            }
        }
        let query = text(args, "query").trim().to_lowercase();
        let status_filter = text(args, "status");
        let mut stats = json!({"total":0,"withSummary":0,"withoutSummary":0,"running":0,"failed":0,"incomplete":0,"cancelled":0,"interrupted":0});
        let mut items = Vec::new();
        let mut cached_at = String::new();
        for paper in read("SELECT json_set(metadata,'$.id',id,'$.title',title,'$.readingStatus',triage,'$.cachedAt',cached_at) FROM papers WHERE json_extract(metadata,'$.zoteroStatus') IS NOT 'deleted' ORDER BY title COLLATE NOCASE,id")? {
            if !collection_keys.is_empty() && !paper["collections"].as_array().is_some_and(|keys| keys.iter().filter_map(Value::as_str).any(|key| collection_keys.contains(key))) { continue; }
            let searchable = format!("{} {} {} {}", text(&paper,"title"), paper["authors"], text(&paper,"doi"), text(&paper,"journal")).to_lowercase();
            if !query.is_empty() && !searchable.contains(&query) { continue; }
            let paper_id = text(&paper, "id");
            let summary = summaries.get(paper_id);
            let run = runs.get(paper_id);
            let plugin = plugin_notes.get(paper_id);
            let run_status = run.map(|record| {
                if record["status"] == "running" && crate::reading::owner_alive(record) != Some(true) { "interrupted" }
                else { text(record,"status") }
            }).unwrap_or("");
            // An older failed attempt never masks a newer saved result. A current run is
            // visible even while the paper retains a previous summary.
            let newer_run = run.is_some_and(|record| summary.is_none_or(|saved| generation_timestamp(record) >= summary_timestamp(saved)));
            let status = if run_status == "running" { "running" }
                else if newer_run && !run_status.is_empty() { run_status }
                else if summary.is_some_and(|record| record["status"] == "incomplete") { "incomplete" }
                else if summary.is_some() || plugin.is_some() { "existing" }
                else { "none" };
            stats["total"] = json!(stats["total"].as_u64().unwrap_or(0)+1);
            let availability = if summary.is_some() || plugin.is_some() { "withSummary" } else { "withoutSummary" };
            stats[availability] = json!(stats[availability].as_u64().unwrap_or(0)+1);
            if ["running","failed","incomplete","cancelled","interrupted"].contains(&status) {
                stats[status] = json!(stats[status].as_u64().unwrap_or(0)+1);
            }
            let at = text(&paper,"cachedAt");
            if at > cached_at.as_str() { cached_at = at.to_string(); }
            if !status_filter.is_empty() && status != status_filter { continue; }
            items.push(json!({"paperId":paper_id,"title":paper["title"],"authors":paper["authors"],"year":paper["year"],"collections":paper["collections"],"status":status,"hasSummary":summary.is_some()||plugin.is_some(),
                "summaryId":summary.map(|record|record["id"].clone()),"version":summary.map(|record|record["version"].clone()),"edited":summary.map(|record|record["edited"].clone()),
                "templateId":summary.map(|record|record["template"]["id"].clone()).or_else(||run.map(|record|record["template"]["id"].clone())),
                "templateName":summary.map(|record|record["template"]["name"].clone()).or_else(||run.map(|record|record["template"]["name"].clone())).or_else(||plugin.map(|note|note["origin"]["label"].clone())),
                "generatedAt":summary.map(|record|record["createdAt"].clone()).or_else(||plugin.map(|note|note["origin"]["generation"]["generatedAt"].clone())),
                "sourceLevel":summary.map(|record|record["sourceLevel"].clone()),"pluginNoteKey":plugin.map(|note|note["key"].clone()),
                "runId":run.map(|record|record["id"].clone()),"runTemplateId":run.map(|record|record["template"]["id"].clone()),"runStatus":run_status,"completedSteps":run.map(|record|record["steps"].as_array().map(|steps|steps.iter().filter(|step|step["status"]=="done").count()).unwrap_or(0)),"totalSteps":run.map(|record|record["steps"].as_array().map(Vec::len).unwrap_or(0))}));
        }
        drop(db);
        let sort = match text(args,"sort") { "year"=>"year", "generatedAt"=>"generatedAt", "status"=>"status", _=>"title" };
        let descending = text(args,"direction") == "desc";
        items.sort_by(|left,right| {
            let year = |value: &Value| value.as_i64().or_else(||value.as_str().and_then(|year|year.parse::<i64>().ok()));
            let ordering = if sort == "year" { year(&left[sort]).cmp(&year(&right[sort])) }
                else { text(left,sort).to_lowercase().cmp(&text(right,sort).to_lowercase()) };
            let ordering = if descending { ordering.reverse() } else { ordering };
            ordering.then_with(||text(left,"paperId").cmp(text(right,"paperId")))
        });
        let total = items.len();
        let offset = args["offset"].as_u64().unwrap_or(0) as usize;
        let limit = args["limit"].as_u64().unwrap_or(100).clamp(1,500) as usize;
        let items: Vec<Value> = items.into_iter().skip(offset).take(limit).collect();
        let mut history_templates: Vec<Value> = history_templates.into_values().map(|template|json!({"id":template["id"],"name":template["name"]})).collect();
        history_templates.sort_by(|left,right|text(left,"name").cmp(text(right,"name")).then_with(||text(left,"id").cmp(text(right,"id"))));
        Ok(json!({"items":items,"total":total,"offset":offset,"limit":limit,"statistics":stats,"collections":collections,"historyTemplates":history_templates,"coverage":coverage,"source":"workspace-cache","cachedAt":cached_at,"modelCalls":0,"scope":"已同步到当前工作区的全部文献"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    #[test]
    fn inventory_counts_all_versions_and_filters_before_pagination_without_writes() {
        let (_temp, core) = crate::test_support::core();
        {
            let db = core.db.lock().unwrap();
            for index in 0..220 {
                let id = format!("paper-{index:03}");
                let title = format!("Paper {index:03}");
                let paper = json!({"id":id,"title":title,"year":2000+index,"authors":["作者"],"collections":[if index%2==0 {"PARENT"} else {"CHILD"}]});
                db.execute("INSERT INTO papers(id,title,normalized_title,metadata,cached_at) VALUES(?1,?2,?2,?3,'2026-12-02T00:00:00Z')",params![id,title,paper.to_string()]).unwrap();
                if index < 201 {
                    let summary = json!({"paperId":id,"template":{"id":"builtin-quick","name":"快速阅读摘要"},"content":"人工内容 $F=ma$","edited":true,"sourceLevel":"fulltext-mineru"});
                    db.execute("INSERT INTO summaries(id,paper_id,version,status,data,created_at,updated_at) VALUES(?1,?2,1,'done',?3,'2026-12-01T00:00:00Z','2026-12-01T00:00:00Z')",params![format!("summary-{index:03}"),id,summary.to_string()]).unwrap();
                }
            }
            for collection in [json!({"key":"PARENT","name":"父分类","parentKey":null}),json!({"key":"CHILD","name":"子分类","parentKey":"PARENT"})] {
                db.execute("INSERT INTO collections(key,data,cached_at) VALUES(?1,?2,'2026-12-02T00:00:00Z')",params![collection["key"].as_str().unwrap(),collection.to_string()]).unwrap();
            }
            let run = json!({"paperId":"paper-219","template":{"id":"builtin-quick"},"steps":[{"status":"done"},{"status":"failed"}],"error":{"message":"合成失败"}});
            db.execute("INSERT INTO summary_runs(id,paper_id,status,data,created_at,updated_at) VALUES('run-failed','paper-219','failed',?1,'2026-12-02T00:00:00Z','2026-12-02T00:01:00Z')",[run.to_string()]).unwrap();
        }
        let before: String = core.db.lock().unwrap().query_row("SELECT group_concat(data) FROM summaries",[],|row|row.get(0)).unwrap();
        let all = core.call("summaries.library",json!({"offset":200,"limit":20})).unwrap();
        assert_eq!(all["total"],220);
        assert_eq!(all["statistics"]["withSummary"],201);
        assert_eq!(all["statistics"]["withoutSummary"],19);
        assert_eq!(all["statistics"]["failed"],1);
        assert_eq!(all["items"][0]["paperId"],"paper-200");
        assert_eq!(all["modelCalls"],0);
        let missing = core.call("summaries.library",json!({"status":"none","limit":5,"sort":"year","direction":"desc"})).unwrap();
        assert_eq!(missing["total"],18);
        assert_eq!(missing["items"][0]["paperId"],"paper-218");
        let failures = core.call("summaries.library",json!({"status":"failed"})).unwrap();
        assert_eq!(failures["items"][0]["runId"],"run-failed");
        assert_eq!(failures["items"][0]["completedSteps"],1);
        assert_eq!(failures["items"][0]["totalSteps"],2);
        assert_eq!(core.call("summaries.library",json!({"collectionKey":"PARENT"})).unwrap()["total"],110);
        assert_eq!(core.call("summaries.library",json!({"collectionKey":"PARENT","includeSubcollections":true})).unwrap()["total"],220);
        let another = core.call("summaries.library",json!({"templateId":"builtin-detailed"})).unwrap();
        assert_eq!(another["statistics"]["withoutSummary"],220);
        let after: String = core.db.lock().unwrap().query_row("SELECT group_concat(data) FROM summaries",[],|row|row.get(0)).unwrap();
        assert_eq!(before,after);
    }

    #[test]
    fn inventory_uses_generation_time_excludes_deleted_and_keeps_removed_template_history() {
        let (_temp, core) = crate::test_support::core();
        {
            let db = core.db.lock().unwrap();
            for (id,deleted) in [("paper-A",false),("paper-B",false),("paper-deleted",true)] {
                let paper = json!({"id":id,"title":id,"zoteroStatus":if deleted{"deleted"}else{"active"}});
                db.execute("INSERT INTO papers(id,title,normalized_title,metadata,cached_at) VALUES(?1,?1,?1,?2,'2026-12-02T00:00:00Z')",params![id,paper.to_string()]).unwrap();
            }
            for (id,paper,created) in [("summary-A","paper-A","2026-12-01T00:00:00Z"),("summary-B","paper-B","2026-12-03T00:00:00Z")] {
                let data = json!({"template":{"id":"custom-deleted","name":"已删除的自定义模板"},"edited":true,"content":"原始人工内容"});
                db.execute("INSERT INTO summaries(id,paper_id,version,status,data,created_at,updated_at) VALUES(?1,?2,1,'done',?3,?4,'2026-12-09T00:00:00Z')",params![id,paper,data.to_string(),created]).unwrap();
            }
            for (id,paper,created,finished,updated) in [
                ("run-A","paper-A","2026-12-02T00:00:00Z","2026-12-02T00:01:00Z","2026-12-02T00:01:00Z"),
                ("old-linked-B","paper-B","2026-12-01T00:00:00Z","2026-12-01T00:01:00Z","2026-12-09T00:00:00Z"),
                ("newer-B","paper-B","2026-12-02T00:00:00Z","2026-12-02T00:01:00Z","2026-12-02T00:01:00Z"),
            ] {
                let data = json!({"template":{"id":"custom-deleted","name":"已删除的自定义模板"},"finishedAt":finished,"steps":[{"status":"failed","startedAt":created,"finishedAt":finished}]});
                db.execute("INSERT INTO summary_runs(id,paper_id,status,data,created_at,updated_at) VALUES(?1,?2,'failed',?3,?4,?5)",params![id,paper,data.to_string(),created,updated]).unwrap();
            }
        }
        let listed = core.call("summaries.library",json!({})).unwrap();
        assert_eq!(listed["total"],2);
        assert_eq!(listed["statistics"]["withSummary"],2);
        assert_eq!(listed["statistics"]["failed"],1);
        assert_eq!(listed["coverage"]["partial"],true);
        let items = listed["items"].as_array().unwrap();
        let a = items.iter().find(|item|item["paperId"]=="paper-A").unwrap();
        assert_eq!(a["status"],"failed");
        let b = items.iter().find(|item|item["paperId"]=="paper-B").unwrap();
        assert_eq!(b["status"],"existing");
        assert_eq!(b["runId"],"newer-B");
        assert!(listed["historyTemplates"].as_array().unwrap().iter().any(|template|template["id"]=="custom-deleted"));
        assert_eq!(core.call("summaries.library",json!({"templateId":"custom-deleted"})).unwrap()["total"],2);
        assert_eq!(core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM papers WHERE id='paper-deleted'",[],|row|row.get::<_,i64>(0)).unwrap(),1);
    }

    #[test]
    fn coverage_reads_only_the_bound_library_checkpoint_and_reports_stale_cache() {
        let (_temp, core) = crate::test_support::core();
        {
            let db = core.db.lock().unwrap();
            db.execute("INSERT INTO settings(key,value,updated_at) VALUES('zoteroLibraryBinding',?1,'2026-12-02T00:00:00Z') ON CONFLICT(key) DO UPDATE SET value=excluded.value",[json!({"identity":"synthetic-bound"}).to_string()]).unwrap();
            let state = json!({"status":"synced","checkpoint":5,"lastSyncedAt":"2026-12-02T00:00:00Z"});
            db.execute("INSERT INTO zotero_sync_state(library_identity,version,data,updated_at) VALUES('synthetic-bound',5,?1,'2026-12-02T00:00:00Z')",[state.to_string()]).unwrap();
            db.execute("INSERT INTO zotero_sync_state(library_identity,version,data,updated_at) VALUES('another-library',99,?1,'2026-12-09T00:00:00Z')",[json!({"status":"synced","checkpoint":99,"lastSyncedAt":"2026-12-09T00:00:00Z"}).to_string()]).unwrap();
        }
        let listed = core.call("summaries.library",json!({})).unwrap();
        assert_eq!(listed["coverage"]["completeSnapshot"],true);
        assert_eq!(listed["coverage"]["partial"],false);
        assert_eq!(listed["coverage"]["checkpoint"],5);
        core.db.lock().unwrap().execute("UPDATE zotero_sync_state SET data=json_set(data,'$.status','failed','$.lastError','合成离线') WHERE library_identity='synthetic-bound'",[]).unwrap();
        let stale = core.call("summaries.library",json!({})).unwrap();
        assert_eq!(stale["coverage"]["completeSnapshot"],true);
        assert_eq!(stale["coverage"]["partial"],true);
        assert_eq!(stale["coverage"]["error"],"合成离线");
        assert_eq!(stale["modelCalls"],0);
    }
}
