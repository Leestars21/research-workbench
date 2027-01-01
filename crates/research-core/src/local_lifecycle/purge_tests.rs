use super::*;
use std::collections::BTreeMap;

fn note(core: &Core, body: &str) -> Value {
    core.call(
        "notes.save",
        json!({"title":"Synthetic note","content":body}),
    )
    .unwrap()["note"]
        .clone()
}
fn remove_note(core: &Core, note: &Value) -> Value {
    core.call(
        "notes.delete",
        json!({"id":note["id"],"confirmed":true,"expectedUpdatedAt":note["updatedAt"]}),
    )
    .unwrap()["undo"]["trashId"]
        .clone()
}
fn workspace(core: &Core) -> Value {
    crate::workspace_descriptor(&core.paths)["id"].clone()
}
fn preview(core: &Core, ids: Vec<Value>) -> Value {
    core.call(
        "local.trash.purge.preview",
        json!({"workspaceId":workspace(core),"trashIds":ids}),
    )
    .unwrap()
}
fn request(preview: &Value, id: &str) -> Value {
    json!({"workspaceId":preview["workspaceId"],"trashIds":preview["trashIds"],"fingerprint":preview["fingerprint"],"operationId":id,"confirmed":true})
}
fn purge(core: &Core, ids: Vec<Value>, id: &str) -> Value {
    core.call("local.trash.purge", request(&preview(core, ids), id))
        .unwrap()
}
fn count(core: &Core, table: &str) -> i64 {
    core.db
        .lock()
        .unwrap()
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}
fn raw(core: &Core, table: &str, id: &str) -> String {
    core.db
        .lock()
        .unwrap()
        .query_row(
            &format!("SELECT data FROM {table} WHERE id=?1"),
            [id],
            |row| row.get(0),
        )
        .unwrap()
}
fn snapshot(core: &Core) -> BTreeMap<String, Vec<String>> {
    let db = core.db.lock().unwrap();
    let names = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    names
        .into_iter()
        .map(|name| {
            let mut statement = db.prepare(&format!("SELECT * FROM \"{name}\"")).unwrap();
            let columns = statement.column_count();
            let mut rows = statement
                .query_map([], |row| {
                    let values = (0..columns)
                        .map(|column| row.get::<_, rusqlite::types::Value>(column))
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(format!("{values:?}"))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            rows.sort();
            (name, rows)
        })
        .collect()
}
fn session(core: &Core, id: &str) -> Value {
    core.call(
        "reading.create",
        json!({"id":id,"title":"Synthetic session","providerThreadId":"retained-provider-thread"}),
    )
    .unwrap()["session"]
        .clone()
}
fn get_session(core: &Core, id: &str) -> Value {
    core.call("reading.get", json!({"sessionId":id})).unwrap()
}
fn remove_session(core: &Core, current: &Value, delete_note: bool) -> Value {
    core.call("reading.delete",json!({"sessionId":current["id"],"expectedRevision":current["revision"],"confirmed":true,"deleteNote":delete_note})).unwrap()["undo"]["trashId"].clone()
}
fn project(core: &Core) -> Value {
    core.call(
        "projects.save",
        json!({"name":"Synthetic project","workingDirectory":core.root}),
    )
    .unwrap()
}
fn remove_project(core: &Core, project: &Value) -> Value {
    core.call(
        "projects.delete",
        json!({"id":project["id"],"confirmed":true,"expectedUpdatedAt":project["updatedAt"]}),
    )
    .unwrap()["trash"]["id"]
        .clone()
}
fn import(core: &Core, project: &Value, path: &std::path::Path) -> Value {
    let preview = core
        .call(
            "projects.knowledge.import.preview",
            json!({"projectId":project["id"],"path":path}),
        )
        .unwrap()["preview"]
        .clone();
    core.call(
        "projects.knowledge.import.confirm",
        json!({"preview":preview,"confirmed":true}),
    )
    .unwrap()["file"]
        .clone()
}
struct Hook;
impl Drop for Hook {
    fn drop(&mut self) {
        TEST_PHASE.with(|slot| *slot.borrow_mut() = None);
    }
}
fn hook(callback: impl Fn(&str) + 'static) -> Hook {
    TEST_PHASE.with(|slot| *slot.borrow_mut() = Some(Box::new(callback)));
    Hook
}

#[test]
fn preview_does_not_create_a_purge_journal() {
    let (_temp, core) = crate::test_support::core();
    let note = core
        .call(
            "notes.save",
            json!({"title":"Synthetic note","content":"Private body"}),
        )
        .unwrap()["note"]
        .clone();
    let trash = core
        .call(
            "notes.delete",
            json!({"id":note["id"],"confirmed":true,"expectedUpdatedAt":note["updatedAt"]}),
        )
        .unwrap()["undo"]["trashId"]
        .clone();
    let workspace = crate::workspace_descriptor(&core.paths)["id"].clone();
    let before = snapshot(&core);
    let preview = core
        .call(
            "local.trash.purge.preview",
            json!({"workspaceId":workspace,"trashIds":[trash]}),
        )
        .unwrap();
    assert_eq!(preview["counts"]["objects"], 1);
    assert!(!preview.to_string().contains("Private body"));
    assert_eq!(snapshot(&core), before);
    assert_eq!(
        core.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM settings WHERE key=?1",
                [STATE_KEY],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

#[test]
fn confirmed_note_erases_rows_file_fts_and_all_recovery_snapshots_without_resurrection() {
    let (temp, core) = crate::test_support::core();
    let original = note(&core, "erasemarker Private $x=5$ body");
    let id = text(&original, "id");
    let older = remove_note(&core, &original);
    core.call(
        "local.trash.restore",
        json!({"trashId":older,"confirmed":true}),
    )
    .unwrap();
    let current = core.call("notes.get", json!({"id":id})).unwrap()["note"].clone();
    let latest = remove_note(&core, &current);
    let selection = preview(&core, vec![latest.clone()]);
    let req = request(&selection, "erase-note");
    let result = core.call("local.trash.purge", req.clone()).unwrap();
    assert_eq!(result["status"], "completed");
    assert_eq!(result["databaseDeleted"], true);
    assert_eq!(count(&core, "notes"), 0);
    assert_eq!(count(&core, "local_trash"), 0);
    assert_eq!(count(&core, "note_projections"), 0);
    assert!(!core.paths.notes().join(format!("{id}.md")).exists());
    assert!(core
        .call("notes.search", json!({"query":"erasemarker"}))
        .unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    for op in ["notes.save", "note.save"] {
        assert!(core.call(op,json!({"id":id,"title":"Late write","content":"resurrect","expectedUpdatedAt":original["updatedAt"]})).unwrap_err().contains("永久删除"));
    }
    for trash in [older, latest] {
        assert!(core
            .call(
                "local.trash.restore",
                json!({"trashId":trash,"confirmed":true})
            )
            .is_err());
    }
    let ledger = state(&core.db.lock().unwrap()).unwrap();
    assert!(!ledger.to_string().contains("Private $x=5$ body"));
    let stone = ledger["tombstones"][format!("note:{id}")].clone();
    assert_eq!(stone["operationId"], "erase-note");
    assert!(
        crate::local_lifecycle::epoch(&core.db.lock().unwrap(), "note", id)
            .unwrap()
            .ends_with(":purged")
    );
    assert_eq!(
        core.call("local.trash.purge", req.clone()).unwrap()["status"],
        "completed"
    );
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(
        reopened.call("local.trash.purge", req).unwrap()["status"],
        "completed"
    );
    assert!(reopened
        .call("note.save", json!({"id":id,"content":"late"}))
        .is_err());
    assert_eq!(
        reopened
            .db
            .lock()
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        6
    );
}

#[test]
fn deleting_session_preserves_independent_note_and_rejects_legacy_create_and_late_events() {
    let (_temp, core) = crate::test_support::core();
    let original = session(&core, "erased-session");
    core.call("reading.begin",json!({"sessionId":"erased-session","attemptId":"fixture-attempt","question":"Synthetic question"})).unwrap();
    core.call("reading.event",json!({"sessionId":"erased-session","attemptId":"fixture-attempt","eventId":"fixture-event","sequence":1,"status":"completed","text":"Saved independent answer"})).unwrap();
    let before = get_session(&core, "erased-session");
    let trash = remove_session(&core, &before["session"], false);
    let kept = core
        .call("notes.get", json!({"id":before["note"]["id"]}))
        .unwrap()["note"]
        .clone();
    let bytes = fs::read(core.paths.notes().join(format!("{}.md", text(&kept, "id")))).unwrap();
    let result = purge(&core, vec![trash], "erase-session");
    assert_eq!(result["status"], "completed");
    for table in [
        "agent_sessions",
        "reading_messages",
        "reading_attempts",
        "reading_events",
        "reading_notes",
    ] {
        assert_eq!(count(&core, table), 0, "{table}");
    }
    assert_eq!(
        core.call("notes.get", json!({"id":kept["id"]})).unwrap()["note"]["content"],
        kept["content"]
    );
    assert_eq!(
        fs::read(core.paths.notes().join(format!("{}.md", text(&kept, "id")))).unwrap(),
        bytes
    );
    assert!(core.call("reading.create",json!({"id":"erased-session","legacyMessages":[{"role":"assistant","text":"old reply"}]})).unwrap_err().contains("永久删除"));
    assert!(core.call("reading.event",json!({"sessionId":"erased-session","attemptId":"fixture-attempt","eventId":"late","sequence":2,"status":"completed","text":"late reply"})).is_err());
    assert!(!crate::reading::notes::refresh(&core.db.lock().unwrap(), &original, true).unwrap());
    core.call("notes.save",json!({"id":kept["id"],"content":"Human continues editing","expectedUpdatedAt":kept["updatedAt"]})).unwrap();
    assert_eq!(count(&core, "notes"), 1);
}

#[test]
fn preview_confirmation_is_workspace_bound_fixed_and_rejects_every_drift_without_a_ledger() {
    let (_temp, core) = crate::test_support::core();
    let first = note(&core, "First");
    let trash = remove_note(&core, &first);
    let selection = preview(&core, vec![trash.clone()]);
    let before = snapshot(&core);
    let mut req = request(&selection, "confirm-boundary");
    req["confirmed"] = json!(false);
    assert!(core.call("local.trash.purge", req.clone()).is_err());
    assert_eq!(snapshot(&core), before);
    req["confirmed"] = json!(true);
    req["workspaceId"] = json!("workspace-another");
    assert!(core.call("local.trash.purge", req).is_err());
    assert_eq!(snapshot(&core), before);
    assert!(core
        .call(
            "local.trash.purge.preview",
            json!({"workspaceId":workspace(&core),"trashIds":[trash.clone(),trash.clone()]})
        )
        .is_err());
    assert!(core.call("local.trash.purge",json!({"workspaceId":workspace(&core),"all":true,"confirmed":true,"operationId":"wrong-all","fingerprint":selection["fingerprint"]})).is_err());
    let path = core
        .paths
        .notes()
        .join(format!("{}.md", text(&first, "id")));
    fs::write(&path, "Changed after preview").unwrap();
    assert!(core
        .call("local.trash.purge", request(&selection, "confirm-boundary"))
        .unwrap_err()
        .contains("重新预览"));
    assert_eq!(snapshot(&core), before);
    assert_eq!(
        core.call(
            "local.trash.purge.get",
            json!({"workspaceId":workspace(&core),"operationId":"confirm-boundary"})
        )
        .unwrap()["found"],
        false
    );
    let changed = preview(&core, vec![trash]);
    assert_eq!(changed["warnings"].as_array().unwrap().len(), 1);
    let result = core
        .call("local.trash.purge", request(&changed, "confirm-boundary"))
        .unwrap();
    assert_eq!(result["status"], "partial");
    assert_eq!(fs::read_to_string(&path).unwrap(), "Changed after preview");
    let mut conflict = request(&changed, "confirm-boundary");
    conflict["fingerprint"] = json!("0".repeat(64));
    assert!(core.call("local.trash.purge", conflict).is_err());
    let second = note(&core, "Second");
    let second_trash = remove_note(&core, &second);
    assert!(core
        .call(
            "local.trash.purge",
            request(&preview(&core, vec![second_trash]), "confirm-boundary")
        )
        .is_err());
    assert_eq!(count(&core, "notes"), 1);
}

#[test]
fn all_preview_freezes_the_current_list_and_later_bin_entries_survive() {
    let (_temp, core) = crate::test_support::core();
    let first = note(&core, "One");
    let second = note(&core, "Two");
    remove_note(&core, &first);
    remove_note(&core, &second);
    let all = core
        .call(
            "local.trash.purge.preview",
            json!({"workspaceId":workspace(&core),"all":true}),
        )
        .unwrap();
    assert_eq!(all["trashIds"].as_array().unwrap().len(), 2);
    let late = note(&core, "Later");
    let late_trash = remove_note(&core, &late);
    let result = core
        .call("local.trash.purge", request(&all, "clear-frozen-list"))
        .unwrap();
    assert_eq!(result["objects"].as_array().unwrap().len(), 2);
    assert_eq!(
        core.call("local.trash.list", json!({})).unwrap()["items"][0]["id"],
        late_trash
    );
    assert_eq!(count(&core, "notes"), 1);
}

#[test]
fn database_failure_rolls_back_every_row_tombstone_and_file() {
    let (_temp, core) = crate::test_support::core();
    let original = note(&core, "Original");
    let trash = remove_note(&core, &original);
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER refuse_erase BEFORE DELETE ON notes BEGIN SELECT RAISE(ABORT,'synthetic erasure failure'); END;").unwrap();
    let before = snapshot(&core);
    let bytes = fs::read(
        core.paths
            .notes()
            .join(format!("{}.md", text(&original, "id"))),
    )
    .unwrap();
    assert!(core
        .call(
            "local.trash.purge",
            request(&preview(&core, vec![trash]), "rollback-erase")
        )
        .unwrap_err()
        .contains("synthetic erasure failure"));
    assert_eq!(snapshot(&core), before);
    assert_eq!(count(&core, "notes"), 1);
    assert_eq!(
        fs::read(
            core.paths
                .notes()
                .join(format!("{}.md", text(&original, "id")))
        )
        .unwrap(),
        bytes
    );
}

#[test]
fn after_commit_file_failure_reopens_and_retries_only_the_confirmed_manifest() {
    let (temp, core) = crate::test_support::core();
    let first = note(&core, "First bytes");
    let second = note(&core, "Second bytes");
    let first_path = core
        .paths
        .notes()
        .join(format!("{}.md", text(&first, "id")));
    let second_path = core
        .paths
        .notes()
        .join(format!("{}.md", text(&second, "id")));
    let trash = vec![remove_note(&core, &first), remove_note(&core, &second)];
    let selection = preview(&core, trash);
    let req = request(&selection, "partial-erase");
    let changed = first_path.clone();
    let guard = hook(move |phase| {
        if phase == "after_database_delete" {
            fs::write(&changed, "Independent late edit").unwrap();
        }
    });
    let result = core.call("local.trash.purge", req.clone()).unwrap();
    drop(guard);
    assert_eq!(result["status"], "partial");
    assert_eq!(result["pendingFiles"], 1);
    assert!(!second_path.exists());
    assert_eq!(count(&core, "notes"), 0);
    let extra = core.paths.notes().join("independent.md");
    fs::write(&extra, "Keep extra file").unwrap();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let args = json!({"workspaceId":workspace(&reopened),"operationId":"partial-erase"});
    let saved = reopened
        .call("local.trash.purge.get", args.clone())
        .unwrap();
    assert_eq!(saved["pendingFiles"], 1);
    assert_eq!(
        reopened
            .call("local.trash.purge.retry", args.clone())
            .unwrap()["status"],
        "partial"
    );
    assert_eq!(
        fs::read_to_string(&first_path).unwrap(),
        "Independent late edit"
    );
    assert_eq!(fs::read_to_string(&extra).unwrap(), "Keep extra file");
    fs::write(&first_path, "First bytes").unwrap();
    let completed = reopened.call("local.trash.purge.retry", args).unwrap();
    assert_eq!(completed["status"], "completed");
    assert!(!first_path.exists());
    assert_eq!(fs::read_to_string(extra).unwrap(), "Keep extra file");
    assert_eq!(
        reopened.call("local.trash.purge", req).unwrap()["status"],
        "completed"
    );
}

#[test]
fn project_erasure_covers_all_versions_keeps_external_directory_and_unlisted_files() {
    let (temp, core) = crate::test_support::core();
    let project = project(&core);
    let source = temp.path().join("source.md");
    fs::write(&source, "Version one").unwrap();
    let first = import(&core, &project, &source);
    fs::write(&source, "Version two").unwrap();
    let second = import(&core, &project, &source);
    let extra = core
        .paths
        .vault_dir
        .join(text(&second, "relativeRoot"))
        .join("independent-extra.md");
    fs::write(&extra, "Extra retained").unwrap();
    let trash = remove_project(&core, &project);
    let selected = preview(&core, vec![trash.clone()]);
    assert_eq!(selected["versions"].as_array().unwrap().len(), 2);
    let result = core
        .call("local.trash.purge", request(&selected, "erase-project"))
        .unwrap();
    assert_eq!(result["status"], "partial");
    assert_eq!(count(&core, "projects"), 0);
    assert_eq!(count(&core, "project_knowledge_files"), 0);
    assert_eq!(count(&core, "project_knowledge_versions"), 0);
    assert!(!core
        .paths
        .vault_dir
        .join(text(&first, "relativeRoot"))
        .exists());
    assert!(!core
        .paths
        .vault_dir
        .join(text(&second, "relativeRoot"))
        .join("source.md")
        .exists());
    assert_eq!(fs::read_to_string(&extra).unwrap(), "Extra retained");
    assert_eq!(fs::read_to_string(source).unwrap(), "Version two");
    assert!(temp.path().is_dir());
    assert!(core
        .call("projects.save", json!({"id":project["id"],"name":"Late"}))
        .is_err());
}

#[test]
fn independent_note_and_history_references_keep_managed_project_files() {
    let (temp, core) = crate::test_support::core();
    let project = project(&core);
    let source = temp.path().join("source.md");
    fs::write(&source, "Original source").unwrap();
    let file = import(&core, &project, &source);
    let independent = note(
        &core,
        &format!(
            "Independent citation: {}",
            text(&file, "relativeRoot")
                .replace('/', "\\")
                .to_ascii_uppercase()
        ),
    );
    let kept_bytes = fs::read(
        core.paths
            .notes()
            .join(format!("{}.md", text(&independent, "id"))),
    )
    .unwrap();
    let result = purge(
        &core,
        vec![remove_project(&core, &project)],
        "shared-project",
    );
    assert_eq!(result["status"], "completed");
    assert!(result["files"]
        .as_array()
        .unwrap()
        .iter()
        .all(|file| file["status"] == "retained"));
    assert_eq!(
        fs::read_to_string(
            core.paths
                .vault_dir
                .join(text(&file, "relativeRoot"))
                .join("source.md")
        )
        .unwrap(),
        "Original source"
    );
    assert_eq!(
        fs::read(
            core.paths
                .notes()
                .join(format!("{}.md", text(&independent, "id")))
        )
        .unwrap(),
        kept_bytes
    );
}

#[test]
fn selected_session_references_do_not_make_selected_project_files_permanently_shared() {
    let (temp, core) = crate::test_support::core();
    let project = project(&core);
    let source = temp.path().join("source.md");
    fs::write(&source, "Original source").unwrap();
    let file = import(&core, &project, &source);
    let original = core
        .call(
            "reading.create",
            json!({"id":"selected-reference","sources":[{"relativeRoot":file["relativeRoot"]}]}),
        )
        .unwrap()["session"]
        .clone();
    let current = get_session(&core, "selected-reference");
    let note_id = current["note"]["id"].clone();
    let session_trash = remove_session(&core, &original, true);
    let note_trash = core
        .call("local.trash.list", json!({"kind":"note"}))
        .unwrap()["items"][0]["id"]
        .clone();
    let result = purge(
        &core,
        vec![session_trash, note_trash, remove_project(&core, &project)],
        "selected-references",
    );
    assert_eq!(result["status"], "completed");
    assert!(!core
        .paths
        .vault_dir
        .join(text(&file, "relativeRoot"))
        .exists());
    assert!(core.call("notes.get", json!({"id":note_id})).is_err());
    assert_eq!(count(&core, "agent_sessions"), 0);
}

#[test]
fn erasing_note_detaches_live_and_archived_relations_without_rewriting_unrelated_bodies() {
    let (_temp, core) = crate::test_support::core();
    let original = session(&core, "kept-session");
    let current = get_session(&core, "kept-session");
    let note_id = current["note"]["id"].clone();
    let other = note(&core, "Unrelated exact original body");
    let other_trash = remove_note(&core, &other);
    let other_raw = raw(&core, "local_trash", other_trash.as_str().unwrap());
    let owner = core
        .call(
            "projects.save",
            json!({"name":"Relations","noteIds":[note_id],"sessionIds":["kept-session"]}),
        )
        .unwrap();
    let archived_owner = remove_project(&core, &owner);
    let session_trash = remove_session(&core, &original, true);
    let old_note_trash = core
        .call("local.trash.list", json!({"kind":"note"}))
        .unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["objectId"] == note_id)
        .unwrap()["id"]
        .clone();
    core.call(
        "local.trash.restore",
        json!({"trashId":old_note_trash,"confirmed":true}),
    )
    .unwrap();
    let restored = core.call("notes.get", json!({"id":note_id})).unwrap()["note"].clone();
    let latest = remove_note(&core, &restored);
    purge(&core, vec![latest], "detach-note");
    assert_eq!(
        raw(&core, "local_trash", other_trash.as_str().unwrap()),
        other_raw
    );
    let session_record: Value =
        serde_json::from_str(&raw(&core, "local_trash", session_trash.as_str().unwrap())).unwrap();
    assert!(session_record["noteTrashId"].is_null());
    assert!(session_record["snapshot"]["session"]["noteId"].is_null());
    assert!(session_record["snapshot"]["managedNotes"]
        .as_array()
        .unwrap()
        .is_empty());
    let project_record: Value =
        serde_json::from_str(&raw(&core, "local_trash", archived_owner.as_str().unwrap())).unwrap();
    assert!(project_record["snapshot"]["project"]["noteIds"]
        .as_array()
        .unwrap()
        .is_empty());
    core.call(
        "local.trash.restore",
        json!({"trashId":session_trash,"confirmed":true}),
    )
    .unwrap();
    let detached = get_session(&core, "kept-session");
    assert!(detached["session"]["noteId"].is_null());
    assert!(detached["note"].is_null());
    assert!(
        !crate::reading::notes::refresh(&core.db.lock().unwrap(), &detached["session"], true)
            .unwrap()
    );
    assert_eq!(count(&core, "notes"), 1);
    assert_eq!(count(&core, "reading_notes"), 0);
}

#[test]
fn internal_settings_are_not_writable_or_exported_by_the_public_settings_api() {
    let (_temp, core) = crate::test_support::core();
    let original = note(&core, "privatebody");
    purge(
        &core,
        vec![remove_note(&core, &original)],
        "private-settings",
    );
    let before = state(&core.db.lock().unwrap()).unwrap();
    for key in [STATE_KEY, "_localLifecycleFuture"] {
        assert!(core
            .call("settings.set", json!({"key":key,"value":null}))
            .is_err());
    }
    assert_eq!(state(&core.db.lock().unwrap()).unwrap(), before);
    assert!(!core
        .call("settings.get", json!({}))
        .unwrap()
        .to_string()
        .contains(STATE_KEY));
    core.call("settings.set", json!({"key":"theme","value":"dark"}))
        .unwrap();
}

#[test]
fn explicit_backup_restore_restores_historical_contents_and_the_backed_up_tombstone_state() {
    let (temp, core) = crate::test_support::core();
    let original = note(&core, "Historical original");
    let id = text(&original, "id");
    let backup = core.call("backup", json!({})).unwrap();
    let source = PathBuf::from(text(&backup, "path")).join("workbench.sqlite");
    let original_backup_bytes = fs::read(&source).unwrap();
    purge(
        &core,
        vec![remove_note(&core, &original)],
        "before-backup-restore",
    );
    assert!(crate::local_lifecycle::deleted(&core.db.lock().unwrap(), "note", id).unwrap());
    let erased_backup = core.call("backup", json!({})).unwrap();
    core.call(
        "backup.restore",
        json!({"path":backup["path"],"confirmed":true}),
    )
    .unwrap();
    assert_eq!(fs::read(&source).unwrap(), original_backup_bytes);
    assert!(!crate::local_lifecycle::deleted(&core.db.lock().unwrap(), "note", id).unwrap());
    assert_eq!(
        core.call("notes.get", json!({"id":id})).unwrap()["note"]["content"],
        "Historical original"
    );
    assert_eq!(
        core.call(
            "local.trash.purge.get",
            json!({"workspaceId":workspace(&core),"operationId":"before-backup-restore"})
        )
        .unwrap()["found"],
        false
    );
    core.call(
        "backup.restore",
        json!({"path":erased_backup["path"],"confirmed":true}),
    )
    .unwrap();
    assert!(crate::local_lifecycle::deleted(&core.db.lock().unwrap(), "note", id).unwrap());
    assert_eq!(count(&core, "notes"), 0);
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert!(reopened
        .call("notes.save", json!({"id":id,"content":"Late"}))
        .is_err());
}

#[test]
fn frozen_old_schemas_open_purge_new_objects_and_reopen_without_changing_original_rows_or_files() {
    for schema in [2, 3, 4, 5] {
        let temp = tempfile::tempdir().unwrap();
        let db = if schema == 5 {
            let seed_root = temp.path().join("seed");
            drop(crate::agent_data_compatibility_tests::old_workspace_at_schema(&seed_root, 4));
            fs::create_dir_all(temp.path().join("vault/notes")).unwrap();
            fs::copy(
                seed_root.join("vault/notes/note-old.md"),
                temp.path().join("vault/notes/note-old.md"),
            )
            .unwrap();
            fs::copy(
                seed_root.join("original.pdf"),
                temp.path().join("original.pdf"),
            )
            .unwrap();
            let db = Connection::open(temp.path().join("workbench.sqlite")).unwrap();
            db.execute_batch(include_str!(
                "../../tests/fixtures/agent-data-schema-0.1.5-stage-c.sql"
            ))
            .unwrap();
            db.execute(
                "ATTACH DATABASE ?1 AS seed",
                [seed_root
                    .join("workbench.sqlite")
                    .to_string_lossy()
                    .as_ref()],
            )
            .unwrap();
            for table in [
                "settings",
                "papers",
                "attachments",
                "notes",
                "projects",
                "agent_sessions",
                "summary_templates",
                "mineru_overrides",
            ] {
                db.execute(
                    &format!("INSERT INTO main.{table} SELECT * FROM seed.{table}"),
                    [],
                )
                .unwrap();
            }
            db.execute_batch("DETACH DATABASE seed").unwrap();
            db
        } else {
            crate::agent_data_compatibility_tests::old_workspace_at_schema(temp.path(), schema)
        };
        drop(db);
        let core = Core::open(temp.path()).unwrap();
        let expected = crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap());
        let pdf = fs::read(temp.path().join("original.pdf")).unwrap();
        let markdown = fs::read(temp.path().join("vault/notes/note-old.md")).unwrap();
        let added = note(&core, "New expendable synthetic note");
        purge(
            &core,
            vec![remove_note(&core, &added)],
            &format!("old-schema-{schema}"),
        );
        let mut actual =
            crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap());
        actual
            .get_mut("settings")
            .unwrap()
            .retain(|row| !row.contains(STATE_KEY));
        assert_eq!(actual, expected, "schema {schema}");
        assert_eq!(fs::read(temp.path().join("original.pdf")).unwrap(), pdf);
        assert_eq!(
            fs::read(temp.path().join("vault/notes/note-old.md")).unwrap(),
            markdown
        );
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        let mut actual =
            crate::agent_data_compatibility_tests::legacy_rows(&reopened.db.lock().unwrap());
        actual
            .get_mut("settings")
            .unwrap()
            .retain(|row| !row.contains(STATE_KEY));
        assert_eq!(actual, expected, "reopened schema {schema}");
        assert_eq!(
            reopened
                .db
                .lock()
                .unwrap()
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            6
        );
    }
}

#[test]
fn relationship_changes_after_preview_require_a_new_confirmation() {
    let (_temp, core) = crate::test_support::core();
    let original = note(&core, "Original body");
    let owner = core
        .call(
            "projects.save",
            json!({"name":"Owning project","noteIds":[original["id"]]}),
        )
        .unwrap();
    let trash = remove_note(&core, &original);
    let selected = preview(&core, vec![trash]);
    let mut changed: Value =
        serde_json::from_str(&raw(&core, "projects", text(&owner, "id"))).unwrap();
    changed["noteIds"] = json!([]);
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE projects SET data=?1 WHERE id=?2",
            params![changed.to_string(), text(&owner, "id")],
        )
        .unwrap();
    let before = snapshot(&core);
    assert!(core
        .call("local.trash.purge", request(&selected, "association-drift"))
        .unwrap_err()
        .contains("重新预览"));
    assert_eq!(snapshot(&core), before);
    assert_eq!(count(&core, "notes"), 1);
}

#[test]
fn late_restore_cannot_recreate_a_file_after_a_newer_purge_commits() {
    let (temp, core) = crate::test_support::core();
    let original = note(&core, "Original archive");
    let id = text(&original, "id").to_string();
    let trash = remove_note(&core, &original);
    let path = core.paths.notes().join(format!("{id}.md"));
    fs::remove_file(&path).unwrap();
    let other = Core::open(temp.path()).unwrap();
    let guarded_id = id.clone();
    let guard = hook(move |phase| {
        if phase == "after_restore_database" {
            let restored =
                other.call("notes.get", json!({"id":guarded_id})).unwrap()["note"].clone();
            purge(
                &other,
                vec![remove_note(&other, &restored)],
                "late-restore-purge",
            );
        }
    });
    let result = core
        .call(
            "local.trash.restore",
            json!({"trashId":trash,"confirmed":true}),
        )
        .unwrap();
    drop(guard);
    assert_eq!(result["projection"]["status"], "failed");
    assert!(!path.exists());
    assert_eq!(count(&core, "notes"), 0);
    assert!(crate::local_lifecycle::deleted(&core.db.lock().unwrap(), "note", &id).unwrap());
}

#[test]
fn archived_file_restore_holds_the_database_write_lock_until_its_file_write_finishes() {
    let (temp, core) = crate::test_support::core();
    let original = note(&core, "Original archive");
    let trash = remove_note(&core, &original);
    let path = core
        .paths
        .notes()
        .join(format!("{}.md", text(&original, "id")));
    fs::remove_file(&path).unwrap();
    let competitor = Connection::open(temp.path().join("workbench.sqlite")).unwrap();
    competitor
        .busy_timeout(std::time::Duration::from_millis(5))
        .unwrap();
    let reached = std::rc::Rc::new(std::cell::Cell::new(false));
    let marker = reached.clone();
    let guard = hook(move |phase| {
        if phase == "while_restore_file_locked" {
            marker.set(true);
            assert!(competitor.execute_batch("BEGIN IMMEDIATE").is_err());
        }
    });
    let result = core
        .call(
            "local.trash.restore",
            json!({"trashId":trash,"confirmed":true}),
        )
        .unwrap();
    drop(guard);
    assert!(reached.get());
    assert_ne!(result["projection"]["status"], "failed");
    assert_eq!(fs::read_to_string(path).unwrap(), "Original archive");
}

#[cfg(windows)]
#[test]
fn verified_windows_handle_blocks_late_write_and_replacement_before_exact_file_deletion() {
    let (_temp, core) = crate::test_support::core();
    let original = note(&core, "Original bytes");
    let trash = remove_note(&core, &original);
    let path = core
        .paths
        .notes()
        .join(format!("{}.md", text(&original, "id")));
    let guard_path = path.clone();
    let reached = std::rc::Rc::new(std::cell::Cell::new(false));
    let marker = reached.clone();
    let guard = hook(move |phase| {
        if phase == "after_file_handle_verified" {
            marker.set(true);
            assert!(fs::write(&guard_path, "A late independent write").is_err());
            assert!(fs::rename(&guard_path, guard_path.with_extension("replacement.md")).is_err());
        }
    });
    let result = purge(&core, vec![trash], "handle-erasure");
    drop(guard);
    assert!(reached.get());
    assert_eq!(result["status"], "completed");
    assert!(!path.exists());
    assert!(!path.with_extension("replacement.md").exists());
}

#[cfg(windows)]
#[test]
fn a_file_open_for_independent_edit_is_partial_until_the_same_operation_can_retry() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_temp, core) = crate::test_support::core();
    let original = note(&core, "Original bytes");
    let trash = remove_note(&core, &original);
    let path = core
        .paths
        .notes()
        .join(format!("{}.md", text(&original, "id")));
    let opened = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    let result = purge(&core, vec![trash], "locked-file-erasure");
    assert_eq!(result["status"], "partial");
    assert!(path.exists());
    assert_eq!(count(&core, "notes"), 0);
    drop(opened);
    assert_eq!(
        core.call(
            "local.trash.purge.retry",
            json!({"workspaceId":workspace(&core),"operationId":"locked-file-erasure"})
        )
        .unwrap()["status"],
        "completed"
    );
    assert!(!path.exists());
}

