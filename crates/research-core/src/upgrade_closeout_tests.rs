use crate::{hash, text, workspaces::WorkspaceRegistry, workspace_descriptor, Core};
use rusqlite::{Connection, types::Value as SqlValue};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}};

const NOTE: &str = "Human content $x=5$ MPa\r\n";

fn schema_two(root: &Path) -> Connection {
    fs::create_dir_all(root.join("vault/notes")).unwrap();
    let db = Connection::open(root.join("workbench.sqlite")).unwrap();
    db.execute_batch(include_str!("../tests/fixtures/schema-0.1.4.sql")).unwrap();
    db.execute_batch(r#"
PRAGMA wal_autocheckpoint=0;
INSERT INTO settings VALUES('fixture-setting','{"draft":"Unsent","layout":"reading"}','legacy');
INSERT INTO papers VALUES('p-old','AOLD','10.1234/fixture','Original paper','originalpaper','{"id":"p-old","title":"Original paper"}','Inbox','legacy');
INSERT INTO identifiers VALUES('doi','10.1234/fixture','p-old');
INSERT INTO collections VALUES('COLD','{"key":"COLD","name":"Fixture"}','legacy');
INSERT INTO attachments VALUES('AOLD','p-old','{"key":"AOLD","itemType":"attachment","contentType":"application/pdf"}','legacy');
INSERT INTO annotations VALUES('annotation-old','p-old','{"quote":"Original equation"}');
INSERT INTO evidence VALUES('evidence-old','p-old','strength','{"value":5,"unit":"MPa"}');
INSERT INTO chunks VALUES('chunk-old','p-old','Original x=5 MPa',1,'fixture','Methods','fixture','sha-old','AOLD','text','section-old',1,'{"original":true}','pdf-text');
INSERT INTO index_state VALUES('p-old','sha-old','fixture/full.md','legacy');
INSERT INTO projects VALUES('project-old','{"id":"project-old","name":"Original project"}');
INSERT INTO tasks VALUES('task-old','{"id":"task-old","query":"Original query"}','paused');
INSERT INTO task_runs VALUES('run-old','task-old','completed','{"id":"run-old","original":true}','legacy','legacy');
INSERT INTO discovery_runs VALUES('discovery-old','completed','{"id":"discovery-old","original":true}','legacy','legacy');
INSERT INTO research_graphs VALUES('graph-old','Original graph','{"original":true}','legacy');
INSERT INTO source_attempts VALUES('source-old','discovery-old','fixture','Original query','ok',200,1,0,1,'legacy',NULL);
INSERT INTO citations VALUES('p-old','p-old','{"original":true}');
INSERT INTO citation_contexts VALUES('context-old','p-old','p-old','{"quote":"Original context"}');
INSERT INTO agent_sessions VALUES('session-old','{"id":"session-old","draft":"Original draft","providerThreadId":"synthetic-retained-thread"}','legacy');
INSERT INTO audit_log(module,message,created_at) VALUES('fixture','Original audit','legacy');
INSERT INTO attachment_state VALUES('p-old','AOLD','{"sha256":"sha-old"}','legacy');
INSERT INTO paper_state VALUES('p-old','{"original":true}','legacy');
INSERT INTO attachment_index VALUES('p-old','AOLD','fixture','sha-old','fixture/cache','{"original":true}','legacy');
INSERT INTO mineru_overrides VALUES('AOLD','p-old','fixture/cache','{"original":true}','legacy');
INSERT INTO research_works VALUES('p-old','WOLD','{"original":true}','legacy');
INSERT INTO research_extraction_runs VALUES('extract-old','{"original":true}','legacy','legacy');
INSERT INTO research_extraction_tasks VALUES('extract-old','p-old','completed','{"original":true}','legacy');
INSERT INTO summaries VALUES('summary-old','p-old','AOLD',1,'completed','{"original":true}','legacy','legacy');
INSERT INTO summary_templates VALUES('template-old','{"original":true}','legacy');
INSERT INTO summary_runs VALUES('summary-run-old','p-old','completed','{"original":true}','legacy','legacy');
INSERT INTO translations VALUES('translation-old','{"original":true}','legacy');
"#).unwrap();
    let pdf_path = root.join("uncreated-linked-original.pdf").to_string_lossy().to_string();
    let messages = json!([
        {"role":"user","text":"Original historical question: how is x defined?","uiOperationId":"legacy-round-1"},
        {"role":"assistant","text":"Original historical answer with $x=5$ MPa.","uiOperationId":"legacy-round-1"},
        {"role":"user","text":"Original failed follow-up","uiOperationId":"legacy-round-2"},
        {"role":"assistant","text":"Partial original answer","error":"Original failed attempt","uiOperationId":"legacy-round-2"}
    ]);
    let paper = json!({"id":"p-old","key":"AOLD","title":"Original paper"});
    let attachment = json!({"paperId":"p-old","attachmentKey":"AOLD","path":pdf_path,"filename":"uncreated-linked-original.pdf"});
    let context = json!({"paperId":"p-old","attachmentKey":"AOLD","page":7,"quote":"Original x=5 MPa"});
    // v0.1.4 App.tsx uses settings.workspace and settings.agentHistory, and WorkspaceTab
    // (shared/workspace.ts) records the PDF page and source, rather than readerState.
    let workspace = json!({"prompt":"Original unsent question","messages":messages,"context":context,"threadId":"synthetic-retained-thread","active":"pdf-p-old-AOLD","tabs":[{"id":"pdf-p-old-AOLD","kind":"pdf","title":"Original paper","paper":paper,"source":attachment,"page":7}],"draft":{"id":"note-old","paperId":"p-old","content":NOTE}});
    db.execute("INSERT INTO settings VALUES('workspace',?1,'legacy')",[workspace.to_string()]).unwrap();
    db.execute("INSERT INTO settings VALUES('agentHistory',?1,'legacy')",[json!([{"threadId":"synthetic-retained-thread","time":"legacy","messages":messages,"context":context}]).to_string()]).unwrap();
    db.execute("UPDATE attachments SET data=?1 WHERE key='AOLD'",[json!({"key":"AOLD","itemType":"attachment","parentItem":"AOLD","contentType":"application/pdf","filename":"uncreated-linked-original.pdf","path":pdf_path,"linkMode":"linked_file"}).to_string()]).unwrap();
    db.execute("INSERT INTO attachments VALUES('ZNOTEOLD','p-old',?1,'legacy')",[json!({"key":"ZNOTEOLD","itemType":"note","parentItem":"AOLD","note":"<p>Original Zotero-associated note</p>"}).to_string()]).unwrap();
    // Extended JSON is preserved byte-for-byte; readerState and attempt shape below are
    // explicit compatibility payloads, not claims of native 0.1.4 continuous-reading UI.
    db.execute("UPDATE agent_sessions SET data=?1 WHERE id='session-old'",[json!({"id":"session-old","draft":"Original draft","providerThreadId":"synthetic-retained-thread","messages":messages,"attempts":[{"id":"legacy-attempt","status":"failed","text":"Original partial text","error":"Original failure"}],"readerState":{"page":7,"scroll":0.4,"attachment":attachment},"noteId":"note-old","zotero":{"paperKey":"AOLD","noteKey":"ZNOTEOLD"}}).to_string()]).unwrap();
    db.execute("UPDATE summaries SET data=?1 WHERE id='summary-old'",[json!({"id":"summary-old","paperId":"p-old","attachmentKey":"AOLD","content":"Original AI summary with $x=5$ MPa.","generatedContent":"Original generated summary","noteId":"note-old","zotero":{"writes":[{"noteKey":"ZNOTEOLD","parentItem":"AOLD"}]}}).to_string()]).unwrap();
    assert!(!Path::new(&pdf_path).exists());
    db.execute("INSERT INTO notes VALUES('note-old','p-old','Original note',?1,'legacy')", [NOTE]).unwrap();
    fs::write(root.join("vault/notes/note-old.md"), NOTE).unwrap();
    db
}

fn tables(db: &Connection) -> Vec<String> {
    let mut statement = db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap();
    statement.query_map([], |row| row.get(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
}

fn rows(db: &Connection, names: &[String]) -> BTreeMap<String, Vec<String>> {
    names.iter().map(|name| {
        let mut statement = db.prepare(&format!("SELECT * FROM \"{}\"", name.replace('"', "\"\""))).unwrap();
        let count = statement.column_count();
        let mut values = statement.query_map([], |row| {
            let columns = (0..count).map(|index| row.get::<_, SqlValue>(index)).collect::<Result<Vec<_>, _>>()?;
            Ok(format!("{columns:?}"))
        }).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
        values.sort();
        (name.clone(), values)
    }).collect()
}

#[test]
fn tagged_schema_two_keeps_every_original_table_and_column_with_wal_and_reopens() {
    let temp = tempfile::tempdir().unwrap();
    let original = schema_two(temp.path());
    let names = tables(&original);
    let expected = rows(&original, &names);
    let markdown = fs::read(temp.path().join("vault/notes/note-old.md")).unwrap();
    assert!(fs::metadata(temp.path().join("workbench.sqlite-wal")).unwrap().len() > 0);
    let core = Core::open(temp.path()).unwrap();
    assert_eq!(rows(&core.db.lock().unwrap(), &names), expected);
    assert_eq!(fs::read(core.paths.notes().join("note-old.md")).unwrap(), markdown);
    let workspace = core.call("workspace.get",json!({})).unwrap();
    assert_eq!(workspace["messages"][1]["text"],"Original historical answer with $x=5$ MPa.");
    assert_eq!(workspace["messages"][3]["error"],"Original failed attempt");
    assert_eq!(workspace["tabs"][0]["page"],7);
    assert_eq!(workspace["tabs"][0]["source"]["path"],temp.path().join("uncreated-linked-original.pdf").to_string_lossy().as_ref());
    let history: String = core.db.lock().unwrap().query_row("SELECT value FROM settings WHERE key='agentHistory'",[],|row|row.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&history).unwrap()[0]["messages"][3]["text"],"Partial original answer");
    let attachment: String = core.db.lock().unwrap().query_row("SELECT data FROM attachments WHERE key='AOLD'",[],|row|row.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&attachment).unwrap()["linkMode"],"linked_file");
    let summary: String = core.db.lock().unwrap().query_row("SELECT data FROM summaries WHERE id='summary-old'",[],|row|row.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&summary).unwrap()["zotero"]["writes"][0]["noteKey"],"ZNOTEOLD");
    let backups = core.call("backup.list", json!({})).unwrap();
    assert_eq!(backups["items"].as_array().unwrap().len(), 1);
    let snapshot = Connection::open(PathBuf::from(text(&backups["items"][0], "path")).join("workbench.sqlite")).unwrap();
    assert_eq!(snapshot.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), 2);
    assert_eq!(rows(&snapshot, &names), expected);
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(rows(&reopened.db.lock().unwrap(), &names), expected);
    assert_eq!(reopened.call("backup.list", json!({})).unwrap()["items"].as_array().unwrap().len(), 1);
}

