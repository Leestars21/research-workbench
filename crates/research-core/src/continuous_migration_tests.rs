use crate::{hash, text, Core, SCHEMA_VERSION};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::fs;

fn old_workspace(root: &std::path::Path) {
    fs::create_dir_all(root.join("vault/notes")).unwrap();
    let db = Connection::open(root.join("workbench.sqlite")).unwrap();
    // Freeze the full shipped schema; current schema edits cannot change this fixture.
    db.execute_batch(include_str!("../tests/fixtures/schema-0.1.4.sql")).unwrap();
    db.execute_batch("PRAGMA user_version=2;").unwrap();
    db.execute("INSERT INTO notes(id,paper_id,title,content,updated_at) VALUES('note-old','p-old','Saved note','Human content','old-revision')", []).unwrap();
    db.execute("INSERT INTO settings(key,value,updated_at) VALUES('workspace',?1,'old-revision')", [json!({"prompt":"Unsent draft","messages":[{"text":"Historical answer"}],"tabs":[{"paperId":"p-old","page":4}]}).to_string()]).unwrap();
    db.execute(
        "INSERT INTO agent_sessions(id,data,updated_at) VALUES('session-old',?1,'old-revision')",
        [json!({"id":"session-old","draft":"Older saved session"}).to_string()],
    )
    .unwrap();
    fs::write(root.join("vault/notes/note-old.md"), "Human content").unwrap();
}

