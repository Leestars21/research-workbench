use super::*;
use crate::test_support;

fn note(core: &Core, content: &str) -> Value {
    core.call(
        "notes.save",
        json!({"title":"Synthetic research note","paperId":"fixture-paper","content":content}),
    )
    .unwrap()["note"]
        .clone()
}

fn create_session(core: &Core, name: &str) -> Value {
    core.call("reading.create",json!({"id":name,"title":"Synthetic local session","paperId":"fixture-paper","providerThreadId":"synthetic-external-thread"})).unwrap()["session"].clone()
}

fn get(core: &Core, id: &str) -> Value {
    core.call("reading.get", json!({"sessionId":id})).unwrap()
}

fn delete_note(core: &Core, note: &Value) -> Value {
    core.call(
        "notes.delete",
        json!({"id":note["id"],"confirmed":true,"expectedUpdatedAt":note["updatedAt"]}),
    )
    .unwrap()
}

fn restore(core: &Core, trash_id: &Value) -> Value {
    core.call(
        "local.trash.restore",
        json!({"trashId":trash_id,"confirmed":true}),
    )
    .unwrap()
}

#[test]
fn deleting_a_note_hides_it_in_lists_search_and_reads_and_restores_exact_content() {
    let (temp, core) = test_support::core();
    let body = "# Synthetic\n\nrecoverymarker $x$\n\n$$\ny=x^2\n$$\n\n![synthetic](data:image/png;base64,iVBORw0KGgo=)";
    let original = note(&core, body);
    let note_id = text(&original, "id");
    let path = core.paths.notes().join(format!("{note_id}.md"));
    let bytes = fs::read(&path).unwrap();
    assert_eq!(
        core.call("notes.search", json!({"query":"recoverymarker"}))
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(core
        .call(
            "notes.delete",
            json!({"id":note_id,"confirmed":false,"expectedUpdatedAt":original["updatedAt"]})
        )
        .is_err());
    assert!(core
        .call(
            "notes.delete",
            json!({"id":note_id,"confirmed":true,"expectedUpdatedAt":"stale"})
        )
        .is_err());
    let deleted = delete_note(&core, &original);
    assert_eq!(deleted["zoteroModified"], false);
    assert!(core.call("notes.list", json!({})).unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(core
        .call("notes.search", json!({"query":"recoverymarker"}))
        .unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(core.call("notes.get", json!({"id":note_id})).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    // Simulate the file being moved independently. Reopening and projection repair
    // must not regenerate a deleted note before an explicit restoration.
    fs::rename(&path, temp.path().join("preserved-original.md")).unwrap();
    let trash_id = deleted["undo"]["trashId"].clone();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert!(!path.exists());
    reopened
        .call("notes.projection.repair", json!({"id":note_id}))
        .unwrap();
    assert!(!path.exists());
    assert_eq!(
        reopened
            .call("local.trash.list", json!({"kind":"note"}))
            .unwrap()["items"][0]["id"],
        trash_id
    );
    assert_eq!(restore(&reopened, &trash_id)["status"], "restored");
    assert_eq!(
        reopened.call("notes.get", json!({"id":note_id})).unwrap()["note"]["content"],
        body
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(
        reopened
            .call("notes.search", json!({"query":"recoverymarker"}))
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        reopened.call("local.trash.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn stale_editor_requests_cannot_overwrite_a_deleted_or_restored_note() {
    let (_temp, core) = test_support::core();
    let original = note(&core, "Saved human content");
    let deleted = delete_note(&core, &original);
    let stale = json!({"id":original["id"],"paperId":"fixture-paper","title":"Stale title","content":"late stale write","expectedUpdatedAt":original["updatedAt"]});
    assert!(core
        .call("notes.save", stale.clone())
        .unwrap_err()
        .contains("回收站"));
    restore(&core, &deleted["undo"]["trashId"]);
    assert!(core
        .call("notes.save", stale)
        .unwrap_err()
        .contains("其他窗口"));
    assert!(core
        .call(
            "notes.delete",
            json!({"id":original["id"],"confirmed":true,"expectedUpdatedAt":original["updatedAt"]})
        )
        .is_err());
    assert!(core
        .call(
            "notes.save",
            json!({"id":original["id"],"content":"unversioned late write"})
        )
        .unwrap_err()
        .contains("重新读取"));
    let current = core
        .call("notes.get", json!({"id":original["id"]}))
        .unwrap()["note"]
        .clone();
    core.call("notes.save",json!({"id":current["id"],"paperId":current["paperId"],"title":current["title"],"content":"New explicit edit","expectedUpdatedAt":current["updatedAt"]})).unwrap();
    assert_eq!(
        core.call("notes.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_deleted_managed_note_does_not_reappear_from_background_refresh_or_new_generation() {
    let (_temp, core) = test_support::core();
    let session = create_session(&core, "managed-deletion");
    let current = get(&core, "managed-deletion");
    let note = current["note"].clone();
    delete_note(&core, &note);
    let db = core.db.lock().unwrap();
    assert!(!crate::reading::notes::refresh(&db, &session, true).unwrap());
    drop(db);
    assert_eq!(get(&core, "managed-deletion")["noteDeleted"], true);
    assert!(get(&core, "managed-deletion")["note"].is_null());
    assert!(core.call("reading.note.update",json!({"sessionId":"managed-deletion","expectedRevision":note["revision"],"humanContent":"late edit"})).is_err());
    assert!(core.call("reading.begin",json!({"sessionId":"managed-deletion","attemptId":"after-delete","question":"Synthetic question"})).unwrap_err().contains("先恢复"));
    assert!(core.call("notes.list", json!({})).unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn deleting_a_session_keeps_its_note_editable_and_restoration_preserves_new_human_edits() {
    let (_temp, core) = test_support::core();
    create_session(&core, "keep-note");
    core.call("reading.begin",json!({"sessionId":"keep-note","attemptId":"kept-note-answer","question":"Synthetic question"})).unwrap();
    core.call("reading.event",json!({"sessionId":"keep-note","attemptId":"kept-note-answer","eventId":"kept-note-completed","sequence":1,"status":"completed","text":"Synthetic answer"})).unwrap();
    let before = get(&core, "keep-note");
    let deleted = core.call("reading.delete",json!({"sessionId":"keep-note","confirmed":true,"expectedRevision":before["session"]["revision"]})).unwrap();
    assert_eq!(deleted["noteRetained"], true);
    assert_eq!(deleted["providerConversationDeleted"], false);
    assert!(core.call("reading.list", json!({})).unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(core
        .call("reading.get", json!({"sessionId":"keep-note"}))
        .is_err());
    assert!(core.call("reading.save",json!({"sessionId":"keep-note","expectedRevision":before["session"]["revision"],"draft":"late write"})).is_err());
    let kept = core
        .call("notes.get", json!({"id":before["note"]["id"]}))
        .unwrap();
    assert!(kept["managedSessionId"].is_null());
    assert_eq!(kept["note"]["managedBlocks"].as_array().unwrap().len(), 1);
    let current = &kept["note"];
    let edited = "# Independent human research note\n\nKeep my new analysis.";
    core.call("notes.save",json!({"id":current["id"],"paperId":current["paperId"],"title":current["title"],"content":edited,"expectedUpdatedAt":current["updatedAt"]})).unwrap();
    restore(&core, &deleted["undo"]["trashId"]);
    let restored = get(&core, "keep-note");
    assert_eq!(restored["note"]["id"], before["note"]["id"]);
    assert_eq!(restored["note"]["content"], edited);
    assert_eq!(restored["note"]["manualDocument"], true);
    assert_eq!(
        restored["session"]["providerThreadId"],
        "synthetic-external-thread"
    );
    assert_eq!(
        core.call("notes.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn running_sessions_and_their_notes_must_finish_before_deletion() {
    let (_temp, core) = test_support::core();
    create_session(&core, "running-delete");
    core.call("reading.begin",json!({"sessionId":"running-delete","attemptId":"running-attempt","question":"Synthetic question"})).unwrap();
    let current = get(&core, "running-delete");
    assert!(core.call("reading.delete",json!({"sessionId":"running-delete","confirmed":true,"expectedRevision":current["session"]["revision"]})).unwrap_err().contains("仍在生成"));
    assert!(core.call("notes.delete",json!({"id":current["note"]["id"],"confirmed":true,"expectedUpdatedAt":current["note"]["updatedAt"]})).unwrap_err().contains("仍在生成"));
    assert!(core.call("local.trash.list", json!({})).unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    core.call(
        "reading.cancel",
        json!({"sessionId":"running-delete","attemptId":"running-attempt"}),
    )
    .unwrap();
    let ended = get(&core, "running-delete");
    let deleted = core.call("reading.delete",json!({"sessionId":"running-delete","confirmed":true,"expectedRevision":ended["session"]["revision"],"deleteNote":true})).unwrap();
    assert_eq!(deleted["noteRetained"], false);
    assert_eq!(
        core.call("local.trash.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    restore(&core, &deleted["undo"]["trashId"]);
    assert!(!get(&core, "running-delete")["note"].is_null());
    assert_eq!(
        get(&core, "running-delete")["attempts"][0]["status"],
        "cancelled"
    );
}

#[test]
fn pending_draft_conflicts_are_preserved_until_resolved_before_session_deletion() {
    let (_temp, core) = test_support::core();
    let mut session = create_session(&core, "conflicted-delete");
    session["draftConflicts"] = json!([{"id":"conflict-one","status":"pending","base":{"draft":"base"},"local":{"draft":"local"},"remote":{"draft":"remote"}}]);
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET data=?1 WHERE id='conflicted-delete'",
            [session.to_string()],
        )
        .unwrap();
    assert!(core.call("reading.delete",json!({"sessionId":"conflicted-delete","confirmed":true,"expectedRevision":session["revision"]})).unwrap_err().contains("草稿冲突"));
    assert_eq!(
        get(&core, "conflicted-delete")["session"]["draftConflicts"],
        session["draftConflicts"]
    );
    assert!(core.call("local.trash.list", json!({})).unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn undoing_an_older_session_deletion_does_not_restore_a_newer_deleted_note_version() {
    let (_temp, core) = test_support::core();
    create_session(&core, "separate-recovery");
    let before = get(&core, "separate-recovery");
    let session_deleted = core.call("reading.delete",json!({"sessionId":"separate-recovery","confirmed":true,"expectedRevision":before["session"]["revision"],"deleteNote":true})).unwrap();
    let note_trash = core
        .call("local.trash.list", json!({"kind":"note"}))
        .unwrap()["items"][0]["id"]
        .clone();
    restore(&core, &note_trash);
    let restored_note = core
        .call("notes.get", json!({"id":before["note"]["id"]}))
        .unwrap()["note"]
        .clone();
    let latest = delete_note(&core, &restored_note);
    assert!(core
        .call(
            "local.trash.restore",
            json!({"trashId":note_trash,"confirmed":true})
        )
        .unwrap_err()
        .contains("版本已变化"));
    restore(&core, &session_deleted["undo"]["trashId"]);
    assert_eq!(get(&core, "separate-recovery")["noteDeleted"], true);
    assert_eq!(
        core.call("local.trash.list", json!({"kind":"note"}))
            .unwrap()["items"][0]["id"],
        latest["undo"]["trashId"]
    );
}

#[test]
fn file_bytes_from_before_deletion_are_retained_without_overwriting_edits_made_in_the_bin() {
    let (temp, core) = test_support::core();
    let original = note(&core, "Saved database content");
    let path = core
        .paths
        .notes()
        .join(format!("{}.md", text(&original, "id")));
    let external = b"Independent file edit\n\xff";
    fs::write(&path, external).unwrap();
    let deleted = delete_note(&core, &original);
    fs::rename(&path, temp.path().join("retained-file.md")).unwrap();
    let restored = restore(&core, &deleted["undo"]["trashId"]);
    assert_eq!(fs::read(&path).unwrap(), external);
    assert_eq!(restored["projection"]["status"], "conflict");
    let current = core
        .call("notes.get", json!({"id":original["id"]}))
        .unwrap()["note"]
        .clone();
    let deleted_again = delete_note(&core, &current);
    fs::write(&path, b"A later file edit").unwrap();
    restore(&core, &deleted_again["undo"]["trashId"]);
    assert_eq!(fs::read(&path).unwrap(), b"A later file edit");
}

fn file_request(note_id: &str, status: &Value, operation: &str) -> Value {
    json!({"id":note_id,"resolution":"file","confirmed":true,"operationId":operation,"expectedDatabaseHash":status["current"]["databaseHash"],"expectedFileHash":status["current"]["fileHash"],"lifecycleToken":status["lifecycleToken"]})
}

#[test]
fn kept_notes_accept_explicit_file_edits_without_reviving_a_deleted_session() {
    let (_temp, core) = test_support::core();
    create_session(&core, "kept-file-edit");
    let before = get(&core, "kept-file-edit");
    core.call("reading.delete",json!({"sessionId":"kept-file-edit","confirmed":true,"expectedRevision":before["session"]["revision"]})).unwrap();
    let note_id = text(&before["note"], "id");
    let path = core.paths.notes().join(format!("{note_id}.md"));
    fs::write(&path, "Independent file analysis").unwrap();
    let status = core
        .call("notes.projection.status", json!({"id":note_id}))
        .unwrap()["items"][0]
        .clone();
    let result = core
        .call(
            "notes.projection.repair",
            file_request(note_id, &status, "kept-file-operation"),
        )
        .unwrap();
    assert_eq!(result["resolved"], true);
    assert_eq!(
        core.call("notes.get", json!({"id":note_id})).unwrap()["note"]["content"],
        "Independent file analysis"
    );
    assert!(core.call("reading.list", json!({})).unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(core
        .call("reading.get", json!({"sessionId":"kept-file-edit"}))
        .is_err());
}

#[test]
fn stale_projection_requests_cannot_cross_deletion_and_restoration_but_fresh_retries_remain_idempotent(
) {
    let (_temp, core) = test_support::core();
    let original = note(&core, "Database original");
    let note_id = text(&original, "id");
    fs::write(
        core.paths.notes().join(format!("{note_id}.md")),
        "File original",
    )
    .unwrap();
    let before = core
        .call("notes.projection.status", json!({"id":note_id}))
        .unwrap()["items"][0]
        .clone();
    let old_request = file_request(note_id, &before, "old-projection-operation");
    let deleted = delete_note(&core, &original);
    let repeated = delete_note(&core, &original);
    assert_eq!(repeated["reused"], true);
    assert_eq!(repeated["undo"], deleted["undo"]);
    restore(&core, &deleted["undo"]["trashId"]);
    assert!(core
        .call("notes.projection.repair", old_request)
        .unwrap_err()
        .contains("删除或恢复状态已变化"));
    assert_eq!(
        core.call("notes.get", json!({"id":note_id})).unwrap()["note"]["content"],
        "Database original"
    );
    let current = core
        .call("notes.projection.status", json!({"id":note_id}))
        .unwrap()["items"][0]
        .clone();
    assert!(text(&current, "lifecycleToken").ends_with(":restored"));
    let fresh = file_request(note_id, &current, "fresh-projection-operation");
    assert_eq!(
        core.call("notes.projection.repair", fresh.clone()).unwrap()["resolved"],
        true
    );
    let timestamp =
        core.call("notes.get", json!({"id":note_id})).unwrap()["note"]["updatedAt"].clone();
    assert_eq!(
        core.call("notes.projection.repair", fresh).unwrap()["resolved"],
        true
    );
    assert_eq!(
        core.call("notes.get", json!({"id":note_id})).unwrap()["note"]["updatedAt"],
        timestamp
    );
}

#[test]
fn editing_a_whole_managed_note_is_immediately_readable_and_future_answers_preserve_the_manual_body(
) {
    let (_temp, core) = test_support::core();
    create_session(&core, "whole-note-edit");
    let current = get(&core, "whole-note-edit")["note"].clone();
    let body = "# My own structured note\n\nI edited the whole document.";
    let saved = core.call("notes.save",json!({"id":current["id"],"paperId":current["paperId"],"title":current["title"],"content":body,"expectedUpdatedAt":current["updatedAt"]})).unwrap();
    assert_eq!(saved["note"]["manualDocument"], true);
    assert_eq!(
        core.call("notes.get", json!({"id":current["id"]})).unwrap()["note"]["content"],
        body
    );
    core.call("reading.begin",json!({"sessionId":"whole-note-edit","attemptId":"after-manual-edit","question":"Synthetic question"})).unwrap();
    core.call("reading.event",json!({"sessionId":"whole-note-edit","attemptId":"after-manual-edit","eventId":"completed-after-edit","sequence":1,"status":"completed","text":"Synthetic new answer"})).unwrap();
    let later = get(&core, "whole-note-edit");
    assert_eq!(later["note"]["content"], body);
    assert!(later["note"]["contentConflict"].is_object());
    assert_eq!(
        core.call("notes.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn whole_note_edits_keep_managed_revisions_and_reject_stale_management_requests() {
    let (_temp, core) = test_support::core();
    create_session(&core, "whole-note-cas");
    let first = get(&core, "whole-note-cas")["note"].clone();
    let save_whole = |previous: &Value, content: &str| {
        core.call(
            "notes.save",
            json!({
                "id": previous["id"], "paperId": previous["paperId"],
                "title": previous["title"], "content": content,
                "expectedUpdatedAt": previous["updatedAt"]
            }),
        )
        .unwrap()["note"]
            .clone()
    };
    let edited = save_whole(&first, "First manual document");
    assert_eq!(edited["revision"], first["revision"]);
    core.call(
        "reading.begin",
        json!({
            "sessionId": "whole-note-cas", "attemptId": "whole-note-cas-answer",
            "question": "Synthetic question"
        }),
    )
    .unwrap();
    core.call(
        "reading.event",
        json!({
            "sessionId": "whole-note-cas", "attemptId": "whole-note-cas-answer",
            "eventId": "whole-note-cas-completed", "sequence": 1,
            "status": "completed", "text": "Synthetic generated answer"
        }),
    )
    .unwrap();
    let before = get(&core, "whole-note-cas")["note"].clone();
    assert!(before["contentConflict"].is_object());
    let current = save_whole(&before, "Latest manual document");
    assert_eq!(current["revision"], before["revision"]);
    assert_ne!(current["updatedAt"], before["updatedAt"]);
    assert_eq!(
        current["contentConflict"]["local"],
        "Latest manual document"
    );
    assert_eq!(
        current["contentConflict"]["previousLocal"],
        "First manual document"
    );
    for stale in [
        json!({"resolution":"incoming"}),
        json!({"humanContent":"Stale human supplement"}),
    ] {
        let mut request = stale;
        request["sessionId"] = json!("whole-note-cas");
        request["expectedRevision"] = before["revision"].clone();
        request["expectedUpdatedAt"] = before["updatedAt"].clone();
        assert!(core
            .call("reading.note.update", request)
            .unwrap_err()
            .contains("正文"));
    }
    let unchanged = get(&core, "whole-note-cas")["note"].clone();
    assert_eq!(unchanged["content"], "Latest manual document");
    assert_eq!(unchanged["revision"], current["revision"]);
    assert_eq!(unchanged["humanContent"], before["humanContent"]);
    let resolved = core
        .call(
            "reading.note.update",
            json!({
                "sessionId":"whole-note-cas", "expectedRevision":current["revision"],
                "expectedUpdatedAt":current["updatedAt"], "resolution":"local"
            }),
        )
        .unwrap();
    assert_eq!(resolved["note"]["content"], "Latest manual document");
    assert!(resolved["note"]["contentConflict"].is_null());
}