#[test]
fn historical_schema_three_adds_missing_local_trash_without_losing_notes() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("vault/notes")).unwrap();
    let db = Connection::open(temp.path().join("workbench.sqlite")).unwrap();
    db.execute_batch(include_str!("../tests/fixtures/schema-3-before-local-trash.sql")).unwrap();
    db.execute("INSERT INTO notes VALUES('note-old','','Original note',?1,'legacy')", [NOTE]).unwrap();
    fs::write(temp.path().join("vault/notes/note-old.md"), NOTE).unwrap();
    drop(db);
    let core = Core::open(temp.path()).unwrap();
    assert_eq!(core.call("notes.list", json!({})).unwrap()["items"][0]["content"], NOTE);
    assert!(core.call("local.trash.list", json!({})).unwrap()["items"].as_array().unwrap().is_empty());
    let current = core.call("notes.get",json!({"id":"note-old"})).unwrap();
    let deleted = core.call("notes.delete", json!({"id":"note-old","confirmed":true,"expectedUpdatedAt":current["note"]["updatedAt"]})).unwrap();
    let trash = core.call("local.trash.list", json!({})).unwrap();
    assert_eq!(trash["items"].as_array().unwrap().len(), 1, "{deleted}");
    core.call("local.trash.restore", json!({"trashId":trash["items"][0]["id"],"confirmed":true})).unwrap();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(reopened.call("notes.list", json!({})).unwrap()["items"][0]["content"], NOTE);
    assert_eq!(reopened.call("status", json!({})).unwrap()["schemaVersion"], crate::SCHEMA_VERSION);
}