#[test]
fn populated_schema_two_migrates_with_a_verified_backup_and_reopens_idempotently() {
    let temporary = tempfile::tempdir().unwrap();
    old_workspace(temporary.path());
    let core = Core::open(temporary.path()).unwrap();
    assert_eq!(
        core.call("status", json!({})).unwrap()["schemaVersion"],
        SCHEMA_VERSION
    );
    assert_eq!(
        core.call("notes.list", json!({})).unwrap()["items"][0]["content"],
        "Human content"
    );
    assert_eq!(
        core.call("workspace.get", json!({})).unwrap()["prompt"],
        "Unsent draft"
    );
    assert_eq!(
        fs::read_to_string(core.paths.notes().join("note-old.md")).unwrap(),
        "Human content"
    );
    let backups = core.call("backup.list", json!({})).unwrap();
    let backup_path = std::path::PathBuf::from(backups["items"][0]["path"].as_str().unwrap());
    let backup = Connection::open(backup_path.join("workbench.sqlite")).unwrap();
    assert_eq!(
        backup
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert_eq!(
        backup
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        backup
            .query_row("SELECT content FROM notes WHERE id='note-old'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        "Human content"
    );
    drop(core);
    let reopened = Core::open(temporary.path()).unwrap();
    assert_eq!(
        reopened.call("backup.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        reopened
            .call("notes.projection.status", json!({"id":"note-old"}))
            .unwrap()["items"][0]["status"],
        "saved"
    );
}

#[test]
fn markdown_failure_does_not_lose_the_committed_note_and_reopening_repairs_it() {
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    let blocked = core.paths.notes().join("note-blocked.md");
    fs::create_dir(&blocked).unwrap();
    let saved = core
        .call(
            "notes.save",
            json!({"id":"note-blocked","title":"Important draft","content":"Committed text"}),
        )
        .unwrap();
    assert_eq!(saved["localSaved"], true);
    assert_eq!(saved["projection"]["status"], "failed");
    assert_eq!(
        core.call("notes.list", json!({})).unwrap()["items"][0]["content"],
        "Committed text"
    );
    fs::remove_dir(blocked).unwrap();
    drop(core);
    let reopened = Core::open(temporary.path()).unwrap();
    assert_eq!(
        fs::read_to_string(reopened.paths.notes().join("note-blocked.md")).unwrap(),
        "Committed text"
    );
}

#[test]
fn external_markdown_edits_are_kept_with_a_database_conflict_copy() {
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    core.call(
        "notes.save",
        json!({"id":"note-human","content":"Baseline"}),
    )
    .unwrap();
    let file = core.paths.notes().join("note-human.md");
    fs::write(&file, "Independent human edit").unwrap();
    let saved = core
        .call(
            "notes.save",
            json!({"id":"note-human","content":"New database content"}),
        )
        .unwrap();
    assert_eq!(saved["projection"]["status"], "conflict");
    assert_eq!(fs::read_to_string(file).unwrap(), "Independent human edit");
    assert_eq!(
        core.call("notes.projection.status", json!({"id":"note-human"}))
            .unwrap()["items"][0]["detail"]["fileContent"],
        "Independent human edit"
    );
}

#[test]
fn interrupted_projection_after_database_commit_is_rebuildable() {
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    core.call(
        "notes.save",
        json!({"id":"note-interrupted","content":"Old"}),
    )
    .unwrap();
    let db = core.db.lock().unwrap();
    db.execute(
        "UPDATE notes SET content='New after commit' WHERE id='note-interrupted'",
        [],
    )
    .unwrap();
    db.execute("UPDATE note_projections SET state='pending',target_hash=?1 WHERE note_id='note-interrupted'", params![hash(b"New after commit")]).unwrap();
    drop(db);
    drop(core);
    let reopened = Core::open(temporary.path()).unwrap();
    assert_eq!(
        fs::read_to_string(reopened.paths.notes().join("note-interrupted.md")).unwrap(),
        "New after commit"
    );
}

fn projection_conflict(core: &Core, note_id: &str) -> std::path::PathBuf {
    core.call("notes.save",json!({"id":note_id,"paperId":"fixture-paper","title":"Fixture note","content":"Original database baseline"})).unwrap();
    let file = core.paths.notes().join(format!("{note_id}.md"));
    fs::write(
        &file,
        b"\xef\xbb\xbf# Independent file\r\nHuman additions.\r\n",
    )
    .unwrap();
    let saved = core.call("notes.save",json!({"id":note_id,"paperId":"fixture-paper","title":"Fixture note","content":"New database Markdown"})).unwrap();
    assert_eq!(saved["projection"]["status"], "conflict");
    file
}

fn projection_request(
    core: &Core,
    note_id: &str,
    choice: &str,
    operation_id: &str,
    content: Option<&str>,
) -> Value {
    let status = core
        .call("notes.projection.status", json!({"id":note_id}))
        .unwrap()["items"][0]
        .clone();
    let mut args = json!({"id":note_id,"resolution":choice,"confirmed":true,"operationId":operation_id,"expectedDatabaseHash":status["current"]["databaseHash"],"expectedFileHash":status["current"]["fileHash"]});
    if let Some(content) = content {
        args["content"] = json!(content);
    }
    args
}

fn saved_note(core: &Core, note_id: &str) -> Value {
    core.call("notes.list", json!({})).unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|note| text(note, "id") == note_id)
        .unwrap()
        .clone()
}

#[test]
fn projection_file_database_and_merge_choices_keep_both_original_versions() {
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    for choice in ["file", "database", "merge"] {
        let note_id = format!("note-choice-{choice}");
        let file = projection_conflict(&core, &note_id);
        let original_file = fs::read(&file).unwrap();
        let original_database = saved_note(&core, &note_id)["content"]
            .as_str()
            .unwrap()
            .to_string();
        let args = projection_request(
            &core,
            &note_id,
            choice,
            &format!("operation-{choice}"),
            if choice == "merge" {
                Some("Merged database and file content.\n")
            } else {
                None
            },
        );
        let result = core.call("notes.projection.repair", args).unwrap();
        assert_eq!(result["localSaved"], true);
        assert_eq!(result["resolved"], true);
        assert_eq!(result["reused"], false);
        assert_eq!(result["invalidated"], false);
        let chosen = match choice {
            "file" => String::from_utf8(original_file.clone()).unwrap(),
            "database" => original_database.clone(),
            _ => "Merged database and file content.\n".to_string(),
        };
        assert_eq!(saved_note(&core, &note_id)["content"], chosen);
        assert_eq!(fs::read(&file).unwrap(), chosen.as_bytes());
        let backup = &result["backup"];
        assert_eq!(
            fs::read(backup["filePath"].as_str().unwrap()).unwrap(),
            original_file
        );
        assert_eq!(
            fs::read(backup["databasePath"].as_str().unwrap()).unwrap(),
            original_database.as_bytes()
        );
        let manifest: Value =
            serde_json::from_slice(&fs::read(backup["manifestPath"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(manifest["databaseHash"], hash(original_database.as_bytes()));
        assert_eq!(manifest["fileHash"], hash(&original_file));
        assert_eq!(manifest["payloadHash"], result["operation"]["payloadHash"]);
        assert_eq!(manifest["choice"], choice);
        assert_eq!(
            result["projection"]["detail"]["resolutionHistory"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(result["operation"]["status"], "completed");
        assert_eq!(result["current"]["databaseContent"], chosen);
    }
}

#[test]
fn projection_completed_operation_is_readback_after_newer_notes_and_restart() {
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    let file = projection_conflict(&core, "note-replay");
    let args = projection_request(
        &core,
        "note-replay",
        "merge",
        "stable-projection",
        Some("Chosen merge"),
    );
    let first = core.call("notes.projection.repair", args.clone()).unwrap();
    let updated = saved_note(&core, "note-replay")["updatedAt"].clone();
    let replay = core.call("notes.projection.repair", args.clone()).unwrap();
    assert_eq!(replay["reused"], true);
    assert_eq!(replay["operation"], first["operation"]);
    assert_eq!(saved_note(&core, "note-replay")["updatedAt"], updated);
    core.call(
        "notes.save",
        json!({"id":"note-replay","content":"A later independently saved database version"}),
    )
    .unwrap();
    let latest = fs::read(&file).unwrap();
    let late = core.call("notes.projection.repair", args.clone()).unwrap();
    assert_eq!(late["operation"], first["operation"]);
    assert_eq!(late["reused"], true);
    assert_eq!(late["invalidated"], true);
    assert_eq!(late["resolved"], false);
    assert_eq!(fs::read(&file).unwrap(), latest);
    assert_eq!(
        saved_note(&core, "note-replay")["content"],
        "A later independently saved database version"
    );
    let mut contradictory = args.clone();
    contradictory["content"] = json!("A different merge using the old operation id");
    assert!(core
        .call("notes.projection.repair", contradictory)
        .unwrap_err()
        .contains("不同处理"));
    core.call("notes.projection.repair", json!({"id":"note-replay"}))
        .unwrap();
    drop(core);
    let reopened = Core::open(temporary.path()).unwrap();
    let restored = reopened.call("notes.projection.repair", args).unwrap();
    assert_eq!(restored["operation"], first["operation"]);
    assert_eq!(restored["invalidated"], true);
    assert_eq!(fs::read(file).unwrap(), latest);
}

#[test]
fn projection_resolution_rejects_stale_hashes_and_invalid_confirmation_without_changes() {
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    let file = projection_conflict(&core, "note-stale");
    let args = projection_request(
        &core,
        "note-stale",
        "merge",
        "stale-operation",
        Some("Merged choice"),
    );
    let before = saved_note(&core, "note-stale");
    let original_file = fs::read(&file).unwrap();
    let mut cases = Vec::new();
    for key in ["expectedDatabaseHash", "expectedFileHash"] {
        let mut stale = args.clone();
        stale[key] = json!(hash(b"A different version"));
        cases.push(stale);
        let mut invalid = args.clone();
        invalid[key] = json!("short hash");
        cases.push(invalid);
    }
    let mut unconfirmed = args.clone();
    unconfirmed["confirmed"] = json!(false);
    cases.push(unconfirmed);
    let mut wrong_id = args.clone();
    wrong_id["id"] = json!("../outside");
    cases.push(wrong_id);
    let mut wrong_operation = args.clone();
    wrong_operation["operationId"] = json!("invalid/operation");
    cases.push(wrong_operation);
    let mut missing_content = args.clone();
    missing_content.as_object_mut().unwrap().remove("content");
    cases.push(missing_content);
    let mut unknown = args;
    unknown["resolution"] = json!("automatic");
    cases.push(unknown);
    for invalid in cases {
        assert!(core.call("notes.projection.repair", invalid).is_err());
        assert_eq!(saved_note(&core, "note-stale"), before);
        assert_eq!(fs::read(&file).unwrap(), original_file);
    }
    assert_eq!(fs::read_dir(&core.paths.backups_dir).unwrap().count(), 0);
}

#[test]
fn projection_backup_failure_and_database_rollback_keep_original_content_retryable() {
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    let file = projection_conflict(&core, "note-backup-failure");
    let args = projection_request(
        &core,
        "note-backup-failure",
        "merge",
        "retry-after-backup",
        Some("Merged after repair"),
    );
    let before = saved_note(&core, "note-backup-failure");
    let original_file = fs::read(&file).unwrap();
    fs::remove_dir(&core.paths.backups_dir).unwrap();
    fs::write(&core.paths.backups_dir, b"Blocked backup directory").unwrap();
    assert!(core.call("notes.projection.repair", args.clone()).is_err());
    assert_eq!(saved_note(&core, "note-backup-failure"), before);
    assert_eq!(fs::read(&file).unwrap(), original_file);
    fs::remove_file(&core.paths.backups_dir).unwrap();
    fs::create_dir(&core.paths.backups_dir).unwrap();
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fixture_projection_failure BEFORE UPDATE ON notes BEGIN SELECT RAISE(ABORT,'fixture projection failure'); END;").unwrap();
    assert!(core.call("notes.projection.repair", args.clone()).is_err());
    assert_eq!(saved_note(&core, "note-backup-failure"), before);
    assert_eq!(fs::read(&file).unwrap(), original_file);
    assert_eq!(fs::read_dir(&core.paths.backups_dir).unwrap().count(), 1);
    let mut contradictory = args.clone();
    contradictory["content"] = json!("A different result under the backed-up operation id");
    assert!(core
        .call("notes.projection.repair", contradictory)
        .unwrap_err()
        .contains("不同备份"));
    core.db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fixture_projection_failure;")
        .unwrap();
    let retried = core.call("notes.projection.repair", args).unwrap();
    assert_eq!(retried["resolved"], true);
    assert_eq!(
        fs::read(retried["backup"]["filePath"].as_str().unwrap()).unwrap(),
        original_file
    );
    assert_eq!(
        fs::read(retried["backup"]["databasePath"].as_str().unwrap()).unwrap(),
        before["content"].as_str().unwrap().as_bytes()
    );
}

#[test]
fn projection_file_or_merge_keeps_managed_document_conflict_immediately_and_after_generation() {
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    for choice in ["file", "merge"] {
        let session_id = format!("projection-session-{choice}");
        let created = core
            .call(
                "reading.create",
                json!({"id":session_id,"paperId":"fixture-paper","title":"Managed fixture"}),
            )
            .unwrap();
        let note_id = text(&created["session"], "noteId").to_string();
        let generated = core
            .call("reading.get", json!({"sessionId":session_id}))
            .unwrap()["note"]["content"]
            .clone();
        let file = core.paths.notes().join(format!("{note_id}.md"));
        fs::write(
            &file,
            "Entire document edited in a separate Markdown editor.",
        )
        .unwrap();
        core.call("notes.projection.repair", json!({"id":note_id}))
            .unwrap();
        let selected = if choice == "file" {
            "Entire document edited in a separate Markdown editor."
        } else {
            "Human merged whole document."
        };
        let args = projection_request(
            &core,
            &note_id,
            choice,
            &format!("managed-{choice}"),
            if choice == "merge" {
                Some(selected)
            } else {
                None
            },
        );
        let result = core.call("notes.projection.repair", args).unwrap();
        assert_eq!(result["note"]["status"], "conflict");
        assert_eq!(result["note"]["manualDocument"], true);
        assert_eq!(result["note"]["contentConflict"]["local"], selected);
        assert_eq!(result["note"]["contentConflict"]["incoming"], generated);
        assert!(
            result["session"]["revision"].as_u64().unwrap()
                > created["session"]["revision"].as_u64().unwrap()
        );
        let attempt_id = format!("projection-attempt-{choice}");
        core.call("reading.begin",json!({"sessionId":session_id,"attemptId":attempt_id,"question":"Synthetic question","context":{},"sources":[]})).unwrap();
        core.call("reading.event",json!({"sessionId":session_id,"attemptId":attempt_id,"sequence":1,"status":"completed","text":"A new synthetic generated answer."})).unwrap();
        let latest = core
            .call("reading.get", json!({"sessionId":session_id}))
            .unwrap();
        assert_eq!(latest["note"]["content"], selected);
        assert!(latest["note"]["contentConflict"]["incoming"]
            .as_str()
            .unwrap()
            .contains("A new synthetic generated answer."));
        if choice == "file" {
            core.call("reading.note.update",json!({"sessionId":session_id,"expectedRevision":latest["note"]["revision"],"resolution":"local"})).unwrap();
            fs::write(
                &file,
                "A later whole-document edit after an accepted manual version.",
            )
            .unwrap();
            let args = projection_request(&core, &note_id, "file", "manual-edit-again", None);
            let result = core.call("notes.projection.repair", args).unwrap();
            assert_eq!(result["note"]["status"], "conflict");
            assert_eq!(
                result["note"]["contentConflict"]["local"],
                "A later whole-document edit after an accepted manual version."
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn failed_projection_after_database_commit_recovers_without_reapplying_the_operation() {
    use std::os::windows::fs::OpenOptionsExt;
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    let file = projection_conflict(&core, "note-write-failure");
    let original_file = fs::read(&file).unwrap();
    let args = projection_request(
        &core,
        "note-write-failure",
        "merge",
        "blocked-projection",
        Some("Committed merge while the file was locked"),
    );
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&file)
        .unwrap();
    let failed = core.call("notes.projection.repair", args.clone()).unwrap();
    assert_eq!(failed["localSaved"], true);
    assert_eq!(failed["resolved"], false);
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["operation"]["status"], "projection-failed");
    assert_eq!(
        saved_note(&core, "note-write-failure")["content"],
        "Committed merge while the file was locked"
    );
    assert_eq!(fs::read(&file).unwrap(), original_file);
    let updated = saved_note(&core, "note-write-failure")["updatedAt"].clone();
    let original_retry = core
        .call(
            "notes.projection.repair",
            json!({"id":"note-write-failure"}),
        )
        .unwrap();
    assert_eq!(original_retry["status"], "failed");
    assert_eq!(
        core.call(
            "notes.projection.status",
            json!({"id":"note-write-failure"})
        )
        .unwrap()["items"][0]["detail"]["resolutionHistory"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    drop(lock);
    drop(core);
    let reopened = Core::open(temporary.path()).unwrap();
    let resumed = reopened.call("notes.projection.repair", args).unwrap();
    assert_eq!(resumed["reused"], true);
    assert_eq!(resumed["resolved"], true);
    assert_eq!(
        saved_note(&reopened, "note-write-failure")["updatedAt"],
        updated
    );
    assert_eq!(
        fs::read(&file).unwrap(),
        b"Committed merge while the file was locked"
    );
    assert_eq!(
        resumed["operation"]["projectionAttempts"][0]["status"],
        "projection-failed"
    );
    assert_eq!(
        resumed["operation"]["projectionAttempts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[cfg(windows)]
#[test]
fn pending_projection_retry_keeps_new_file_and_database_versions() {
    use std::os::windows::fs::OpenOptionsExt;
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    let file = projection_conflict(&core, "note-pending-newer");
    let args = projection_request(
        &core,
        "note-pending-newer",
        "merge",
        "pending-old-operation",
        Some("First committed merge"),
    );
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&file)
        .unwrap();
    assert_eq!(
        core.call("notes.projection.repair", args.clone()).unwrap()["resolved"],
        false
    );
    drop(lock);
    fs::write(
        &file,
        "A new independent file edit after the failed projection.",
    )
    .unwrap();
    let stale = core.call("notes.projection.repair", args.clone()).unwrap();
    assert_eq!(stale["resolved"], false);
    assert_eq!(stale["status"], "conflict");
    assert_eq!(stale["invalidated"], true);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "A new independent file edit after the failed projection."
    );
    core.call(
        "notes.save",
        json!({"id":"note-pending-newer","content":"A newer database edit"}),
    )
    .unwrap();
    let superseded = core.call("notes.projection.repair", args).unwrap();
    assert_eq!(superseded["resolved"], false);
    assert_eq!(superseded["operation"]["status"], "superseded");
    assert_eq!(
        saved_note(&core, "note-pending-newer")["content"],
        "A newer database edit"
    );
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        "A new independent file edit after the failed projection."
    );
}

#[test]
fn interrupted_owned_file_bytes_are_repaired_only_if_the_recorded_partial_hash_still_matches() {
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    for changed_after_interrupt in [false, true] {
        let note_id = if changed_after_interrupt {
            "note-partial-changed"
        } else {
            "note-partial-matching"
        };
        let file = projection_conflict(&core, note_id);
        let args = projection_request(
            &core,
            note_id,
            "merge",
            "partial-operation",
            Some("The complete committed target"),
        );
        let completed = core.call("notes.projection.repair", args.clone()).unwrap();
        let updated = saved_note(&core, note_id)["updatedAt"].clone();
        // Recreate a crash after an owned partial write and before its completion receipt.
        fs::write(&file, b"The incomplete target").unwrap();
        let mut data = completed["projection"]["detail"].clone();
        data["ownedFailedWrite"] = json!({"originalHash":args["expectedFileHash"],"targetHash":hash(b"The complete committed target"),"currentHash":hash(b"The incomplete target")});
        data["resolutionHistory"][0]["status"] = json!("projection-failed");
        data["resolutionHistory"][0]
            .as_object_mut()
            .unwrap()
            .remove("completedAt");
        core.db.lock().unwrap().execute("UPDATE note_projections SET state='failed',projected_hash=?1,data=?2 WHERE note_id=?3",params![args["expectedFileHash"].as_str().unwrap(),data.to_string(),note_id]).unwrap();
        if changed_after_interrupt {
            fs::write(&file, b"A later independent editor version").unwrap();
        }
        let result = core.call("notes.projection.repair", args).unwrap();
        assert_eq!(saved_note(&core, note_id)["updatedAt"], updated);
        assert_eq!(
            saved_note(&core, note_id)["content"],
            "The complete committed target"
        );
        if changed_after_interrupt {
            assert_eq!(result["resolved"], false);
            assert_eq!(result["status"], "conflict");
            assert_eq!(
                fs::read(&file).unwrap(),
                b"A later independent editor version"
            );
        } else {
            assert_eq!(result["resolved"], true);
            assert_eq!(fs::read(&file).unwrap(), b"The complete committed target");
        }
    }
}

#[test]
fn existing_long_note_ids_keep_default_retry_and_explicit_resolution_compatible() {
    let temporary = tempfile::tempdir().unwrap();
    let core = Core::open(temporary.path()).unwrap();
    let note_id = format!("note-{}", "x".repeat(130));
    let file = projection_conflict(&core, &note_id);
    assert_eq!(
        core.call("notes.projection.repair", json!({"id":note_id}))
            .unwrap()["status"],
        "conflict"
    );
    let args = projection_request(&core, &note_id, "database", "long-note-compatible", None);
    let result = core.call("notes.projection.repair", args).unwrap();
    assert_eq!(result["resolved"], true);
    assert_eq!(fs::read_to_string(file).unwrap(), "New database Markdown");
}
