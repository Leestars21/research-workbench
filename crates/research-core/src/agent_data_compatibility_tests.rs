use crate::{hash, text, workspace_descriptor, Core, CorePaths, WorkspaceRegistry, SCHEMA_VERSION};
use rusqlite::{params, types::Value as SqlValue, Connection};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}};

const NOTE: &str = "Original human note: $x=5$ MPa.\r\n";
const PARSE: &str = "Original cached methods: calibration and independent validation.";

fn pdf() -> Vec<u8> {
    let stream = "BT /F1 12 Tf 20 150 Td (Original study: x=5 MPa) Tj ET";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut output = "%PDF-1.4\n".to_string();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(output.len());
        output.push_str(&format!("{} 0 obj\n{object}\nendobj\n", index + 1));
    }
    let xref = output.len();
    output.push_str("xref\n0 6\n0000000000 65535 f \n");
    for offset in offsets { output.push_str(&format!("{offset:010} 00000 n \n")); }
    output.push_str(&format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"));
    output.into_bytes()
}

fn old_workspace(root: &Path) -> Connection {
    old_workspace_at_schema(root, 2)
}

pub(crate) fn old_workspace_at_schema(root: &Path, schema: i64) -> Connection {
    fs::create_dir_all(root.join("vault/notes")).unwrap();
    fs::create_dir_all(root.join("cache")).unwrap();
    fs::write(root.join("vault/notes/note-old.md"), NOTE).unwrap();
    fs::write(root.join("original.pdf"), pdf()).unwrap();
    let cache = crate::attachment_tests::cache(
        &root.join("cache"), "101", "ATTACHA1", "PAPER001", &[PARSE.to_string()], 1, "2026-01-01T00:00:00Z"
    );
    let db = Connection::open(root.join("workbench.sqlite")).unwrap();
    let sql = match schema {
        2 => include_str!("../tests/fixtures/agent-data-schema-0.1.4.sql"),
        3 => include_str!("../tests/fixtures/agent-data-schema-0.1.5.sql"),
        4 => include_str!("../tests/fixtures/agent-data-schema-0.1.5-stage-b.sql"),
        _ => panic!("Use a published frozen schema, not a relabelled fixture."),
    };
    db.execute_batch(sql).unwrap();
    db.pragma_update(None, "user_version", schema).unwrap();
    db.execute_batch("PRAGMA wal_autocheckpoint=0;").unwrap();
    let paper = json!({"id":"paper-old","key":"PAPER001","title":"Original study","source":"local-pdf","pdfPath":root.join("original.pdf")});
    db.execute("INSERT INTO papers VALUES('paper-old','','','Original study','originalstudy',?1,'Inbox',?2)", params![paper.to_string(), crate::now()]).unwrap();
    let attachment = json!({"key":"ATTACHA1","parentItem":"PAPER001","paperId":"paper-old","itemType":"attachment","contentType":"application/pdf","filename":"original.pdf","path":root.join("original.pdf"),"isPdf":true});
    db.execute("INSERT INTO attachments VALUES('ATTACHA1','paper-old',?1,?2)", params![attachment.to_string(), crate::now()]).unwrap();
    db.execute("INSERT INTO notes VALUES('note-old','paper-old','Original note',?1,'old-revision')", [NOTE]).unwrap();
    let project = json!({"id":"project-old","name":"Original project","paperIds":["paper-old"],"noteIds":["note-old"],"sessionIds":["session-old"],"customField":{"retained":true}});
    db.execute("INSERT INTO projects VALUES('project-old',?1)", [project.to_string()]).unwrap();
    let session = json!({"id":"session-old","title":"Original discussion","paperId":"paper-old","draft":"Original unsent draft","providerThreadId":"original-retained-thread","messages":[{"role":"user","text":"Original question"},{"role":"assistant","text":"Original answer"}]});
    db.execute("INSERT INTO agent_sessions VALUES('session-old',?1,'old-revision')", [session.to_string()]).unwrap();
    let template = json!({"name":"Original valid template","mode":"staged-merge","version":3,"steps":[{"id":"methods","title":"Methods","prompt":"Read {{title}}: {{evidence}}","focus":["method"]},{"id":"results","title":"Results","prompt":"Check {{evidence}}","focus":["results"]}],"merge":{"prompt":"Integrate {{title}}: {{stageResults}}"}});
    db.execute("INSERT INTO summary_templates VALUES('template-old',?1,'old-revision')", [template.to_string()]).unwrap();
    let custom_builtin = json!({"name":"My old quick template","mode":"single","version":5,"basedOnBuiltinVersion":1,"steps":[{"id":"s1","title":"Custom summary","prompt":"Keep my wording. {{title}} {{evidence}}","focus":[]}]});
    db.execute("INSERT INTO summary_templates VALUES('builtin-quick',?1,'old-revision')", [custom_builtin.to_string()]).unwrap();
    for (key, value) in [
        ("zoteroProfileDiscovery", json!(false)),
        ("zoteroUrl", json!("http://127.0.0.1:1")),
        ("mineruRoot", json!(root.join("cache"))),
        ("summaryDefaultTemplate", json!("template-old")),
        ("workspace", json!({"prompt":"Original unsent draft","threadId":"original-retained-thread","tabs":[{"kind":"pdf","paperId":"paper-old","page":1,"source":attachment}]})),
    ] {
        db.execute("INSERT INTO settings VALUES(?1,?2,'old-revision')", params![key, value.to_string()]).unwrap();
    }
    db.execute("INSERT INTO mineru_overrides VALUES('ATTACHA1','paper-old',?1,?2,'old-revision')", params![cache.to_string_lossy(), json!({"cacheDir":cache,"method":"user-asserted"}).to_string()]).unwrap();
    db
}