#[test]
fn failed_schema_migration_rolls_back_all_new_tables_and_remains_retryable() {
    let temp = tempfile::tempdir().unwrap();
    let original = schema_two(temp.path());
    original.execute_batch("CREATE TABLE reading_attempts(id TEXT PRIMARY KEY);").unwrap();
    let names = tables(&original);
    let expected = rows(&original, &names);
    assert!(Core::open(temp.path()).is_err());
    assert_eq!(original.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), 2);
    assert_eq!(rows(&original, &names), expected);
    assert!(!tables(&original).iter().any(|name| name == "source_versions"));
    assert_eq!(fs::read_to_string(temp.path().join("vault/notes/note-old.md")).unwrap(), NOTE);
    original.execute_batch("DROP TABLE reading_attempts;").unwrap();
    let core = Core::open(temp.path()).unwrap();
    assert_eq!(core.call("status", json!({})).unwrap()["schemaVersion"], crate::SCHEMA_VERSION);
}

#[test]
fn restore_preflight_migration_fts_and_foreign_key_failures_keep_current_data() {
    for failure in ["migration", "fts", "foreign-key"] {
        let temp = tempfile::tempdir().unwrap();
        let core = Core::open(temp.path().join("current")).unwrap();
        core.call("notes.save", json!({"id":"note-current","content":"Current unique content"})).unwrap();
        let target = core.paths.backups_dir.join(format!("fixture-{failure}"));
        let old = schema_two(&target);
        match failure {
            "migration" => old.execute_batch("CREATE TABLE reading_attempts(id TEXT PRIMARY KEY);").unwrap(),
            "fts" => old.execute_batch("DROP TRIGGER notes_insert; DROP TRIGGER notes_delete; DROP TRIGGER notes_update; DROP TABLE notes_fts; CREATE TABLE notes_fts(title TEXT,content TEXT);").unwrap(),
            _ => old.execute_batch("PRAGMA foreign_keys=OFF; INSERT INTO identifiers VALUES('fixture','orphan','missing-paper'); PRAGMA foreign_keys=ON;").unwrap(),
        }
        let names = tables(&core.db.lock().unwrap());
        let expected = rows(&core.db.lock().unwrap(), &names);
        let original_names = tables(&old);
        let original_rows = rows(&old, &original_names);
        let markdown = fs::read(core.paths.notes().join("note-current.md")).unwrap();
        let error = core.call("backup.restore", json!({"path":target,"confirmed":true})).unwrap_err();
        let expected_context=match failure {"migration"=>"数据库迁移","fts"=>"笔记索引",_=>"外键"};
        assert!(error.contains(expected_context), "{failure}: {error}");
        assert_eq!(rows(&core.db.lock().unwrap(), &names), expected, "{failure}");
        assert_eq!(rows(&old, &original_names), original_rows, "{failure}");
        assert_eq!(fs::read(core.paths.notes().join("note-current.md")).unwrap(), markdown);
    }
}

