use super::*;

#[test]
fn task_completion_respects_pause_and_cancel() {
    let (_temp, core) = setup();
    for requested in ["paused", "cancelled"] {
        let task = core
            .call(
                "tasks.create",
                json!({"name":requested,"query":"composite"}),
            )
            .unwrap();
        let task_id = text(&task, "id");
        let run_id = id("fixture-run");
        {
            let db = core.db.lock().unwrap();
            db.execute(
                "UPDATE tasks SET status=?1 WHERE id=?2",
                params![requested, task_id],
            )
            .unwrap();
            db.execute("INSERT INTO task_runs(id,task_id,state,data,started_at) VALUES(?1,?2,'running',?3,?4)",params![run_id,task_id,json!({"ownerPid":std::process::id()}).to_string(),now()]).unwrap();
        }
        let finished = core
            .finish_task_run(
                task_id,
                &run_id,
                json!({"items":[],"partialCoverage":false}),
            )
            .unwrap();
        assert_eq!(finished["state"], requested);
        let tasks = core.call("tasks.list", json!({})).unwrap();
        assert_eq!(
            tasks["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| text(t, "id") == task_id)
                .unwrap()["status"],
            requested
        );
    }
}

#[test]
fn empty_index_does_not_claim_author_did_not_report() {
    let (_temp, core) = setup();
    let paper = core
        .save_paper(json!({"title":"Local evidence fixture","doi":"","key":"","source":"fixture"}))
        .unwrap();
    let result = core
        .call(
            "evidence.extract",
            json!({"paperIds":[paper["id"]],"fields":["先验分布"]}),
        )
        .unwrap();
    assert_eq!(result["items"][0]["verification"], "not-found-in-index");
    assert!(!result["items"][0]["value"]
        .as_str()
        .unwrap()
        .contains("Not Reported"));
    assert_eq!(result["items"][0]["quote"], "");
}

fn setup() -> (tempfile::TempDir, Core) {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1"))
        .unwrap();
    // Tests never read the developer's real Zotero profile or cache directories.
    core.put_setting("zoteroProfileDiscovery", &json!(false)).unwrap();
    (temp, core)
}
fn sample(core: &Core) -> Value {
    core.save_paper(json!({"key":"TEST1234","title":"Bayesian composite calibration","doi":"10.1234/example","collections":["COLL1234"],"abstract":"prior and likelihood","source":"fixture"})).unwrap()
}

#[test]
fn duplicate_identity_preserves_zotero_mapping_and_triage() {
    let (_temp, core) = setup();
    let p = sample(&core);
    core.call("triage.set", json!({"paperId":p["id"],"status":"Rubbish"}))
        .unwrap();
    let merged=core.save_paper(json!({"title":"Bayesian composite calibration","doi":"https://doi.org/10.1234/EXAMPLE","key":"","collections":[],"source":"Crossref"})).unwrap();
    assert_eq!(p["id"], merged["id"]);
    assert_eq!(merged["key"], "TEST1234");
    assert_eq!(merged["status"], "Rubbish");
    assert_eq!(merged["collections"], json!(["COLL1234"]));
    assert_eq!(core.status().unwrap()["counts"]["papers"], 1);
}
#[test]
fn conflicting_doi_does_not_merge_by_title() {
    let (_temp, core) = setup();
    let p = sample(&core);
    let other=core.save_paper(json!({"title":"Bayesian composite calibration","doi":"10.1234/different","source":"Crossref"})).unwrap();
    assert_ne!(p["id"], other["id"]);
}
#[test]
fn note_restart_and_optimistic_conflict() {
    let (temp, core) = setup();
    let saved = core
        .call(
            "notes.save",
            json!({"title":"研究问题","content":"# 问题\n\n$P(\\theta)$","paperId":"p1"}),
        )
        .unwrap();
    let note = &saved["note"];
    assert!(PathBuf::from(text(note, "path")).is_file());
    assert!(core
        .call(
            "notes.save",
            json!({"id":note["id"],"title":"冲突","content":"x","expectedUpdatedAt":"stale"})
        )
        .is_err());
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(
        reopened
            .call("notes.list", json!({"paperId":"p1"}))
            .unwrap()["items"][0]["content"],
        "# 问题\n\n$P(\\theta)$"
    );
}
#[test]
fn pdf_validation_and_no_implicit_copy() {
    let (temp, core) = setup();
    let file = temp.path().join("sample.pdf");
    fs::write(&file, b"%PDF-1.7\nfixture").unwrap();
    let loaded = core.call("reader.load", json!({"path":file})).unwrap();
    assert_eq!(loaded["bytes"], 16);
    assert!(loaded["base64"].is_string());
    assert_eq!(loaded["sha256"].as_str().unwrap().len(), 64);
    let invalid = temp.path().join("invalid.pdf");
    fs::write(&invalid, b"not pdf").unwrap();
    assert!(core.call("reader.load", json!({"path":invalid})).is_err());
    assert!(!temp.path().join("vault/sample.pdf").exists());
}
#[test]
fn mineru_mapping_page_fts_and_incremental_index() {
    let (temp, core) = setup();
    let p = sample(&core);
    let cache = temp.path().join("cache/6394");
    fs::create_dir_all(&cache).unwrap();
    core.put_setting("mineruRoot", &json!(temp.path().join("cache")))
        .unwrap();
    fs::write(cache.join("_llm_source.json"),json!({"version":2,"parentItemKey":"TEST1234","attachmentKey":"ATTA1234","attachmentId":6394}).to_string()).unwrap();
    // The cache is attributed through the attachment it names, so that attachment must be known.
    let pdf = temp.path().join("paper.pdf");
    fs::write(&pdf, b"%PDF-1.7
fixture").unwrap();
    let library = core.source_library(&p).unwrap();
    core.db.lock().unwrap().execute("INSERT INTO attachments(key,paper_id,data,cached_at) VALUES('ATTA1234',?1,?2,?3)",params![text(&p,"id"),json!({"key":"ATTA1234","parentKey":p["key"],"libraryIdentity":library,"itemType":"attachment","contentType":"application/pdf","filename":"paper.pdf","path":pdf}).to_string(),now()]).unwrap();
    fs::write(
        cache.join("full.md"),
        "# Methods\n\nThe likelihood uses Gaussian measurement errors.",
    )
    .unwrap();
    fs::write(cache.join("content_list.json"),json!([{"type":"text","text":"The likelihood uses Gaussian measurement errors.","page_idx":2}]).to_string()).unwrap();
    let indexed = core
        .call("mineru.index", json!({"paperId":p["id"]}))
        .unwrap();
    assert_eq!(indexed["status"], "indexed");
    let search = core
        .call("search", json!({"query":"likelihood","paperIds":[p["id"]]}))
        .unwrap();
    assert_eq!(search["items"][0]["page"], 3);
    assert_eq!(
        search["items"][0]["verification"],
        "parser-output-unverified"
    );
    let unchanged = core
        .call("mineru.index", json!({"paperId":p["id"]}))
        .unwrap();
    assert_eq!(unchanged["status"], "unchanged");
}
#[test]
fn sqlite_backup_integrity_and_notes() {
    let (_temp, core) = setup();
    sample(&core);
    core.call("notes.save", json!({"title":"备份","content":"内容"}))
        .unwrap();
    let backup = core.call("backup", json!({})).unwrap();
    assert_eq!(backup["integrity"], "ok");
    let directory = PathBuf::from(text(&backup, "path"));
    let connection = Connection::open(directory.join("workbench.sqlite")).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT COUNT(*) FROM papers", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(fs::read_dir(directory.join("notes")).unwrap().count(), 1);
}
#[test]
fn agent_artifact_evidence_keeps_source_reason_and_blocks_machine_overwrite() {
    let (_temp, core) = setup();
    let candidate = core.call("evidence.save", json!({"id":"agent-candidate","paperId":"p1","field":"candidate","method":"agent-artifact","source":"Agent 成果候选","verification":"pending","value":"Synthetic source only","quote":"Synthetic source only."})).unwrap();
    let manual = core.call("evidence.save", json!({"id":"manual-cell","paperId":"p1","field":"manual","method":"manual","verification":"pending","value":"User value"})).unwrap();
    let before = core.evidence_cells("p1").unwrap();
    let listed = core.call("evidence.list", json!({"paperId":"p1"})).unwrap();
    let cells = listed["items"].as_array().unwrap();
    let projected = cells.iter().find(|cell| cell["id"] == candidate["id"]).unwrap();
    assert_eq!(projected["protected"], "Agent 成果候选");
    assert_eq!(projected["verification"], "pending");
    assert_eq!(projected["status"], "extracted");
    assert_eq!(cells.iter().find(|cell| cell["id"] == manual["id"]).unwrap()["protected"], "人工录入");
    for kept in [&candidate, &manual] {
        let (actual, outcome) = core.machine_cell_save(json!({"paperId":"p1","field":kept["field"],"method":"ai-extraction","value":"Replacement attempt","verification":"pending"})).unwrap();
        assert_eq!(outcome, "skipped");
        assert_eq!(&actual, kept);
    }
    assert_eq!(core.evidence_cells("p1").unwrap(), before);
    assert_eq!(crate::evidence::protection(&json!({"method":"agent-artifact","verification":"verified"})), Some("已人工核验"));
    assert_eq!(crate::evidence::protection(&json!({"method":"agent-artifact","edited":true})), Some("已人工修改"));
    assert_eq!(crate::evidence::protection(&json!({"value":"Legacy user value"})), Some("人工录入"));
}

#[test]
fn evidence_preserves_source_and_csv_formula_guard() {
    let (temp, core) = setup();
    let output = temp.path().join("custom-evidence-exports");
    fs::create_dir(&output).unwrap();
    core.call("directories.outputs.set", json!({"kind":"general","path":output})).unwrap();
    core.call("evidence.save",json!({"paperId":"p1","field":"parameter","value":"=HYPERLINK(\"x\")","quote":"Original quote","page":4,"source":"full.md","verification":"pending","region":[1,2,3,4]})).unwrap();
    let record = core.call("evidence.list", json!({})).unwrap();
    assert_eq!(record["items"][0]["region"], json!([1, 2, 3, 4]));
    let export = core
        .call("evidence.export", json!({"format":"csv"}))
        .unwrap();
    let csv = fs::read_to_string(text(&export, "path")).unwrap();
    assert_eq!(std::path::Path::new(text(&export, "path")).parent().unwrap(), output);
    assert!(csv.contains("'=HYPERLINK"));
}
#[test]
fn loopback_settings_and_task_state() {
    let (_temp, core) = setup();
    assert!(core
        .call(
            "settings.set",
            json!({"key":"apiToken","value":"not-a-real-secret"})
        )
        .is_err());
    let task = core
        .call(
            "tasks.create",
            json!({"name":"每周阅读","query":"composite Bayesian","frequency":"weekly"}),
        )
        .unwrap();
    assert_eq!(task["systemScheduleRegistered"], false);
    core.call("tasks.pause", json!({"id":task["id"]})).unwrap();
    assert!(core.call("tasks.run", json!({"id":task["id"]})).is_err());
    core.call("tasks.resume", json!({"id":task["id"]})).unwrap();
    assert_eq!(
        core.call("tasks.list", json!({})).unwrap()["items"][0]["status"],
        "ready"
    );
}
#[test]
fn restore_requires_confirmation_and_keeps_recovery_snapshot() {
    let (_temp, core) = setup();
    core.call("notes.save", json!({"title":"原始","content":"原始内容"}))
        .unwrap();
    let backup = core.call("backup", json!({})).unwrap();
    core.call("notes.save", json!({"title":"备份后","content":"后续内容"}))
        .unwrap();
    assert!(core
        .call("backup.restore", json!({"path":backup["path"]}))
        .is_err());
    let restored = core
        .call(
            "backup.restore",
            json!({"path":backup["path"],"confirmed":true}),
        )
        .unwrap();
    assert_eq!(restored["status"], "restored");
    assert_eq!(
        core.call("notes.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(PathBuf::from(text(&restored, "beforeRestoreBackup"))
        .join("workbench.sqlite")
        .is_file());
}
#[test]
fn module_schemas_are_additive_and_do_not_collide() {
    let mut tables = std::collections::HashSet::new();
    for table in super::schema_tables() {
        assert!(tables.insert(table.clone()), "table {table} is declared twice");
    }
    for name in ["papers", "notes", "chunks", "summaries", "summary_templates", "translations"] {
        assert!(tables.contains(name), "{name} is missing from the combined schema");
    }
    let allowed = ["CREATE TABLE IF NOT EXISTS ", "CREATE VIRTUAL TABLE IF NOT EXISTS ", "CREATE INDEX IF NOT EXISTS ", "CREATE UNIQUE INDEX IF NOT EXISTS ", "CREATE TRIGGER IF NOT EXISTS "];
    for schema in super::MODULE_SCHEMAS {
        for statement in schema.lines().map(str::trim).filter(|line| !line.is_empty()) {
            assert!(allowed.iter().any(|prefix| statement.starts_with(prefix)) && statement.ends_with(';'), "module schemas hold one additive statement per line: {statement}");
        }
    }
    // A workspace created before a module table existed gains it on the next open, after a
    // backup, without losing what it already holds.
    let temp = tempfile::tempdir().unwrap();
    {
        let core = Core::open(temp.path()).unwrap();
        core.call("notes.save", json!({"title":"kept","content":"body"})).unwrap();
        core.db.lock().unwrap().execute_batch("DROP TABLE translations; DROP TABLE summary_templates;").unwrap();
    }
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(reopened.call("translate.history", json!({})).unwrap()["total"], 0);
    assert_eq!(reopened.call("notes.list", json!({})).unwrap()["items"][0]["title"], "kept");
    let backups = reopened.call("backup.list", json!({})).unwrap().to_string();
    assert!(backups.contains("pre-migration"), "{backups}");
    // An operation nobody owns is still reported as such.
    assert!(reopened.call("no.such.operation", json!({})).unwrap_err().contains("未实现操作"));
}
#[test]
fn future_schema_is_not_downgraded() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("workbench.sqlite");
    let connection = Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", crate::SCHEMA_VERSION + 1).unwrap();
    drop(connection);
    assert!(Core::open(temp.path()).is_err());
    let c = Connection::open(path).unwrap();
    assert_eq!(
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        crate::SCHEMA_VERSION + 1
    );
}
#[test]
fn cancelled_task_needs_explicit_resume() {
    let (_temp, core) = setup();
    let task = core
        .call(
            "tasks.create",
            json!({"name":"cancel-test","query":"composite"}),
        )
        .unwrap();
    core.call("tasks.cancel", json!({"taskId":task["id"]}))
        .unwrap();
    assert!(core
        .call("tasks.run", json!({"taskId":task["id"]}))
        .unwrap_err()
        .contains("取消"));
    core.call("tasks.resume", json!({"taskId":task["id"]}))
        .unwrap();
    assert_eq!(
        core.call("tasks.list", json!({})).unwrap()["items"][0]["status"],
        "ready"
    );
}
#[test]
fn orphan_process_recovers_but_live_worker_is_preserved() {
    let (temp, core) = setup();
    let dead = core
        .call(
            "tasks.create",
            json!({"name":"dead-worker","query":"composite"}),
        )
        .unwrap();
    let active = core
        .call(
            "tasks.create",
            json!({"name":"active-worker","query":"composite"}),
        )
        .unwrap();
    {
        let db = core.db.lock().unwrap();
        for (task, pid, run) in [
            (&dead, u32::MAX, "dead-run"),
            (&active, std::process::id(), "active-run"),
        ] {
            db.execute(
                "UPDATE tasks SET status='running' WHERE id=?1",
                [text(task, "id")],
            )
            .unwrap();
            db.execute("INSERT INTO task_runs(id,task_id,state,data,started_at) VALUES(?1,?2,'running',?3,?4)",params![run,text(task,"id"),json!({"ownerPid":pid}).to_string(),now()]).unwrap();
        }
    }
    let reopened = Core::open(temp.path()).unwrap();
    let tasks = reopened.call("tasks.list", json!({})).unwrap();
    let list = tasks["items"].as_array().unwrap();
    assert_eq!(
        list.iter().find(|p| p["id"] == dead["id"]).unwrap()["status"],
        "ready"
    );
    assert_eq!(
        list.iter().find(|p| p["id"] == active["id"]).unwrap()["status"],
        "running"
    );
    assert_eq!(
        reopened
            .call("tasks.history", json!({"taskId":dead["id"]}))
            .unwrap()["items"][0]["state"],
        "interrupted"
    );
    reopened
        .call("tasks.pause", json!({"taskId":active["id"]}))
        .unwrap();
    assert!(reopened
        .call("tasks.resume", json!({"taskId":active["id"]}))
        .is_err());
    assert_eq!(
        reopened.call("tasks.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == active["id"])
            .unwrap()["status"],
        "paused"
    );
}

#[test]
fn late_cancel_marks_expire_without_dropping_the_mark_of_a_running_request() {
    let (_temp, core) = crate::test_support::core();
    core.call("request.cancel", json!({"requestId":"still-running"})).unwrap();
    // Cancels that arrive after their operation ended are never removed by it.
    for n in 0..1200 {
        core.call("request.cancel", json!({"requestId":format!("late-{n}")})).unwrap();
    }
    assert!(core.cancelled("still-running"), "a recent mark survives the clean-up of old ones");
    // Marks older than the lifetime are dropped the next time the set is cleaned.
    {
        let mut pending = core.cancellations.lock().unwrap();
        let Some(long_ago) = std::time::Instant::now().checked_sub(CANCEL_MARK_LIFETIME + std::time::Duration::from_secs(1)) else { return };
        for (token, at) in pending.iter_mut() {
            if token.starts_with("late-") {
                *at = long_ago;
            }
        }
    }
    core.call("request.cancel", json!({"requestId":"another"})).unwrap();
    assert!(!core.cancelled("late-0") && !core.cancelled("late-1199"));
    assert!(core.cancelled("still-running") && core.cancelled("another"));
    core.cancel_finish("still-running");
    assert!(!core.cancelled("still-running"));
    assert!(core.call("request.cancel", json!({})).unwrap_err().contains("缺少请求标识"));
}
