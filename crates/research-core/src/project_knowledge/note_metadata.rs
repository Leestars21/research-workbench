//! Explicit, project-scoped checks of saved note metadata. Never reads note text.
use super::{linked, project, source_key};
use crate::{Core, CoreResult};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

const REQUEST_KEYS: [&str; 6] = [
    "workspaceId", "projectId", "sourceKey", "noteId", "expectedUpdatedAt", "expectedLifecycle",
];
const NOTE_METADATA_SQL: &str = "SELECT updated_at FROM notes WHERE id=?1";

struct Request<'a> {
    project_id: &'a str,
    note_id: &'a str,
    updated_at: &'a str,
    lifecycle: &'a str,
}

fn valid_updated_at(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && chrono::DateTime::parse_from_rfc3339(value).is_ok()
}

fn valid_lifecycle(value: &str) -> bool {
    value.is_empty() || value.split_once(':').is_some_and(|(id, state)| {
        crate::reading::valid_id(id) && matches!(state, "restored" | "deleted" | "purged")
    })
}

fn request<'a>(args: &'a Value, workspace_id: &str) -> Option<Request<'a>> {
    let object = args.as_object()?;
    if object.len() != REQUEST_KEYS.len() || object.keys().any(|key| !REQUEST_KEYS.contains(&key.as_str())) {
        return None;
    }
    let workspace = object.get("workspaceId")?.as_str()?;
    let project_id = object.get("projectId")?.as_str()?;
    let note_id = object.get("noteId")?.as_str()?;
    let key = object.get("sourceKey")?.as_str()?;
    let updated_at = object.get("expectedUpdatedAt")?.as_str()?;
    let lifecycle = object.get("expectedLifecycle")?.as_str()?;
    if workspace != workspace_id || workspace.is_empty()
        || !crate::reading::valid_id(project_id) || !crate::reading::valid_id(note_id)
        || key != source_key(project_id, "note", note_id)
        || !valid_updated_at(updated_at) || !valid_lifecycle(lifecycle)
    {
        return None;
    }
    Some(Request { project_id, note_id, updated_at, lifecycle })
}

fn verify(db: &Connection, request: &Request<'_>) -> CoreResult<&'static str> {
    let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)", [request.project_id], |row| row.get(0))
        .map_err(|_| "Project metadata unavailable")?;
    if !exists || crate::local_lifecycle::deleted(db, "project", request.project_id)? {
        return Ok("unavailable");
    }
    let current_project = project(db, request.project_id)?;
    // Stop before looking up the note when exact membership is absent.
    if !linked(&current_project, "noteIds")?.iter().any(|id| id == request.note_id) {
        return Ok("unavailable");
    }
    let updated_at: Option<String> = db.query_row(NOTE_METADATA_SQL, [request.note_id], |row| row.get(0))
        .optional().map_err(|_| "Note metadata unavailable")?;
    let Some(updated_at) = updated_at else { return Ok("unavailable"); };
    if crate::local_lifecycle::deleted(db, "note", request.note_id)? {
        return Ok("unavailable");
    }
    let lifecycle = crate::local_lifecycle::epoch(db, "note", request.note_id)?;
    if !valid_updated_at(&updated_at) || !valid_lifecycle(&lifecycle) {
        return Ok("unknown");
    }
    Ok(if updated_at == request.updated_at && lifecycle == request.lifecycle {
        "metadata-matches"
    } else {
        "changed"
    })
}