pub(crate) fn legacy_rows(db: &Connection) -> BTreeMap<String, Vec<String>> {
    let names = ["papers", "attachments", "notes", "projects", "summary_templates", "agent_sessions", "settings", "mineru_overrides"];
    names.into_iter().map(|name| {
        let mut statement = db.prepare(&format!("SELECT * FROM {name}")).unwrap();
        let columns = statement.column_count();
        let mut rows = statement.query_map([], |row| {
            let values = (0..columns).map(|index| row.get::<_, SqlValue>(index)).collect::<Result<Vec<_>, _>>()?;
            Ok(format!("{values:?}"))
        }).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
        rows.sort();
        (name.to_string(), rows)
    }).collect()
}

fn register(root: &Path, bootstrap: &Path) -> WorkspaceRegistry {
    let mut registry = WorkspaceRegistry::open(bootstrap.to_path_buf()).unwrap();
    registry.select(workspace_descriptor(&CorePaths::defaults(root))).unwrap();
    registry
}

#[test]
fn persistent_data_root_keeps_the_historical_directory_and_rejects_missing_os_location() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::persistent_application_root(Some(temp.path().to_path_buf())).unwrap();
    assert_eq!(root, temp.path().join("ResearchWorkbenchDev"));
    assert_eq!(crate::application_data_root().unwrap(), crate::development_default_root().unwrap());
    assert!(crate::persistent_application_root(None).unwrap_err().contains("未使用临时目录"));
    assert!(crate::persistent_application_root(Some(PathBuf::from("relative-data"))).is_err());
    assert!(!root.exists());
}

#[test]
fn status_preserves_optional_development_task_with_version_neutral_label() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    let status = core.call("status", json!({})).unwrap();
    assert!(status.as_object().unwrap().contains_key("developmentTask"));
    let expected = serde_json::to_value(crate::development_default_root().map(|_| "research-workbench-development")).unwrap();
    assert_eq!(status["developmentTask"], expected);
    assert_eq!(status["schemaVersion"], SCHEMA_VERSION);
    assert_eq!(status["schemaExtensions"], json!(["attachment-identity-0.1.4", "continuous-reading"]));
}