#[test]
fn restore_file_failure_keeps_pending_projection_and_reopening_repairs_it() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path().join("current")).unwrap();
    let target = core.paths.backups_dir.join("fixture-source");
    let old = schema_two(&target);
    let blocked = core.paths.notes().join("note-old.md");
    fs::create_dir(&blocked).unwrap();
    let restored = core.call("backup.restore", json!({"path":target,"confirmed":true})).unwrap();
    assert_eq!(restored["status"], "restored");
    assert_eq!(restored["localSaved"], true);
    assert_eq!(restored["projection"]["status"], "pending");
    assert_eq!(core.call("notes.list", json!({})).unwrap()["items"][0]["content"], NOTE);
    assert!(PathBuf::from(text(&restored, "beforeRestoreBackup")).join("workbench.sqlite").is_file());
    fs::remove_dir(&blocked).unwrap();
    drop(core);
    let reopened = Core::open(temp.path().join("current")).unwrap();
    assert_eq!(fs::read_to_string(reopened.paths.notes().join("note-old.md")).unwrap(), NOTE);
    assert_eq!(reopened.call("notes.projection.status", json!({"id":"note-old"})).unwrap()["items"][0]["status"], "saved");
    assert_eq!(old.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), 2);
}

#[test]
fn restore_rebases_changed_notes_and_preserves_independent_file_edits() {
    for independent_edit in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let core = Core::open(temp.path()).unwrap();
        core.call("notes.save", json!({"id":"note-old","content":"Original backup content"})).unwrap();
        let backup = core.call("backup", json!({})).unwrap();
        let source = Connection::open(PathBuf::from(text(&backup, "path")).join("workbench.sqlite")).unwrap();
        let stale = json!({"resolutionHistory":[{"id":"source-operation"}],"ownedFailedWrite":{"originalHash":"source-baseline","targetHash":hash(b"Original backup content"),"currentHash":hash(b"Independent current file")}});
        source.execute("UPDATE note_projections SET data=?1 WHERE note_id='note-old'", [stale.to_string()]).unwrap();
        core.call("notes.save", json!({"id":"note-old","content":"Changed after backup"})).unwrap();
        let file = core.paths.notes().join("note-old.md");
        if independent_edit { fs::write(&file, "Independent current file").unwrap(); }
        let restored = core.call("backup.restore", json!({"path":backup["path"],"confirmed":true})).unwrap();
        assert_eq!(core.call("notes.list", json!({})).unwrap()["items"][0]["content"], "Original backup content");
        assert_eq!(fs::read_to_string(&file).unwrap(), if independent_edit {"Independent current file"} else {"Original backup content"});
        assert_eq!(restored["projection"]["status"], if independent_edit {"pending"} else {"saved"});
        let raw: String = core.db.lock().unwrap().query_row("SELECT data FROM note_projections WHERE note_id='note-old'", [], |row| row.get(0)).unwrap();
        let data: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(data.get("ownedFailedWrite").is_none());
        assert_eq!(data["resolutionHistory"][0]["id"], "source-operation");
        assert_eq!(source.query_row("SELECT data FROM note_projections WHERE note_id='note-old'", [], |row| row.get::<_, String>(0)).unwrap(), stale.to_string());
    }
}

