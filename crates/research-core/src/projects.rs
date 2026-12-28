//! Logical research projects. Links and recovery records never own source documents.
use crate::{err, id, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

fn read(db: &Connection, project_id: &str) -> CoreResult<Value> {
    let raw: Option<String> = db.query_row("SELECT data FROM projects WHERE id=?1", [project_id], |row| row.get(0))
        .optional().map_err(|error| err("科研项目", error))?;
    serde_json::from_str(&raw.ok_or("没有找到这个科研项目。")?).map_err(|error| err("科研项目记录", error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn conclusions_are_versioned_text_and_unrelated_legacy_fields_are_preserved() {
        let (_temp,core)=crate::test_support::core();
        let legacy=json!({"id":"legacy-conclusions","name":"Original","updatedAt":"original-time","conclusions":{"legacy":"retained"},"customField":{"value":17}});
        core.db.lock().unwrap().execute("INSERT INTO projects(id,data) VALUES(?1,?2)",params!["legacy-conclusions",legacy.to_string()]).unwrap();
        let saved=core.call("projects.save",json!({"id":"legacy-conclusions","expectedUpdatedAt":"original-time","description":"Updated topic"})).unwrap();
        assert_eq!(saved["conclusions"],legacy["conclusions"]);
        assert!(core.call("projects.save",json!({"id":saved["id"],"expectedUpdatedAt":saved["updatedAt"],"conclusions":17})).is_err());
        assert_eq!(core.call("projects.get",json!({"id":saved["id"]})).unwrap()["project"],saved);
        let edited=core.call("projects.save",json!({"id":saved["id"],"expectedUpdatedAt":saved["updatedAt"],"conclusions":"Original measured conclusion $x=3$"})).unwrap();
        assert_eq!(edited["customField"],legacy["customField"]);
        assert_eq!(edited["conclusions"],"Original measured conclusion $x=3$");
        assert!(core.call("projects.save",json!({"id":edited["id"],"expectedUpdatedAt":saved["updatedAt"],"conclusions":"Stale conclusion"})).is_err());
    }

    #[test]
    fn project_edit_preserves_legacy_fields_and_explicit_links_and_rejects_stale_update() {
        let (_temp,core)=crate::test_support::core();
        let legacy=json!({"id":"legacy-project","name":"Original","question":"Original goal","updatedAt":"legacy-time","customField":{"retained":true}});
        core.db.lock().unwrap().execute("INSERT INTO projects(id,data) VALUES(?1,?2)",params!["legacy-project",legacy.to_string()]).unwrap();
        let saved=core.call("projects.save",json!({"id":"legacy-project","expectedUpdatedAt":"legacy-time","name":"Edited","description":"Research topic"})).unwrap();
        assert_eq!(saved["customField"],legacy["customField"]);
        assert_eq!(saved["question"],"Original goal");
        assert_eq!(saved["noteIds"],json!([]));
        assert!(core.call("projects.save",json!({"id":"legacy-project","expectedUpdatedAt":"legacy-time","name":"Stale"})).is_err());
        assert_eq!(core.call("projects.get",json!({"id":"legacy-project"})).unwrap()["project"]["name"],"Edited");
    }

    #[test]
    fn project_trash_and_restore_keep_zotero_paper_notes_sessions_and_original_files() {
        let (_temp,core)=crate::test_support::core();
        let paper=core.save_paper(json!({"id":"synthetic-paper","key":"SYNTHPDF","title":"Synthetic paper"})).unwrap();
        let paper_id=text(&paper,"id");
        let note=core.call("notes.save",json!({"title":"Independent note","content":"Original $x=3$","paperId":paper_id})).unwrap()["note"].clone();
        let session=core.call("reading.create",json!({"title":"Synthetic discussion","paperId":paper_id})).unwrap()["session"].clone();
        let original_pdf=core.paths.cache_dir.join("original.pdf"); fs::write(&original_pdf,b"%PDF-synthetic-unmodified").unwrap();
        let project=core.call("projects.save",json!({"name":"Synthetic project","paperIds":[paper_id],"noteIds":[note["id"]],"sessionIds":[session["id"]]})).unwrap();
        assert_eq!(core.call("projects.list",json!({})).unwrap()["items"],json!([project.clone()]));
        assert!(core.call("projects.delete",json!({"id":project["id"]})).is_err());
        let removed=core.call("projects.delete",json!({"id":project["id"],"expectedUpdatedAt":project["updatedAt"],"confirmed":true})).unwrap();
        assert!(core.call("projects.list",json!({})).unwrap()["items"].as_array().unwrap().is_empty());
        assert!(core.call("projects.save",json!({"id":project["id"],"expectedUpdatedAt":project["updatedAt"],"name":"Deleted edit"})).is_err());
        assert_eq!(core.call("notes.get",json!({"id":note["id"]})).unwrap()["note"]["content"],note["content"]);
        assert_eq!(core.call("reading.get",json!({"sessionId":session["id"]})).unwrap()["session"]["id"],session["id"]);
        assert_eq!(fs::read(&original_pdf).unwrap(),b"%PDF-synthetic-unmodified");
        core.call("local.trash.restore",json!({"trashId":removed["trash"]["id"],"confirmed":true})).unwrap();
        assert_eq!(core.call("projects.list",json!({})).unwrap()["items"][0]["id"],project["id"]);
        let restored=core.call("projects.get",json!({"id":project["id"]})).unwrap();
        assert_eq!(restored["project"]["paperIds"],project["paperIds"]);
        assert_eq!(restored["project"]["noteIds"],project["noteIds"]);
        assert_eq!(restored["project"]["sessionIds"],project["sessionIds"]);
        assert_eq!(restored["counts"],json!({"papers":1,"notes":1,"sessions":1}));
    }
}

fn linked_ids(item: &Value, key: &str) -> Vec<String> {
    item[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

impl Core {
    pub(crate) fn project_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "projects.save" => self.project_save(args),
            "projects.list" => self.project_list(),
            "projects.get" => self.project_get(args),
            "projects.delete" => self.project_delete(args),
            _ => return None,
        })
    }

    fn project_save(&self, args: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error| err("科研项目保存", error))?;
        let item = self.project_save_in_transaction(&tx, args)?;
        tx.commit().map_err(|error| err("科研项目保存", error))?;
        Ok(item)
    }

    pub(crate) fn project_save_in_transaction(&self, tx: &Connection, args: &Value) -> CoreResult<Value> {
        if !args.is_object() { return Err("科研项目需要有效的表单。".into()); }
        let project_id = if text(args, "id").is_empty() { id("project") } else { text(args, "id").into() };
        if !crate::reading::valid_id(&project_id) { return Err("科研项目标识无效。".into()); }
        let mut item = if text(args, "id").is_empty() { json!({"id":project_id,"createdAt":now(),"paperIds":[],"noteIds":[],"sessionIds":[]}) } else {
            if crate::local_lifecycle::deleted(&tx, "project", &project_id)? { return Err("项目已移入回收站，请恢复后再编辑。".into()); }
            let previous = read(&tx, &project_id)?;
            if text(args, "expectedUpdatedAt").is_empty() || text(args, "expectedUpdatedAt") != text(&previous, "updatedAt") {
                return Err("项目已更新，请重新读取后保存；原关联资料已保留。".into());
            }
            previous
        };
        for key in ["name", "description", "question", "conclusions", "paperIds", "noteIds", "sessionIds"] {
            if let Some(value) = args.get(key) { item[key] = value.clone(); }
        }
        if args.get("conclusions").is_some_and(|value| !value.is_string() || value.as_str().unwrap_or("").chars().count()>100_000) {
            return Err("项目研究结论必须为至多 100000 个字符的文字。".into());
        }
        if let Some(value) = args.get("workingDirectory") { item["workingDirectory"] = crate::agent_identity::working_directory(value)?; }
        for key in ["paperIds", "noteIds", "sessionIds"] { if item.get(key).is_none() { item[key] = json!([]); } }
        let name = text(&item, "name").trim().to_string();
        if name.is_empty() { return Err("科研项目需要名称。".into()); }
        if name.chars().count() > 200 { return Err("项目名称最多 200 个字符。".into()); }
        item["name"] = json!(name);
        for (key, table) in [("paperIds", "papers"), ("noteIds", "notes"), ("sessionIds", "agent_sessions")] {
            let values = item[key].as_array().ok_or_else(|| format!("项目关联 {key} 必须为列表。"))?;
            if values.len() > 10000 { return Err("项目单类关联资料最多 10000 项。".into()); }
            let mut ids = Vec::new();
            for value in values {
                let linked_id = value.as_str().filter(|value| crate::reading::valid_id(value)).ok_or("项目关联资料标识无效。")?;
                let exists: bool = tx.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"), [linked_id], |row| row.get(0)).map_err(|error| err("项目关联检查", error))?;
                if !exists { return Err(format!("关联资料已不存在：{linked_id}。请刷新后重选。")); }
                if !ids.iter().any(|existing: &String| existing == linked_id) { ids.push(linked_id.to_string()); }
            }
            item[key] = json!(ids);
        }
        item["updatedAt"] = json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true));
        tx.execute("INSERT INTO projects(id,data) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET data=excluded.data", params![project_id,item.to_string()]).map_err(|error| err("科研项目保存", error))?;
        Ok(item)
    }

    pub fn project_list(&self) -> CoreResult<Value> {
        self.json_records("SELECT data FROM projects WHERE ?1='' AND NOT EXISTS(SELECT 1 FROM local_trash WHERE kind='project' AND object_id=projects.id AND restored_at IS NULL) ORDER BY json_extract(data,'$.updatedAt') DESC,id", "")
    }

    fn project_get(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let project_id = text(args, "id");
        if crate::local_lifecycle::deleted(&db, "project", project_id)? { return Err("项目已移入回收站，可以恢复。".into()); }
        let project = read(&db, project_id)?;
        let mut papers = Vec::new();
        for paper_id in linked_ids(&project,"paperIds") {
            let raw: Option<String> = db.query_row("SELECT metadata FROM papers WHERE id=?1", [&paper_id], |row| row.get(0)).optional().map_err(|error| err("项目文献",error))?;
            if let Some(raw) = raw { let mut paper: Value = serde_json::from_str(&raw).map_err(|error|err("项目文献",error))?; paper["id"]=json!(paper_id); papers.push(paper); }
        }
        let mut notes = Vec::new();
        for note_id in linked_ids(&project,"noteIds") {
            if crate::local_lifecycle::deleted(&db,"note",&note_id)? { continue; }
            if let Some(note) = db.query_row("SELECT id,paper_id,title,updated_at FROM notes WHERE id=?1", [&note_id], |row| Ok(json!({"id":row.get::<_,String>(0)?,"paperId":row.get::<_,String>(1)?,"title":row.get::<_,String>(2)?,"updatedAt":row.get::<_,String>(3)?}))).optional().map_err(|error|err("项目笔记",error))? { notes.push(note); }
        }
        let mut sessions = Vec::new();
        for session_id in linked_ids(&project,"sessionIds") {
            if crate::local_lifecycle::deleted(&db,"session",&session_id)? { continue; }
            if let Ok(session) = crate::local_lifecycle::raw_session(&db,&session_id) { sessions.push(json!({"id":session["id"],"title":session["title"],"paperId":session["paperId"],"updatedAt":session["updatedAt"]})); }
        }
        Ok(json!({"project":project,"papers":papers,"notes":notes,"sessions":sessions,"counts":{"papers":papers.len(),"notes":notes.len(),"sessions":sessions.len()}}))
    }

    fn project_delete(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true { return Err("移入回收站需要确认，项目未删除。".into()); }
        let project_id = text(args,"id");
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("项目删除",error))?;
        if crate::local_lifecycle::deleted(&tx,"project",project_id)? { return Err("项目已在回收站，请刷新项目列表。".into()); }
        let project = read(&tx,project_id)?;
        if text(args,"expectedUpdatedAt").is_empty() || text(args,"expectedUpdatedAt") != text(&project,"updatedAt") { return Err("项目已更新，请刷新后重新确认删除。".into()); }
        let record = crate::local_lifecycle::save_record(&tx,"project",project_id,text(&project,"name"),"",json!({"project":project,"associationsRetained":true}))?;
        tx.commit().map_err(|error|err("项目删除",error))?;
        Ok(json!({"status":"deleted","projectId":project_id,"trash":{"id":record["id"],"kind":"project","objectId":project_id,"title":project["name"]},"zoteroModified":false,"notesRetained":true,"sessionsRetained":true}))
    }
}