#[test]
fn registered_schema_two_keeps_valid_templates_pdf_cache_links_and_reopens() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("old-workspace");
    let bootstrap = temp.path().join("bootstrap");
    let mut old = Some(old_workspace(&root));
    let expected = legacy_rows(old.as_ref().unwrap());
    let mut expected_after_reads = expected.clone();
    let note_before = fs::read(root.join("vault/notes/note-old.md")).unwrap();
    let cache_before = fs::read(root.join("cache/101/full.md")).unwrap();
    assert!(fs::metadata(root.join("workbench.sqlite-wal")).unwrap().len() > 0);
    register(&root, &bootstrap);
    let registry_before = fs::read(bootstrap.join("workspaces.json")).unwrap();
    for reopen in 0..2 {
        let selected = WorkspaceRegistry::open(bootstrap.clone()).unwrap().startup_root(false).unwrap();
        let core = Core::open(&selected).unwrap();
        assert_eq!(legacy_rows(&core.db.lock().unwrap()), expected_after_reads);
        drop(old.take());
        assert_eq!(core.call("status", json!({})).unwrap()["schemaVersion"], SCHEMA_VERSION);
        let backups = core.call("backup.list", json!({})).unwrap();
        assert_eq!(backups["items"].as_array().unwrap().len(), 1);
        let backup_path = PathBuf::from(text(&backups["items"][0], "path"));
        assert_eq!(fs::read(backup_path.join("original-markdown/note-old.md")).unwrap(), note_before);
        let snapshot = Connection::open(backup_path.join("workbench.sqlite")).unwrap();
        assert_eq!(snapshot.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), 2);
        assert_eq!(legacy_rows(&snapshot), expected);
        drop(snapshot);
        let template = core.call("summaries.templates.get", json!({"id":"template-old"})).unwrap();
        assert!(core.call("summaries.templates.validate", json!({"template":template})).unwrap()["ok"].as_bool().unwrap());
        assert_eq!(template["version"], 3);
        assert_eq!(core.call("summaries.templates.list", json!({})).unwrap()["defaultId"], "template-old");
        let customized = core.call("summaries.templates.get", json!({"id":"builtin-quick"})).unwrap();
        assert_eq!(customized["version"], 5);
        assert_eq!(customized["steps"][0]["prompt"], "Keep my wording. {{title}} {{evidence}}");
        let project = core.call("projects.get", json!({"id":"project-old"})).unwrap();
        assert_eq!(project["counts"], json!({"papers":1,"notes":1,"sessions":1}));
        assert_eq!(project["project"]["customField"]["retained"], true);
        assert_eq!(core.call("notes.get", json!({"id":"note-old"})).unwrap()["note"]["content"], NOTE);
        let cached_attachment: String = core.db.lock().unwrap().query_row("SELECT data FROM attachments WHERE key='ATTACHA1'", [], |row| row.get(0)).unwrap();
        let read_error = core.call("reader.load", json!({"paperId":"paper-old","attachmentKey":"ATTACHA1"})).unwrap_err();
        assert!(read_error.contains("库身份缺失"));
        let cache_error = core.call("mineru.read", json!({"paperId":"paper-old","attachmentKey":"ATTACHA1"})).unwrap_err();
        assert!(cache_error.contains("库身份缺失"));
        assert_eq!(core.db.lock().unwrap().query_row("SELECT data FROM attachments WHERE key='ATTACHA1'", [], |row| row.get::<_, String>(0)).unwrap(), cached_attachment);
        assert_eq!(fs::read(root.join("original.pdf")).unwrap(), pdf());
        assert_eq!(fs::read(root.join("cache/101/full.md")).unwrap(), cache_before);
        assert_eq!(fs::read(root.join("vault/notes/note-old.md")).unwrap(), NOTE.as_bytes());
        assert_eq!(fs::read(bootstrap.join("workspaces.json")).unwrap(), registry_before);
        assert_eq!(core.call("workspace.get", json!({})).unwrap()["threadId"], "original-retained-thread");
        let binding = core.get_setting("zoteroLibraryBinding").unwrap().unwrap();
        assert_eq!(binding["identity"], "zotero:unknown-instance:user");
        assert_eq!(binding["basis"], "unknown");
        assert_eq!(binding["endpoint"], "http://127.0.0.1:1/");
        assert_eq!(binding["libraryScope"], "personal-users-0");
        if reopen == 0 {
            // The first refused attachment read creates a binding. Every pre-existing row must
            // still match exactly, and the second reopen must retain this new row too.
            let row = core.db.lock().unwrap().query_row(
                "SELECT key,value,updated_at FROM settings WHERE key='zoteroLibraryBinding'",
                [], |row| Ok(format!("{:?}", [row.get::<_, SqlValue>(0)?, row.get::<_, SqlValue>(1)?, row.get::<_, SqlValue>(2)?])),
            ).unwrap();
            let settings = expected_after_reads.get_mut("settings").unwrap();
            settings.push(row);
            settings.sort();
        }
        assert_eq!(legacy_rows(&core.db.lock().unwrap()), expected_after_reads);
        drop(core);
    }
}