#[test]
fn unavailable_selected_workspace_does_not_replace_registry_and_recovers_on_return() {
    let temp = tempfile::tempdir().unwrap();
    let bootstrap = temp.path().join("bootstrap");
    let selected = temp.path().join("selected");
    let core = Core::open(&selected).unwrap();
    let descriptor = workspace_descriptor(&core.paths);
    drop(core);
    let mut registry = WorkspaceRegistry::open(bootstrap.clone()).unwrap();
    registry.select(descriptor).unwrap();
    let before = hash(&fs::read(bootstrap.join("workspaces.json")).unwrap());
    let offline = temp.path().join("offline");
    fs::rename(&selected, &offline).unwrap();
    let error = registry.startup_root(false).unwrap_err();
    assert!(error.contains(selected.to_string_lossy().as_ref()));
    assert_eq!(hash(&fs::read(bootstrap.join("workspaces.json")).unwrap()), before);
    assert!(!bootstrap.join("workbench.sqlite").exists());
    fs::rename(&offline, &selected).unwrap();
    assert_eq!(registry.startup_root(false).unwrap(), selected);
    assert_eq!(registry.startup_root(true).unwrap(), bootstrap);
}

#[test]
fn newer_selected_schema_reports_version_and_keeps_saved_selection() {
    let temp = tempfile::tempdir().unwrap();
    let bootstrap = temp.path().join("bootstrap");
    let selected = temp.path().join("selected");
    let core = Core::open(&selected).unwrap();
    let descriptor = workspace_descriptor(&core.paths);
    core.db.lock().unwrap().pragma_update(None, "user_version", crate::SCHEMA_VERSION + 1).unwrap();
    drop(core);
    let mut registry = WorkspaceRegistry::open(bootstrap.clone()).unwrap();
    registry.select(descriptor).unwrap();
    let before = fs::read(bootstrap.join("workspaces.json")).unwrap();
    let error = registry.startup_root(false).unwrap_err();
    assert!(error.contains(&(crate::SCHEMA_VERSION + 1).to_string()), "{error}");
    assert_eq!(registry.selected(), Some(selected));
    assert_eq!(fs::read(bootstrap.join("workspaces.json")).unwrap(), before);
}