impl Core {
    pub(super) fn project_note_metadata_verify(&self, args: &Value) -> CoreResult<Value> {
        let status = (|| -> CoreResult<&'static str> {
            let Some(request) = request(args, &crate::workspace_id(&self.root)) else { return Ok("unknown"); };
            let mut db = self.db.lock().map_err(|_| "SQLite lock unavailable")?;
            // One lock and one read transaction preserve a consistent metadata snapshot.
            let transaction = db.transaction_with_behavior(TransactionBehavior::Deferred).map_err(|_| "Metadata snapshot unavailable")?;
            verify(&transaction, &request)
        })().unwrap_or("unknown");
        Ok(json!({"status": status}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIME: &str = "2026-12-25T10:00:00.000Z";

    fn fixture() -> (tempfile::TempDir, Core, Value) {
        let (temp, core) = crate::test_support::core();
        let args = json!({"workspaceId":crate::workspace_id(&core.root),"projectId":"project-a","sourceKey":"project:project-a:note:note-a","noteId":"note-a","expectedUpdatedAt":TIME,"expectedLifecycle":""});
        {
            let db = core.db.lock().unwrap();
            db.execute("INSERT INTO projects(id,data) VALUES(?1,?2)", rusqlite::params!["project-a",json!({"id":"project-a","noteIds":["note-a"]}).to_string()]).unwrap();
            db.execute("INSERT INTO notes(id,paper_id,title,content,updated_at) VALUES(?1,'','Synthetic title','Synthetic text',?2)", rusqlite::params!["note-a",TIME]).unwrap();
        }
        (temp, core, args)
    }

    fn status(core: &Core, args: &Value) -> Value {
        core.call("projects.knowledge.note.metadata.verify", args.clone()).unwrap()
    }

    #[test]
    fn matching_changed_and_missing_note_metadata() {
        let (_temp, core, args) = fixture();
        assert_eq!(status(&core, &args), json!({"status":"metadata-matches"}));
        core.db.lock().unwrap().execute("UPDATE notes SET updated_at='2026-12-25T11:00:00.000Z' WHERE id='note-a'", []).unwrap();
        assert_eq!(status(&core, &args), json!({"status":"changed"}));
        core.db.lock().unwrap().execute("DELETE FROM notes WHERE id='note-a'", []).unwrap();
        assert_eq!(status(&core, &args), json!({"status":"unavailable"}));
    }

    #[test]
    fn delete_restore_epoch_invalidates_old_metadata() {
        let (_temp, core, args) = fixture();
        {
            let db = core.db.lock().unwrap();
            db.execute("INSERT INTO local_trash(id,kind,object_id,data,deleted_at,restored_at) VALUES('trash-a','note','note-a','{}',?1,NULL)", [TIME]).unwrap();
        }
        assert_eq!(status(&core, &args), json!({"status":"unavailable"}));
        core.db.lock().unwrap().execute("UPDATE local_trash SET restored_at=?1 WHERE id='trash-a'", [TIME]).unwrap();
        assert_eq!(status(&core, &args), json!({"status":"changed"}));
        let mut restored = args.clone();
        restored["expectedLifecycle"] = json!("trash-a:restored");
        assert_eq!(status(&core, &restored), json!({"status":"metadata-matches"}));
    }

    #[test]
    fn unlinked_and_foreign_note_existence_have_same_result() {
        let (_temp, core, args) = fixture();
        core.db.lock().unwrap().execute("UPDATE projects SET data=?1 WHERE id='project-a'", [json!({"id":"project-a","noteIds":[]}).to_string()]).unwrap();
        assert_eq!(status(&core, &args), json!({"status":"unavailable"}));
        core.db.lock().unwrap().execute("DELETE FROM notes WHERE id='note-a'", []).unwrap();
        assert_eq!(status(&core, &args), json!({"status":"unavailable"}));
    }

    #[test]
    fn malformed_legacy_extra_fields_and_workspace_are_unknown() {
        let (_temp, core, args) = fixture();
        for (key, value) in [("workspaceId",json!("other-workspace")),("projectId",json!("../project-a")),("sourceKey",json!("project:other:note:note-a")),("noteId",json!(8)),("expectedUpdatedAt",json!("legacy-time")),("expectedLifecycle",Value::Null)] {
            let mut changed = args.clone(); changed[key] = value;
            assert_eq!(status(&core, &changed), json!({"status":"unknown"}));
        }
        let mut extra = args.clone(); extra["title"] = json!("Do not accept");
        assert_eq!(status(&core, &extra), json!({"status":"unknown"}));
        core.db.lock().unwrap().execute("UPDATE projects SET data='{\"id\":\"different\",\"noteIds\":[\"note-a\"]}' WHERE id='project-a'", []).unwrap();
        assert_eq!(status(&core, &args), json!({"status":"unknown"}));
    }

    #[test]
    fn poisoned_database_lock_is_unknown() {
        let (_temp, core, args) = fixture();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = core.db.lock().unwrap(); panic!("Synthetic lock poison");
        }));
        assert_eq!(status(&core, &args), json!({"status":"unknown"}));
    }

    #[test]
    fn missing_deleted_project_and_malformed_membership() {
        let (_temp, core, args) = fixture();
        core.db.lock().unwrap().execute("INSERT INTO local_trash(id,kind,object_id,data,deleted_at,restored_at) VALUES('trash-project','project','project-a','{}',?1,NULL)", [TIME]).unwrap();
        assert_eq!(status(&core, &args), json!({"status":"unavailable"}));
        core.db.lock().unwrap().execute("UPDATE local_trash SET restored_at=?1 WHERE id='trash-project'", [TIME]).unwrap();
        core.db.lock().unwrap().execute("UPDATE projects SET data=?1 WHERE id='project-a'", [json!({"id":"project-a","noteIds":"note-a"}).to_string()]).unwrap();
        assert_eq!(status(&core, &args), json!({"status":"unknown"}));
        core.db.lock().unwrap().execute("DELETE FROM projects WHERE id='project-a'", []).unwrap();
        assert_eq!(status(&core, &args), json!({"status":"unavailable"}));
    }

    #[test]
    fn checking_metadata_preserves_existing_note_and_project_rows() {
        let (_temp, core, args) = fixture();
        let before: (String, String) = {
            let db = core.db.lock().unwrap();
            (db.query_row("SELECT content FROM notes WHERE id='note-a'", [], |row| row.get(0)).unwrap(),
             db.query_row("SELECT data FROM projects WHERE id='project-a'", [], |row| row.get(0)).unwrap())
        };
        assert_eq!(status(&core, &args), json!({"status":"metadata-matches"}));
        let db = core.db.lock().unwrap();
        assert_eq!(before.0, db.query_row("SELECT content FROM notes WHERE id='note-a'", [], |row| row.get::<_,String>(0)).unwrap());
        assert_eq!(before.1, db.query_row("SELECT data FROM projects WHERE id='project-a'", [], |row| row.get::<_,String>(0)).unwrap());
    }
}