#[test]
fn published_schema_three_upgrades_once_without_rewriting_user_templates() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("published-workspace");
    let bootstrap = temp.path().join("bootstrap");
    let old = old_workspace_at_schema(&root, 3);
    let expected = legacy_rows(&old);
    register(&root, &bootstrap);
    drop(old);
    for _ in 0..2 {
        let registry = WorkspaceRegistry::open(bootstrap.clone()).unwrap();
        let core = Core::open(registry.startup_root(false).unwrap()).unwrap();
        assert_eq!(legacy_rows(&core.db.lock().unwrap()), expected);
        assert_eq!(core.call("status", json!({})).unwrap()["schemaVersion"], SCHEMA_VERSION);
        let backups = core.call("backup.list", json!({})).unwrap();
        assert_eq!(backups["items"].as_array().unwrap().len(), 1);
        let snapshot = Connection::open(PathBuf::from(text(&backups["items"][0], "path")).join("workbench.sqlite")).unwrap();
        assert_eq!(snapshot.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), 3);
        assert_eq!(legacy_rows(&snapshot), expected);
        assert_eq!(core.call("summaries.templates.get", json!({"id":"template-old"})).unwrap()["version"], 3);
        assert_eq!(core.call("summaries.templates.get", json!({"id":"builtin-quick"})).unwrap()["steps"][0]["prompt"], "Keep my wording. {{title}} {{evidence}}");
        assert_eq!(core.call("projects.get", json!({"id":"project-old"})).unwrap()["counts"]["papers"], 1);
        assert_eq!(fs::read(root.join("original.pdf")).unwrap(), pdf());
        assert_eq!(fs::read(root.join("vault/notes/note-old.md")).unwrap(), NOTE.as_bytes());
    }
}

#[test]
fn incomplete_schema_three_repairs_the_shipped_trash_table_with_a_retained_backup() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("early-workspace");
    let old = old_workspace_at_schema(&root, 3);
    old.execute_batch("DROP TABLE local_trash;").unwrap();
    let expected = legacy_rows(&old);
    let note_before = fs::read(root.join("vault/notes/note-old.md")).unwrap();
    drop(old);
    let core = Core::open(&root).unwrap();
    assert_eq!(legacy_rows(&core.db.lock().unwrap()), expected);
    assert_eq!(core.call("notes.list", json!({})).unwrap()["items"][0]["content"], NOTE);
    assert!(core.call("local.trash.list", json!({})).unwrap()["items"].as_array().unwrap().is_empty());
    let backups = core.call("backup.list", json!({})).unwrap();
    assert_eq!(backups["items"].as_array().unwrap().len(), 1);
    let backup_path = PathBuf::from(text(&backups["items"][0], "path"));
    assert_eq!(fs::read(backup_path.join("original-markdown/note-old.md")).unwrap(), note_before);
    let snapshot = Connection::open(backup_path.join("workbench.sqlite")).unwrap();
    assert_eq!(snapshot.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), 3);
    assert_eq!(legacy_rows(&snapshot), expected);
    drop(snapshot);
    drop(core);
    let reopened = Core::open(root).unwrap();
    assert_eq!(reopened.call("backup.list", json!({})).unwrap()["items"].as_array().unwrap().len(), 1);
}

#[test]
fn missing_selected_workspace_is_not_recreated_and_recovers_at_its_original_path() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let retained = temp.path().join("temporarily-unavailable");
    drop(old_workspace(&root));
    let bootstrap = temp.path().join("bootstrap");
    register(&root, &bootstrap);
    let registry_before = fs::read(bootstrap.join("workspaces.json")).unwrap();
    fs::rename(&root, &retained).unwrap();
    let registry = WorkspaceRegistry::open(bootstrap.clone()).unwrap();
    let failure = registry.startup_root(false).unwrap_err();
    assert!(failure.contains("原选择已保留") && failure.contains(&root.display().to_string()));
    assert!(!root.exists());
    assert_eq!(fs::read(bootstrap.join("workspaces.json")).unwrap(), registry_before);
    fs::rename(retained, &root).unwrap();
    assert_eq!(registry.startup_root(false).unwrap(), root);
    assert_eq!(fs::read(root.join("vault/notes/note-old.md")).unwrap(), NOTE.as_bytes());
}