#[test]
fn restore_serializes_real_writers_and_snapshots_every_pre_lock_commit() {
    use std::{sync::mpsc, thread, time::Duration};
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    core.call("notes.save", json!({"id":"race-note","content":"Restore source"})).unwrap();
    let backup = core.call("backup", json!({})).unwrap();
    core.call("notes.save", json!({"id":"race-note","content":"Current before external writer"})).unwrap();
    let database = core.paths.database();
    let (finish_tx, finish_rx) = mpsc::channel();
    let (handle_tx, handle_rx) = mpsc::channel();
    crate::backup_restore::set_test_hook(move |phase| match phase {
        "before_destination_lock" => {
            let db = Connection::open(&database).unwrap();
            db.execute("UPDATE notes SET content='Committed before restore lock' WHERE id='race-note'", []).unwrap();
        }
        "locked_snapshot_saved" => {
            let db = Connection::open(&database).unwrap();
            db.busy_timeout(Duration::ZERO).unwrap();
            assert_eq!(db.execute("UPDATE notes SET content='Must not commit in the gap' WHERE id='race-note'", []).unwrap_err().sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseBusy));
            let database = database.clone();
            let finish_tx = finish_tx.clone();
            let (started_tx, started_rx) = mpsc::channel();
            let writer = thread::spawn(move || {
                let db = Connection::open(database).unwrap();
                db.busy_timeout(Duration::from_secs(5)).unwrap();
                started_tx.send(()).unwrap();
                db.execute("UPDATE notes SET content='Committed after restore' WHERE id='race-note'", []).unwrap();
                finish_tx.send(()).unwrap();
            });
            started_rx.recv().unwrap();
            assert!(finish_rx.recv_timeout(Duration::from_millis(80)).is_err());
            handle_tx.send(writer).unwrap();
        }
        "database_restored" => { finish_rx.recv_timeout(Duration::from_secs(5)).unwrap(); }
        _ => {}
    });
    let restored = core.call("backup.restore", json!({"path":backup["path"],"confirmed":true})).unwrap();
    handle_rx.recv().unwrap().join().unwrap();
    let before = Connection::open(PathBuf::from(text(&restored,"beforeRestoreBackup")).join("workbench.sqlite")).unwrap();
    assert_eq!(before.query_row("SELECT content FROM notes WHERE id='race-note'", [], |row| row.get::<_, String>(0)).unwrap(), "Committed before restore lock");
    assert_eq!(core.db.lock().unwrap().query_row("SELECT content FROM notes WHERE id='race-note'", [], |row| row.get::<_, String>(0)).unwrap(), "Committed after restore");
    crate::backup_restore::set_test_hook(|_|{});
}

#[test]
fn restore_rechecks_all_activity_after_the_destination_lock() {
    for (kind, sql) in [
        ("task", "INSERT INTO tasks VALUES('late-task','{}','running')"),
        ("task-run", "INSERT INTO task_runs VALUES('late-run','late-task','running','{}','now',NULL)"),
        ("discovery-run", "INSERT INTO discovery_runs VALUES('late-discovery','running','{}','now','now')"),
        ("summary-run", "INSERT INTO summary_runs VALUES('late-summary','late-paper','running','{}','now','now')"),
        ("reading-draft", "INSERT INTO agent_sessions VALUES('late-session','{}','now'); INSERT INTO reading_messages VALUES('late-message','late-session','assistant',0,'{}','now'); INSERT INTO reading_attempts VALUES('late-attempt','late-session','late-message','draft',0,1,'{}','now')"),
        ("reading-generating", "INSERT INTO agent_sessions VALUES('late-session','{}','now'); INSERT INTO reading_messages VALUES('late-message','late-session','assistant',0,'{}','now'); INSERT INTO reading_attempts VALUES('late-attempt','late-session','late-message','generating',0,1,'{}','now')"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let core = Core::open(temp.path()).unwrap();
        core.call("notes.save", json!({"id":"activity-note","content":"Before backup"})).unwrap();
        let backup = core.call("backup", json!({})).unwrap();
        core.call("notes.save", json!({"id":"activity-note","content":"Current protected"})).unwrap();
        let database = core.paths.database();
        crate::backup_restore::set_test_hook(move |phase| {
            if phase == "before_destination_lock" { Connection::open(&database).unwrap().execute_batch(sql).unwrap(); }
        });
        let error = core.call("backup.restore", json!({"path":backup["path"],"confirmed":true})).unwrap_err();
        assert!(error.contains("未完成阅读尝试"), "{kind}: {error}");
        assert_eq!(core.db.lock().unwrap().query_row("SELECT content FROM notes WHERE id='activity-note'", [], |row| row.get::<_,String>(0)).unwrap(), "Current protected");
        assert_eq!(fs::read_to_string(core.paths.notes().join("activity-note.md")).unwrap(), "Current protected");
        Connection::open(core.paths.database()).unwrap().execute("INSERT INTO settings VALUES('after-abort','true','now')", []).unwrap();
        crate::backup_restore::set_test_hook(|_|{});
    }
}

#[cfg(windows)]
#[test]
fn restoring_markdown_preserves_edits_and_new_files_racing_after_the_first_read() {
    for existing in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let core = Core::open(temp.path()).unwrap();
        core.call("notes.save", json!({"id":"file-race","content":"Restore source"})).unwrap();
        let backup = core.call("backup", json!({})).unwrap();
        let path = core.paths.notes().join("file-race.md");
        if existing { core.call("notes.save", json!({"id":"file-race","content":"Current projection"})).unwrap(); }
        else { fs::remove_file(&path).unwrap(); }
        let external_path = path.clone();
        crate::backup_restore::set_test_hook(move |phase| {
            if phase == "before_projection_write" {
                let external_path = external_path.clone();
                std::thread::spawn(move || fs::write(external_path, "Independent concurrent edit").unwrap()).join().unwrap();
            }
        });
        let restored = core.call("backup.restore", json!({"path":backup["path"],"confirmed":true})).unwrap();
        assert_eq!(restored["projection"]["status"], "pending");
        assert_eq!(restored["projection"]["items"][0]["status"], "conflict");
        assert_eq!(fs::read_to_string(&path).unwrap(), "Independent concurrent edit");
        let raw: String = core.db.lock().unwrap().query_row("SELECT data FROM note_projections WHERE note_id='file-race'", [], |row| row.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&raw).unwrap()["restoreProjection"], true);
        crate::backup_restore::set_test_hook(|_|{});
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "Independent concurrent edit");
        assert_eq!(reopened.call("notes.list",json!({})).unwrap()["items"][0]["content"], "Restore source");
    }
}