#[cfg(windows)]
#[test]
fn a_late_junction_in_a_managed_tree_is_never_followed_or_recursively_deleted() {
    let (temp, core) = crate::test_support::core();
    let project = project(&core);
    let source = temp.path().join("source.md");
    fs::write(&source, "Original source").unwrap();
    let file = import(&core, &project, &source);
    let trash = remove_project(&core, &project);
    let tree = core.paths.vault_dir.join(text(&file, "relativeRoot"));
    let parked = temp.path().join("parked-original-tree");
    let external = temp.path().join("external-directory");
    fs::create_dir(&external).unwrap();
    fs::write(external.join("source.md"), "External source protected").unwrap();
    let moved = tree.clone();
    let target = external.clone();
    let guard = hook(move |phase| {
        if phase == "after_database_delete" {
            fs::rename(&moved, &parked).unwrap();
            let result=std::process::Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command","$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:RWB_JUNCTION_PATH -Target $env:RWB_JUNCTION_TARGET | Out-Null"]).env("RWB_JUNCTION_PATH",&moved).env("RWB_JUNCTION_TARGET",&target).output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    });
    let result = purge(&core, vec![trash], "junction-erasure");
    drop(guard);
    assert_eq!(result["status"], "partial");
    assert!(result["files"]
        .as_array()
        .unwrap()
        .iter()
        .all(|file| file["status"] == "pending"));
    assert_eq!(
        fs::read_to_string(external.join("source.md")).unwrap(),
        "External source protected"
    );
    assert!(tree.exists());
}

#[test]
fn erasure_removes_sync_relations_and_old_projection_or_sync_requests_do_not_recreate_them() {
    let (_temp, core) = crate::test_support::core();
    let original = session(&core, "sync-erasure");
    let before = get_session(&core, "sync-erasure");
    let note_id = text(&before["note"], "id");
    let path = core.paths.notes().join(format!("{note_id}.md"));
    fs::write(&path, "Independent file copy").unwrap();
    let projection = core
        .call("notes.projection.status", json!({"id":note_id}))
        .unwrap()["items"][0]
        .clone();
    let binding = json!({"id":"binding-erasure","noteId":note_id,"sessionId":"sync-erasure","authorized":false,"libraryIdentity":"synthetic-library","zoteroNoteKey":"SYNTH001"});
    let operation = json!({"id":"sync-operation-erasure","bindingId":"binding-erasure","state":"pending","revision":1});
    {
        let db = core.db.lock().unwrap();
        db.execute("INSERT INTO note_sync_bindings VALUES('binding-erasure','sync-erasure',?1,?2,'fixture-time')",params![note_id,binding.to_string()]).unwrap();
        db.execute("INSERT INTO note_sync_operations VALUES('sync-operation-erasure','binding-erasure',1,'pending',?1,'fixture-time')",[operation.to_string()]).unwrap();
    }
    let session_trash = remove_session(&core, &original, true);
    let note_trash = core
        .call("local.trash.list", json!({"kind":"note"}))
        .unwrap()["items"][0]["id"]
        .clone();
    let result = purge(
        &core,
        vec![session_trash, note_trash],
        "sync-relations-erasure",
    );
    assert_eq!(result["status"], "completed");
    assert_eq!(count(&core, "note_sync_bindings"), 0);
    assert_eq!(count(&core, "note_sync_operations"), 0);
    assert!(core.call("notes.projection.repair",json!({"id":note_id,"resolution":"file","confirmed":true,"operationId":"late-projection","expectedDatabaseHash":projection["current"]["databaseHash"],"expectedFileHash":projection["current"]["fileHash"],"lifecycleToken":projection["lifecycleToken"]})).is_err());
    let queued = core
        .call("notes.sync.run", json!({"bindingId":"binding-erasure"}))
        .unwrap();
    assert_eq!(queued["sent"], false);
    assert!(queued["items"].as_array().unwrap().is_empty());
    assert!(core.call("notes.sync.resolve",json!({"bindingId":"binding-erasure","operationId":"sync-operation-erasure","confirmed":true})).is_err());
    assert_eq!(count(&core, "notes"), 0);
    assert_eq!(count(&core, "note_sync_bindings"), 0);
    assert!(!path.exists());
}

#[test]
fn summary_import_keeps_original_history_but_cannot_revive_its_purged_session_or_note() {
    let (_temp, core) = crate::test_support::core();
    let run_id = "synthetic-summary-history";
    let run = json!({"id":run_id,"paperId":"synthetic-paper","paper":{"title":"Synthetic paper"},"template":{"name":"Saved template"},"source":{"paperId":"synthetic-paper"},"status":"done","createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:01:00Z","steps":[{"id":"one","title":"Saved step","status":"done","prompt":"Saved original question","text":"Saved original answer $x=5$","startedAt":"2026-01-01T00:00:00Z","finishedAt":"2026-01-01T00:01:00Z"}]});
    core.db.lock().unwrap().execute("INSERT INTO summary_runs VALUES(?1,'synthetic-paper','done',?2,'fixture-time','fixture-time')",params![run_id,run.to_string()]).unwrap();
    let imported = core
        .call("summaries.conversation.open", json!({"runId":run_id}))
        .unwrap();
    let id = text(&imported, "sessionId");
    let current = get_session(&core, id);
    let before = raw(&core, "summary_runs", run_id);
    let session_trash = remove_session(&core, &current["session"], true);
    let note_trash = core
        .call("local.trash.list", json!({"kind":"note"}))
        .unwrap()["items"][0]["id"]
        .clone();
    purge(
        &core,
        vec![session_trash, note_trash],
        "summary-import-erasure",
    );
    assert_eq!(raw(&core, "summary_runs", run_id), before);
    assert!(core
        .call("summaries.conversation.open", json!({"runId":run_id}))
        .unwrap_err()
        .contains("永久删除"));
    assert_eq!(count(&core, "agent_sessions"), 0);
    assert_eq!(count(&core, "notes"), 0);
    let mut saved: Value = serde_json::from_str(&before).unwrap();
    saved["readingSessionId"] = Value::Null;
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE summary_runs SET data=?1 WHERE id=?2",
            params![saved.to_string(), run_id],
        )
        .unwrap();
    assert!(core
        .call("summaries.conversation.open", json!({"runId":run_id}))
        .unwrap_err()
        .contains("永久删除"));
    assert_eq!(count(&core, "agent_sessions"), 0);
    assert_eq!(count(&core, "notes"), 0);
}

#[cfg(windows)]
fn junction(path: &std::path::Path, target: &std::path::Path) {
    let result=std::process::Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command","$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:RWB_JUNCTION_PATH -Target $env:RWB_JUNCTION_TARGET | Out-Null"]).env("RWB_JUNCTION_PATH",path).env("RWB_JUNCTION_TARGET",target).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[cfg(windows)]
#[test]
fn an_ancestor_swapped_to_a_same_bytes_external_junction_is_rejected_before_file_open() {
    let (temp, core) = crate::test_support::core();
    let original = note(&core, "Original bytes");
    let trash = remove_note(&core, &original);
    let notes = core.paths.notes();
    let parked = temp.path().join("parked-notes");
    let external = temp.path().join("external");
    fs::create_dir(&external).unwrap();
    let filename = format!("{}.md", text(&original, "id"));
    fs::write(external.join(&filename), "Original bytes").unwrap();
    let guarded_notes = notes.clone();
    let guarded_parked = parked.clone();
    let guarded_external = external.clone();
    let opened = std::rc::Rc::new(std::cell::Cell::new(false));
    let marker = opened.clone();
    let guard = hook(move |phase| {
        if phase == "before_delete_ancestor_pinning" {
            fs::rename(&guarded_notes, &guarded_parked).unwrap();
            junction(&guarded_notes, &guarded_external);
        }
        if phase == "after_delete_file_open" {
            marker.set(true);
            fs::remove_dir(&guarded_notes).unwrap();
            fs::rename(&guarded_parked, &guarded_notes).unwrap();
        }
    });
    let result = purge(&core, vec![trash], "ancestor-swap-before-pinning");
    drop(guard);
    assert_eq!(result["status"], "partial");
    assert!(!opened.get());
    assert_eq!(
        fs::read_to_string(external.join(&filename)).unwrap(),
        "Original bytes"
    );
    fs::remove_dir(&notes).unwrap();
    fs::rename(&parked, &notes).unwrap();
    assert_eq!(
        fs::read_to_string(notes.join(filename)).unwrap(),
        "Original bytes"
    );
}

#[cfg(windows)]
#[test]
fn pinned_ancestors_block_the_temporary_junction_swap_before_file_open() {
    let (temp, core) = crate::test_support::core();
    let original = note(&core, "Original bytes");
    let trash = remove_note(&core, &original);
    let notes = core.paths.notes();
    let path = notes.join(format!("{}.md", text(&original, "id")));
    let parked = temp.path().join("attempted-parent-replacement");
    let external = temp.path().join("external");
    fs::create_dir(&external).unwrap();
    let filename = format!("{}.md", text(&original, "id"));
    fs::write(external.join(&filename), "Original bytes").unwrap();
    let reached = std::rc::Rc::new(std::cell::Cell::new(false));
    let marker = reached.clone();
    let guard = hook(move |phase| {
        if phase == "after_delete_ancestors_pinned" {
            marker.set(true);
            assert!(fs::rename(&notes, &parked).is_err());
        }
    });
    let result = purge(&core, vec![trash], "ancestor-swap-after-pinning");
    drop(guard);
    assert!(reached.get());
    assert_eq!(result["status"], "completed");
    assert!(!path.exists());
    assert_eq!(
        fs::read_to_string(external.join(filename)).unwrap(),
        "Original bytes"
    );
}

#[cfg(windows)]
fn change_junction_in_place(path: &std::path::Path, target: Option<&std::path::Path>) {
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
        },
        System::{
            Ioctl::{FSCTL_DELETE_REPARSE_POINT, FSCTL_SET_REPARSE_POINT},
            IO::DeviceIoControl,
        },
    };
    let handle = fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .unwrap();
    // The native mount-point buffer retains the directory object itself. This
    // exercises FSCTL mutation without renaming the pinned directory.
    let mut buffer = Vec::new();
    buffer.extend_from_slice(&0xa0000003u32.to_le_bytes());
    if let Some(target) = target {
        let print = target.as_os_str().encode_wide().collect::<Vec<_>>();
        let substitute = std::ffi::OsString::from(format!("\\??\\{}", target.display()))
            .encode_wide()
            .collect::<Vec<_>>();
        let bytes = ((substitute.len() + print.len() + 2) * 2) as u16;
        buffer.extend_from_slice(&(8u16 + bytes).to_le_bytes());
        buffer.extend_from_slice(&0u16.to_le_bytes());
        buffer.extend_from_slice(&0u16.to_le_bytes());
        buffer.extend_from_slice(&((substitute.len() * 2) as u16).to_le_bytes());
        buffer.extend_from_slice(&(((substitute.len() + 1) * 2) as u16).to_le_bytes());
        buffer.extend_from_slice(&((print.len() * 2) as u16).to_le_bytes());
        for unit in substitute.into_iter().chain([0]).chain(print).chain([0]) {
            buffer.extend_from_slice(&unit.to_le_bytes());
        }
    } else {
        buffer.extend_from_slice(&[0; 4]);
    }
    let mut returned = 0;
    let success = unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            if target.is_some() {
                FSCTL_SET_REPARSE_POINT
            } else {
                FSCTL_DELETE_REPARSE_POINT
            },
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(success, 0, "{}", std::io::Error::last_os_error());
}

#[cfg(windows)]
#[test]
fn final_handle_path_rejects_an_in_place_junction_that_is_restored_after_file_open() {
    let (temp, core) = crate::test_support::core();
    let original = note(&core, "Original bytes");
    let trash = remove_note(&core, &original);
    let notes = core.paths.notes();
    let filename = format!("{}.md", text(&original, "id"));
    let path = notes.join(&filename);
    let parked = temp.path().join("parked-note.md");
    let external = temp.path().join("external");
    fs::create_dir(&external).unwrap();
    fs::write(external.join(&filename), "Original bytes").unwrap();
    let guarded_path = path.clone();
    let guarded_notes = notes.clone();
    let guarded_parked = parked.clone();
    let guarded_external = external.clone();
    let opened = std::rc::Rc::new(std::cell::Cell::new(false));
    let marker = opened.clone();
    let guard = hook(move |phase| {
        if phase == "after_delete_ancestors_pinned" {
            fs::rename(&guarded_path, &guarded_parked).unwrap();
            change_junction_in_place(&guarded_notes, Some(&guarded_external));
        }
        if phase == "after_delete_file_open" {
            marker.set(true);
            change_junction_in_place(&guarded_notes, None);
            fs::rename(&guarded_parked, &guarded_path).unwrap();
        }
    });
    let result = purge(&core, vec![trash], "in-place-ancestor-reparse");
    drop(guard);
    assert!(
        opened.get(),
        "the in-place attack must reach the external handle"
    );
    assert_eq!(result["status"], "partial");
    assert_eq!(result["pendingFiles"], 1);
    assert!(
        result["files"][0]["message"]
            .as_str()
            .unwrap()
            .contains("实际归属"),
        "{result}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "Original bytes");
    assert_eq!(
        fs::read_to_string(external.join(filename)).unwrap(),
        "Original bytes"
    );
}

#[cfg(windows)]
#[test]
fn each_pinned_ancestor_rejects_a_parent_opened_through_a_temporary_in_place_junction() {
    let temp = tempfile::tempdir().unwrap();
    let managed = temp.path().join("managed");
    let child = managed.join("child");
    let path = child.join("content.md");
    let parked = temp.path().join("parked-child");
    let external = temp.path().join("external");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir_all(external.join("child")).unwrap();
    fs::write(&path, "Original bytes").unwrap();
    fs::write(external.join("child/content.md"), "Original bytes").unwrap();
    let managed_depth = managed.ancestors().count();
    let seen = std::rc::Rc::new(std::cell::Cell::new(0));
    let marker = seen.clone();
    let guarded_managed = managed.clone();
    let guarded_child = child.clone();
    let guarded_parked = parked.clone();
    let guard = hook(move |phase| {
        if phase == "after_delete_ancestor_pinned" {
            marker.set(marker.get() + 1);
            if marker.get() == managed_depth {
                fs::rename(&guarded_child, &guarded_parked).unwrap();
                change_junction_in_place(&guarded_managed, Some(&external));
            }
        }
    });
    let result = pin_delete_ancestors(&path);
    drop(guard);
    assert_eq!(seen.get(), managed_depth);
    let message = result.unwrap_err();
    assert!(message.contains("祖先句柄实际归属"), "{message}");
    change_junction_in_place(&managed, None);
    fs::rename(&parked, &child).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "Original bytes");
    assert_eq!(
        fs::read_to_string(temp.path().join("external/child/content.md")).unwrap(),
        "Original bytes"
    );
}