#[test]
fn corrupt_or_newer_selected_database_is_rejected_without_changing_files_or_selection() {
    for scenario in ["corrupt", "newer", "missing-database"] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let bootstrap = temp.path().join("bootstrap");
        drop(old_workspace(&root));
        register(&root, &bootstrap);
        let database = root.join("workbench.sqlite");
        match scenario {
            "corrupt" => fs::write(&database, b"retained damaged database bytes").unwrap(),
            "newer" => {
                let db = Connection::open(&database).unwrap();
                db.pragma_update(None, "user_version", SCHEMA_VERSION + 1).unwrap();
            },
            _ => fs::rename(&database, root.join("retained.sqlite")).unwrap(),
        }
        let database_before = fs::read(&database).ok();
        let registry_before = fs::read(bootstrap.join("workspaces.json")).unwrap();
        let failure = WorkspaceRegistry::open(bootstrap.clone()).unwrap().startup_root(false).unwrap_err();
        assert!(failure.contains("原选择已保留") && failure.contains(&root.display().to_string()));
        assert_eq!(fs::read(&database).ok(), database_before);
        assert_eq!(fs::read(bootstrap.join("workspaces.json")).unwrap(), registry_before);
        assert_eq!(fs::read(root.join("vault/notes/note-old.md")).unwrap(), NOTE.as_bytes());
        assert!(!root.join("backups").exists());
    }
}

#[test]
fn invalid_saved_index_does_not_fall_back_and_explicit_test_root_stays_exact() {
    let temp = tempfile::tempdir().unwrap();
    let bootstrap = temp.path().join("bootstrap");
    fs::create_dir(&bootstrap).unwrap();
    for document in [
        json!({"schemaVersion":1,"selectedId":"workspace-missing","items":[]}),
        json!({"schemaVersion":1,"selectedId":"workspace-relative","items":[{"id":"workspace-relative","path":"relative-user-data"}]}),
    ] {
        crate::workspaces::atomic_json(&bootstrap.join("workspaces.json"), &document).unwrap();
        let before = fs::read(bootstrap.join("workspaces.json")).unwrap();
        let registry = WorkspaceRegistry::open(bootstrap.clone()).unwrap();
        assert!(registry.startup_root(false).unwrap_err().contains("原注册表已保留"));
        assert_eq!(registry.startup_root(true).unwrap(), bootstrap);
        assert_eq!(fs::read(bootstrap.join("workspaces.json")).unwrap(), before);
        assert!(!bootstrap.join("workbench.sqlite").exists());
    }
}

#[test]
fn saved_workspace_identity_mismatch_keeps_the_registered_path_and_original_records() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let bootstrap = temp.path().join("bootstrap");
    let old = old_workspace(&root);
    let expected = legacy_rows(&old);
    let mut descriptor = workspace_descriptor(&CorePaths::defaults(&root));
    descriptor["id"] = json!("workspace-different-identity");
    let mut registry = WorkspaceRegistry::open(bootstrap.clone()).unwrap();
    registry.select(descriptor).unwrap();
    let before = fs::read(bootstrap.join("workspaces.json")).unwrap();
    assert!(registry.startup_root(false).unwrap_err().contains("身份与目录不匹配"));
    assert_eq!(fs::read(bootstrap.join("workspaces.json")).unwrap(), before);
    assert_eq!(legacy_rows(&old), expected);
    assert!(!root.join("backups").exists());
}

#[test]
fn failed_old_schema_migration_keeps_valid_original_data_and_can_be_retried() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let old = old_workspace(&root);
    let expected = legacy_rows(&old);
    old.execute_batch("CREATE TABLE reading_attempts(id TEXT PRIMARY KEY);").unwrap();
    assert!(Core::open(&root).is_err());
    assert_eq!(old.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), 2);
    assert_eq!(legacy_rows(&old), expected);
    assert_eq!(old.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='reading_messages'", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    assert_eq!(fs::read(root.join("original.pdf")).unwrap(), pdf());
    assert!(String::from_utf8(fs::read(root.join("cache/101/full.md")).unwrap()).unwrap().contains(PARSE));
    old.execute_batch("DROP TABLE reading_attempts;").unwrap();
    drop(old);
    let reopened = Core::open(&root).unwrap();
    assert_eq!(legacy_rows(&reopened.db.lock().unwrap()), expected);
    assert!(reopened.call("summaries.templates.get", json!({"id":"template-old"})).unwrap()["issues"].as_array().unwrap().is_empty());
}