#[cfg(windows)]
#[test]
fn restoring_markdown_holds_a_windows_write_and_replace_lock() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    core.call("notes.save", json!({"id":"locked-note","content":"Restore source"})).unwrap();
    let backup = core.call("backup", json!({})).unwrap();
    core.call("notes.save", json!({"id":"locked-note","content":"Current projection"})).unwrap();
    let path = core.paths.notes().join("locked-note.md");
    let check = path.clone();
    crate::backup_restore::set_test_hook(move |phase| {
        if phase == "restore_file_locked" {
            let check = check.clone();
            std::thread::spawn(move || {
                assert!(fs::write(&check,"Must be blocked").is_err());
                assert!(fs::rename(&check,check.with_extension("renamed")).is_err());
            }).join().unwrap();
        }
    });
    let restored = core.call("backup.restore", json!({"path":backup["path"],"confirmed":true})).unwrap();
    assert_eq!(restored["projection"]["status"], "saved");
    assert_eq!(fs::read_to_string(path).unwrap(), "Restore source");
    crate::backup_restore::set_test_hook(|_|{});
}

#[test]
fn restore_interrupt_child() {
    let Ok(root) = std::env::var("RWB_RESTORE_INTERRUPT_ROOT") else { return; };
    let root = PathBuf::from(root);
    let phase = std::env::var("RWB_RESTORE_INTERRUPT_PHASE").unwrap();
    let core = Core::open(&root).unwrap();
    let names = tables(&core.db.lock().unwrap());
    let before = rows(&core.db.lock().unwrap(), &names);
    fs::write(root.join("interrupt-before.json"),serde_json::to_vec(&before).unwrap()).unwrap();
    let ready = root.join("interrupt-ready");
    crate::backup_restore::set_test_hook(move |current| {
        if current == phase {
            fs::write(&ready, current).unwrap();
            loop { std::thread::park(); }
        }
    });
    core.call("backup.restore", json!({"path":root.join("backups/interrupt-source"),"confirmed":true})).unwrap();
    panic!("The interrupt child must be terminated at the requested restore boundary");
}

#[test]
fn restore_allows_idle_prepared_extraction_and_cached_translations() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    let backup = core.call("backup",json!({})).unwrap();
    core.db.lock().unwrap().execute_batch("INSERT INTO research_extraction_tasks VALUES('idle-extract','idle-paper','ready','{}','now'); INSERT INTO research_extraction_runs VALUES('idle-extract','{}','now','now'); INSERT INTO translations VALUES('cached-translation','{\"status\":\"completed\"}','now');").unwrap();
    assert_eq!(core.call("backup.restore",json!({"path":backup["path"],"confirmed":true})).unwrap()["status"],"restored");
}

#[test]
fn restore_rejects_non_wal_without_replacing_current_rows() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    core.call("notes.save",json!({"id":"journal-note","content":"Restore source"})).unwrap();
    let backup = core.call("backup",json!({})).unwrap();
    core.call("notes.save",json!({"id":"journal-note","content":"Current protected"})).unwrap();
    core.db.lock().unwrap().pragma_update(None,"journal_mode","DELETE").unwrap();
    let names = tables(&core.db.lock().unwrap());
    let before = rows(&core.db.lock().unwrap(),&names);
    let error = core.call("backup.restore",json!({"path":backup["path"],"confirmed":true})).unwrap_err();
    assert!(error.contains("WAL"));
    assert_eq!(rows(&core.db.lock().unwrap(),&names),before);
    assert_eq!(fs::read_to_string(core.paths.notes().join("journal-note.md")).unwrap(),"Current protected");
}

#[test]
fn force_killed_restore_rolls_back_partial_database_and_reopens_committed_pending_files() {
    use std::{process::{Command, Stdio}, time::{Duration, Instant}};
    let phases: &[&str] = if cfg!(windows) { &["replacement_started", "database_restored", "restore_file_written"] } else { &["replacement_started", "database_restored"] };
    for &phase in phases {
        let temp = tempfile::tempdir().unwrap();
        let core = Core::open(temp.path()).unwrap();
        core.call("notes.save", json!({"id":"interrupt-note","content":"Restore source"})).unwrap();
        let backup = core.call("backup", json!({})).unwrap();
        let source = core.paths.backups_dir.join("interrupt-source");
        fs::rename(PathBuf::from(text(&backup,"path")), &source).unwrap();
        core.call("notes.save", json!({"id":"interrupt-note","content":"Current protected"})).unwrap();
        let names = tables(&core.db.lock().unwrap());
        let before_open = rows(&core.db.lock().unwrap(), &names);
        drop(core);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "upgrade_closeout_tests::restore_interrupt_child", "--nocapture"])
            .env("RWB_RESTORE_INTERRUPT_ROOT", temp.path())
            .env("RWB_RESTORE_INTERRUPT_PHASE", phase)
            .stdout(Stdio::null()).stderr(Stdio::inherit()).spawn().unwrap();
        let started = Instant::now();
        while !temp.path().join("interrupt-ready").exists() {
            if child.try_wait().unwrap().is_some() || started.elapsed() > Duration::from_secs(15) {
                let _ = child.kill(); let _ = child.wait();
                panic!("Restore child did not reach {phase}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        // Core::open legitimately rechecks projections and advances their updated_at.
        // The restore baseline is taken after that open and before backup.restore starts.
        let before: BTreeMap<String,Vec<String>> = serde_json::from_slice(&fs::read(temp.path().join("interrupt-before.json")).unwrap()).unwrap();
        for name in &names {
            if name != "note_projections" { assert_eq!(before[name],before_open[name]); }
        }
        let db = Connection::open(temp.path().join("workbench.sqlite")).unwrap();
        assert_eq!(db.query_row("PRAGMA integrity_check", [], |row| row.get::<_,String>(0)).unwrap(), "ok");
        if phase == "replacement_started" { assert_eq!(rows(&db,&names), before); }
        else {
            assert_eq!(db.query_row("SELECT state FROM note_projections WHERE note_id='interrupt-note'", [], |row| row.get::<_,String>(0)).unwrap(), "pending");
            assert_eq!(fs::read_to_string(temp.path().join("vault/notes/interrupt-note.md")).unwrap(), if phase=="database_restored" {"Current protected"} else {"Restore source"});
        }
        let backup_root = temp.path().join("backups");
        let rollback = fs::read_dir(&backup_root).unwrap().filter_map(|entry| entry.ok()).map(|entry|entry.path()).find(|directory| {
            fs::read_to_string(directory.join("manifest.json")).ok().and_then(|raw|serde_json::from_str::<serde_json::Value>(&raw).ok()).is_some_and(|manifest|manifest["restoreDestinationLocked"]==true)
        }).expect("lock-protected rollback backup");
        let snapshot = Connection::open(rollback.join("workbench.sqlite")).unwrap();
        assert_eq!(rows(&snapshot,&names), before);
        drop(db);
        let reopened = Core::open(temp.path()).unwrap();
        assert_eq!(fs::read_to_string(reopened.paths.notes().join("interrupt-note.md")).unwrap(), if phase=="replacement_started" {"Current protected"} else {"Restore source"});
        let (state, raw): (String,String) = reopened.db.lock().unwrap().query_row("SELECT state,data FROM note_projections WHERE note_id='interrupt-note'",[],|row|Ok((row.get(0)?,row.get(1)?))).unwrap();
        assert_eq!(state,"saved");
        assert!(serde_json::from_str::<serde_json::Value>(&raw).unwrap().get("restoreProjection").is_none());
        println!("forceKillPhase={phase}; integrity=ok; rollbackSnapshotAllRows=equal; reopen=saved; restoreProjection=cleared");
    }
}
