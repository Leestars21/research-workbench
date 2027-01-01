use crate::{text, Core, SCHEMA_VERSION};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::{Path,PathBuf}, time::{Duration,Instant}};

fn restore(core:&Core,backup:&Value)->crate::CoreResult<Value> {
    core.call("backup.restore",json!({"path":backup["path"],"confirmed":true}))
}
fn old_backup(core:&Core,schema:i64,conflict:bool)->(tempfile::TempDir,Value) {
    let source=tempfile::tempdir().unwrap();
    let old=crate::agent_data_compatibility_tests::old_workspace_at_schema(source.path(),schema);
    if conflict {old.execute_batch("CREATE TABLE model_runs(id TEXT PRIMARY KEY);").unwrap();}
    let directory=core.paths.backups_dir.join(format!("fixture-schema-{schema}"));
    fs::create_dir(&directory).unwrap();
    old.execute("VACUUM INTO ?1",[directory.join("workbench.sqlite").to_string_lossy().as_ref()]).unwrap();
    (source,json!({"path":directory}))
}
fn note(core:&Core)->Value {core.call("notes.save",json!({"title":"Current","content":"Keep current $x=5$"})).unwrap()["note"].clone()}
fn unchanged(core:&Core,before:&std::collections::BTreeMap<String,Vec<String>>,note:&Value,bytes:&[u8]) {
    assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),*before);
    assert_eq!(fs::read(core.paths.notes().join(format!("{}.md",text(note,"id")))).unwrap(),bytes);
    assert_eq!(core.db.lock().unwrap().query_row("PRAGMA user_version",[],|row|row.get::<_,i64>(0)).unwrap(),SCHEMA_VERSION);
}
fn stage_count(core:&Core)->usize {fs::read_dir(&core.paths.cache_dir).unwrap().filter_map(Result::ok).filter(|entry|entry.file_name().to_string_lossy().starts_with("restore-stage-")).count()}

#[test]
fn frozen_old_backups_migrate_in_copy_preserve_source_and_reopen_all_original_rows() {
    for schema in [2,3,4] {
        let (temp,core)=crate::test_support::core();note(&core);
        let (_source,backup)=old_backup(&core,schema,false);
        let source_path=PathBuf::from(text(&backup,"path")).join("workbench.sqlite");
        let source_bytes=fs::read(&source_path).unwrap();
        let old=Connection::open(&source_path).unwrap();
        let expected=crate::agent_data_compatibility_tests::legacy_rows(&old);drop(old);
        let result=restore(&core,&backup).unwrap();
        assert_eq!(result["databaseRestored"],true);assert_eq!(result["sourceSchemaVersion"],schema);assert_eq!(result["schemaVersion"],SCHEMA_VERSION);
        assert_eq!(result["markdown"]["status"],"saved");
        assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),expected);
        assert_eq!(fs::read(&source_path).unwrap(),source_bytes);
        assert!(PathBuf::from(text(&result,"beforeRestoreBackup")).join("workbench.sqlite").is_file());
        assert_eq!(stage_count(&core),0);
        let markdown=fs::read(core.paths.notes().join("note-old.md")).unwrap();
        drop(core);let reopened=Core::open(temp.path()).unwrap();
        assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&reopened.db.lock().unwrap()),expected);
        assert_eq!(fs::read(reopened.paths.notes().join("note-old.md")).unwrap(),markdown);
        assert_eq!(fs::read(source_path).unwrap(),source_bytes);
    }
}

#[test]
fn current_restore_rejects_incomplete_source_before_migration_or_destination_backup() {
    for damage in [
        "DROP TABLE local_capture_blobs",
        "DROP TABLE local_capture_versions",
        "DROP TABLE local_capture_summary_pending",
        "DROP TABLE local_capture_previews",
        "DROP TABLE library_record_tags",
        "ALTER TABLE local_capture_blobs ADD COLUMN unexpected TEXT",
    ] {
        let (_temp, core) = crate::test_support::core();
        let backup = core.call("backup", json!({})).unwrap();
        let path = PathBuf::from(text(&backup, "path")).join("workbench.sqlite");
        let source = Connection::open(&path).unwrap();
        source.execute_batch(damage).unwrap();
        assert_eq!(source.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
        assert_eq!(source.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 8);
        drop(source);
        let original = fs::read(&path).unwrap();
        let current = note(&core);
        let rows = crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap());
        let bytes = fs::read(core.paths.notes().join(format!("{}.md", text(&current, "id")))).unwrap();
        let count = fs::read_dir(&core.paths.backups_dir).unwrap().count();
        let error = restore(&core, &backup).unwrap_err();
        assert!(error.contains("备份结构不完整或定义不符"), "{damage}: {error}");
        unchanged(&core, &rows, &current, &bytes);
        assert_eq!(fs::read(&path).unwrap(), original, "{damage}");
        assert_eq!(fs::read_dir(&core.paths.backups_dir).unwrap().count(), count);
        assert_eq!(stage_count(&core), 0);
    }
}

#[test]
fn restore_accepts_intact_current_and_migrates_seven_without_changing_source() {
    for version in [7, 8] {
        let (temp, core) = crate::test_support::core();
        let saved = note(&core);
        let (core, backup) = if version == 7 {
            core.db.lock().unwrap().execute_batch("
                DROP TABLE local_capture_summary_pending;
                DROP TABLE local_capture_versions;
                DROP TABLE local_capture_blobs;
                DROP TABLE local_capture_previews;
                PRAGMA user_version=7;
            ").unwrap();
            drop(core);
            let upgraded = Core::open(temp.path()).unwrap();
            let backups = upgraded.call("backup.list", json!({})).unwrap();
            assert_eq!(backups["items"].as_array().unwrap().len(), 1);
            (upgraded, backups["items"][0].clone())
        } else {
            let backup = core.call("backup", json!({})).unwrap();
            (core, backup)
        };
        let path = PathBuf::from(text(&backup, "path")).join("workbench.sqlite");
        let original = fs::read(&path).unwrap();
        core.call("notes.save", json!({"id":"after-backup","content":"Later"})).unwrap();
        let result = restore(&core, &backup).unwrap();
        assert_eq!(result["sourceSchemaVersion"], version);
        assert_eq!(result["schemaVersion"], SCHEMA_VERSION);
        assert_eq!(result["databaseRestored"], true);
        assert_eq!(stage_count(&core), 0);
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        let db = reopened.db.lock().unwrap();
        assert!(crate::schema_complete(&db).unwrap());
        assert_eq!(db.query_row("SELECT count(*) FROM notes WHERE id='after-backup'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(db.query_row("SELECT content FROM notes WHERE id=?1", [text(&saved, "id")], |r| r.get::<_, String>(0)).unwrap(), "Keep current $x=5$");
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}

#[test]
fn migration_conflict_leaves_current_database_markdown_and_original_backup_unchanged() {
    let (_temp,core)=crate::test_support::core();let current=note(&core);
    let before=crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap());
    let bytes=fs::read(core.paths.notes().join(format!("{}.md",text(&current,"id")))).unwrap();
    let (_source,backup)=old_backup(&core,3,true);
    let source_path=PathBuf::from(text(&backup,"path")).join("workbench.sqlite");let source_bytes=fs::read(&source_path).unwrap();
    let backup_count=fs::read_dir(&core.paths.backups_dir).unwrap().count();
    assert!(restore(&core,&backup).is_err());
    unchanged(&core,&before,&current,&bytes);
    assert_eq!(fs::read(source_path).unwrap(),source_bytes);
    assert_eq!(fs::read_dir(&core.paths.backups_dir).unwrap().count(),backup_count);
    assert_eq!(stage_count(&core),0);
}

#[test]
fn invalid_newer_and_unavailable_staging_backups_leave_current_bytes_unchanged() {
    let (_temp,mut core)=crate::test_support::core();let current=note(&core);
    let before=crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap());
    let bytes=fs::read(core.paths.notes().join(format!("{}.md",text(&current,"id")))).unwrap();
    let backup=core.call("backup",json!({})).unwrap();let path=PathBuf::from(text(&backup,"path")).join("workbench.sqlite");
    let source=Connection::open(&path).unwrap();source.pragma_update(None,"user_version",SCHEMA_VERSION+1).unwrap();drop(source);
    let newer=fs::read(&path).unwrap();assert!(restore(&core,&backup).is_err());unchanged(&core,&before,&current,&bytes);assert_eq!(fs::read(&path).unwrap(),newer);
    fs::write(&path,b"invalid original backup bytes").unwrap();assert!(restore(&core,&backup).is_err());unchanged(&core,&before,&current,&bytes);assert_eq!(fs::read(&path).unwrap(),b"invalid original backup bytes");
    let good=core.call("backup",json!({})).unwrap();let good_bytes=fs::read(PathBuf::from(text(&good,"path")).join("workbench.sqlite")).unwrap();
    let blocked=core.root.join("blocked-cache");fs::write(&blocked,b"existing user file").unwrap();core.paths.cache_dir=blocked.clone();
    assert!(restore(&core,&good).is_err());unchanged(&core,&before,&current,&bytes);
    assert_eq!(fs::read(blocked).unwrap(),b"existing user file");assert_eq!(fs::read(PathBuf::from(text(&good,"path")).join("workbench.sqlite")).unwrap(),good_bytes);
}

#[test]
fn bounded_install_copy_rolls_back_when_destination_is_locked() {
    let temp=tempfile::tempdir().unwrap();
    let source=Connection::open(temp.path().join("source.sqlite")).unwrap();source.execute_batch("CREATE TABLE marker(value TEXT); INSERT INTO marker VALUES('source');").unwrap();
    let path=temp.path().join("destination.sqlite");let mut destination=Connection::open(&path).unwrap();destination.execute_batch("CREATE TABLE marker(value TEXT); INSERT INTO marker VALUES('current');").unwrap();
    destination.busy_timeout(Duration::from_millis(10)).unwrap();
    let blocker=Connection::open(&path).unwrap();blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started=Instant::now();assert!(crate::backup_restore::copy_with_timeout(&source,&mut destination,Duration::from_millis(50)).is_err());assert!(started.elapsed()<Duration::from_secs(2));
    assert_eq!(destination.query_row("SELECT value FROM marker",[],|row|row.get::<_,String>(0)).unwrap(),"current");
    blocker.execute_batch("ROLLBACK").unwrap();
    crate::backup_restore::copy_with_timeout(&source,&mut destination,Duration::from_secs(1)).unwrap();
    assert_eq!(destination.query_row("SELECT value FROM marker",[],|row|row.get::<_,String>(0)).unwrap(),"source");
}

#[test]
fn task_history_backup_restore_preserves_result_project_and_cwd_then_reopens() {
    let (temp,core)=crate::test_support::core();
    let project=core.call("projects.save",json!({"name":"Task project","workingDirectory":core.root})).unwrap();
    let workspace=crate::workspace_id(&core.root);
    core.call("model.runs.begin",json!({"id":"restore-run","workspaceId":workspace,"origin":{"module":"projects","objectId":project["id"],"projectId":project["id"],"cwd":core.root},"purpose":"Summarize","request":{"prompt":"Original task","route":{"kind":"agent"},"contextRecord":{"failed":["missing paper"]}}})).unwrap();
    let run=core.call("model.runs.finish",json!({"id":"restore-run","workspaceId":workspace,"expectedRevision":1,"state":"completed","result":{"text":"Original saved answer","model":"test-model"}})).unwrap()["run"].clone();
    let before=crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap());let backup=core.call("backup",json!({})).unwrap();
    core.call("projects.save",json!({"id":project["id"],"expectedUpdatedAt":project["updatedAt"],"description":"Later progress"})).unwrap();
    let result=restore(&core,&backup).unwrap();assert_eq!(result["databaseRestored"],true);
    assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),before);drop(core);
    let reopened=Core::open(temp.path()).unwrap();assert_eq!(reopened.call("model.runs.get",json!({"id":"restore-run","workspaceId":workspace})).unwrap()["run"],run);
    assert_eq!(reopened.call("projects.get",json!({"id":project["id"]})).unwrap()["project"]["workingDirectory"],json!(temp.path()));
}

#[test]
fn old_backup_without_identity_restores_history_from_a_distinct_current_entry() {
    let temp=tempfile::tempdir().unwrap();let source=Core::open(temp.path().join("source")).unwrap();
    let source_identity=crate::workspace_id(&source.root);
    source.call("model.runs.begin",json!({"id":"old-identity-run","workspaceId":source_identity,"origin":{"module":"notes","cwd":source.root},"purpose":"Identity fixture","request":{"prompt":"Original request","route":{"kind":"agent"}}})).unwrap();
    let expected=source.call("model.runs.finish",json!({"id":"old-identity-run","workspaceId":source_identity,"expectedRevision":1,"state":"completed","result":{"text":"Original answer"},"inferenceStarted":false})).unwrap()["run"].clone();
    let target=Core::open(temp.path().join("target")).unwrap();let target_identity=crate::workspace_id(&target.root);assert_ne!(source_identity,target_identity);
    let backup=copied_backup(&source,&target);let manifest_path=Path::new(text(&backup,"path")).join("manifest.json");
    let mut manifest:Value=serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();manifest.as_object_mut().unwrap().remove("workspaceId");fs::write(&manifest_path,manifest.to_string()).unwrap();
    let mut registry=crate::WorkspaceRegistry::open(temp.path().join("bootstrap")).unwrap();registry.select(crate::workspace_descriptor(&target.paths)).unwrap();
    let bytes=fs::read(&manifest_path).unwrap();restore(&target,&backup).unwrap();
    registry.select(crate::workspace_descriptor(&target.paths)).unwrap();assert_eq!(registry.list()["items"].as_array().unwrap().len(),1);assert_eq!(registry.startup_root(false).unwrap(),target.root);
    assert_eq!(crate::workspace_id(&target.root),source_identity);assert_eq!(target.call("model.runs.get",json!({"id":"old-identity-run","workspaceId":crate::workspace_id(&target.root)})).unwrap()["run"],expected);
    assert!(target.call("model.runs.get",json!({"id":"old-identity-run","workspaceId":target_identity})).is_err());assert_eq!(fs::read(&manifest_path).unwrap(),bytes);
    drop(target);let reopened=Core::open(temp.path().join("target")).unwrap();assert_eq!(reopened.call("model.runs.get",json!({"id":"old-identity-run","workspaceId":crate::workspace_id(&reopened.root)})).unwrap()["run"],expected);
}

#[test]
fn missing_directory_manifest_recovers_the_unique_archive_identity_without_rewriting_requests() {
    let temp=tempfile::tempdir().unwrap();let source=Core::open(temp.path().join("source")).unwrap();let workspace=crate::workspace_id(&source.root);
    source.call("model.runs.begin",json!({"id":"copied-model","workspaceId":workspace,"origin":{"module":"notes","cwd":source.root},"purpose":"Copied history","request":{"prompt":"Preserved question","route":{"kind":"agent"}}})).unwrap();
    let expected=source.call("model.runs.finish",json!({"id":"copied-model","workspaceId":workspace,"expectedRevision":1,"state":"completed","result":{"text":"Preserved answer"},"inferenceStarted":false})).unwrap()["run"].clone();
    let copy=temp.path().join("copied");fs::create_dir(&copy).unwrap();source.db.lock().unwrap().execute("VACUUM INTO ?1",[copy.join("workbench.sqlite").to_string_lossy().as_ref()]).unwrap();
    assert_ne!(crate::workspace_id(&copy),workspace);assert_eq!(crate::inspect_workspace(&copy).unwrap()["id"],workspace);
    let mut registry=crate::WorkspaceRegistry::open(temp.path().join("bootstrap")).unwrap();registry.select(crate::inspect_workspace(&copy).unwrap()).unwrap();assert!(crate::workspaces::same_path(&registry.startup_root(false).unwrap(),&copy));
    assert!(!copy.join(".research-workbench.json").exists());let reopened=Core::open(&copy).unwrap();assert_eq!(crate::workspace_id(&copy),workspace);assert_eq!(reopened.call("model.runs.get",json!({"id":"copied-model","workspaceId":crate::workspace_id(&copy)})).unwrap()["run"],expected);
    drop(reopened);assert_eq!(crate::workspace_id(&copy),workspace);
}

#[test]
fn failed_identity_install_rolls_back_original_descriptor_bytes_and_absent_manifest() {
    let temp=tempfile::tempdir().unwrap();let paths=crate::CorePaths::defaults(temp.path());
    {let _guard=crate::workspaces::RestoreIdentity::prepare(&paths,"workspace-source").unwrap();assert_eq!(crate::workspace_id(temp.path()),"workspace-source");}
    assert!(!temp.path().join(".research-workbench.json").exists());
    let original=format!("{{\n  \"schemaVersion\": 1, \"id\": \"workspace-target\", \"paths\": {}\n}}\n",paths.describe());fs::write(temp.path().join(".research-workbench.json"),original.as_bytes()).unwrap();
    {let _guard=crate::workspaces::RestoreIdentity::prepare(&paths,"workspace-source").unwrap();}
    assert_eq!(fs::read(temp.path().join(".research-workbench.json")).unwrap(),original.as_bytes());
}

#[test]
fn changed_current_descriptor_shapes_fail_without_poisoning_the_database_lock() {
    for raw in ["[]","\"changed\"","{\"schemaVersion\":99}","{\"schemaVersion\":1,\"id\":\"invalid id\"}"] {
        let (_temp,core)=crate::test_support::core();let backup=core.call("backup",json!({})).unwrap();let before=every_sql_row(&core.db.lock().unwrap());
        let path=core.root.join(".research-workbench.json");fs::write(&path,raw.as_bytes()).unwrap();
        assert!(restore(&core,&backup).is_err());assert_eq!(fs::read(&path).unwrap(),raw.as_bytes());assert_eq!(every_sql_row(&core.db.lock().unwrap()),before);assert!(core.call("status",json!({})).is_ok());
    }
}

#[test]
fn markdown_failure_reports_restored_database_and_retryable_file_state() {
    let (temp,core)=crate::test_support::core();let original=note(&core);let backup=core.call("backup",json!({})).unwrap();
    core.call("notes.save",json!({"id":original["id"],"expectedUpdatedAt":original["updatedAt"],"title":"Changed","content":"Later content"})).unwrap();
    let path=core.paths.notes().join(format!("{}.md",text(&original,"id")));fs::remove_file(&path).unwrap();fs::create_dir(&path).unwrap();
    let restored=restore(&core,&backup).unwrap();assert_eq!(restored["databaseRestored"],true);assert_eq!(restored["markdown"]["status"],"pending");assert_eq!(restored["markdown"]["issues"][0]["status"],"failed");assert!(path.is_dir());
    assert_eq!(core.call("notes.get",json!({"id":original["id"]})).unwrap()["note"]["content"],original["content"]);
    assert_eq!(core.db.lock().unwrap().query_row("SELECT state FROM note_projections WHERE note_id=?1",[text(&original,"id")],|row|row.get::<_,String>(0)).unwrap(),"failed");
    fs::remove_dir(&path).unwrap();drop(core);let reopened=Core::open(temp.path()).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(),text(&original,"content"));assert_eq!(reopened.db.lock().unwrap().query_row("SELECT state FROM note_projections WHERE note_id=?1",[text(&original,"id")],|row|row.get::<_,String>(0)).unwrap(),"saved");
}

#[test]
fn incompatible_task_record_inside_valid_sqlite_is_rejected_before_replacing_current() {
    let (_temp,core)=crate::test_support::core();let current=note(&core);
    let before=crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap());
    let bytes=fs::read(core.paths.notes().join(format!("{}.md",text(&current,"id")))).unwrap();
    let backup=core.call("backup",json!({})).unwrap();let path=PathBuf::from(text(&backup,"path")).join("workbench.sqlite");
    let source=Connection::open(&path).unwrap();source.execute("INSERT INTO model_runs VALUES('invalid','workspace','notes','','','completed',1,'fingerprint','{\"version\":999}','start','update',NULL)",[]).unwrap();drop(source);
    let source_bytes=fs::read(&path).unwrap();assert!(restore(&core,&backup).is_err());unchanged(&core,&before,&current,&bytes);assert_eq!(fs::read(path).unwrap(),source_bytes);assert_eq!(stage_count(&core),0);
}

#[test]
fn active_instance_blocks_restore_but_unconfirmed_running_history_survives_restore_after_reopen() {
    let (temp,core)=crate::test_support::core();let current=note(&core);let workspace=crate::workspace_id(&core.root);
    core.call("model.runs.begin",json!({"id":"interrupted-restore","workspaceId":workspace,"origin":{"module":"notes"},"purpose":"Read","request":{"prompt":"Original request","route":{"kind":"agent"}}})).unwrap();
    let backup=core.call("backup",json!({})).unwrap();let current_rows=crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap());let bytes=fs::read(core.paths.notes().join(format!("{}.md",text(&current,"id")))).unwrap();
    assert!(restore(&core,&backup).unwrap_err().contains("仍有运行"));unchanged(&core,&current_rows,&current,&bytes);
    let source_bytes=fs::read(PathBuf::from(text(&backup,"path")).join("workbench.sqlite")).unwrap();drop(core);
    let reopened=Core::open(temp.path()).unwrap();let run=reopened.call("model.runs.get",json!({"id":"interrupted-restore","workspaceId":workspace})).unwrap()["run"].clone();assert_eq!(run["state"],"running");assert_eq!(run["active"],false);
    let restored=restore(&reopened,&backup).unwrap();assert_eq!(restored["databaseRestored"],true);assert_eq!(reopened.call("model.runs.get",json!({"id":"interrupted-restore","workspaceId":workspace})).unwrap()["run"],run);assert_eq!(fs::read(PathBuf::from(text(&backup,"path")).join("workbench.sqlite")).unwrap(),source_bytes);
}

fn complete_tree_bytes(root:&Path)->(crate::managed_files::TreeManifest,BTreeMap<String,Vec<u8>>) {
    let limits=crate::managed_files::TreeLimits{max_entries:100_000,max_depth:64,max_total_bytes:1024*1024*1024,max_file_bytes:256*1024*1024};
    let manifest=crate::managed_files::scan_tree(root,&limits).unwrap();
    let bytes=manifest.entries.iter().filter(|entry|entry.kind==crate::managed_files::EntryKind::File).map(|entry|{
        let path=if root.is_file(){root.to_path_buf()}else{root.join(crate::managed_files::safe_relative_path(&entry.relative_path).unwrap())};
        (entry.relative_path.clone(),fs::read(path).unwrap())
    }).collect();
    (manifest,bytes)
}

fn every_sql_row(db:&Connection)->BTreeMap<String,Vec<String>> {
    sql_rows(db,false)
}

fn rows_after_reopen_projection_check(db:&Connection)->BTreeMap<String,Vec<String>> {
    sql_rows(db,true)
}

fn sql_rows(db:&Connection,ignore_projection_check_time:bool)->BTreeMap<String,Vec<String>> {
    let mut statement=db.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name").unwrap();
    let names=statement.query_map([],|row|row.get::<_,String>(0)).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
    names.into_iter().map(|name|{
        // Core::open checks note files again and records the new check time.
        let query=if ignore_projection_check_time&&name=="note_projections" {"SELECT note_id,projected_hash,target_hash,state,data FROM note_projections".into()}else{format!("SELECT * FROM \"{}\"",name.replace('"',"\"\""))};
        let mut statement=db.prepare(&query).unwrap();let count=statement.column_count();
        let mut rows=statement.query_map([],|row|Ok(format!("{:?}",(0..count).map(|index|row.get::<_,rusqlite::types::Value>(index)).collect::<Result<Vec<_>,_>>()?))).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
        rows.sort();(name,rows)
    }).collect()
}

fn external_writer_can_start_and_roll_back(core:&Core) {
    let writer=Connection::open(core.paths.database()).unwrap();writer.busy_timeout(Duration::from_millis(50)).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE; UPDATE notes SET title=title; ROLLBACK;").unwrap();
    assert_eq!(core.db.lock().unwrap().query_row("PRAGMA main.locking_mode",[],|row|row.get::<_,String>(0)).unwrap(),"normal");
}

fn custom_vault_core(root:&Path,vault:&Path,workspace:Option<&str>)->Core {
    fs::create_dir_all(root).unwrap();let paths=crate::CorePaths::configured(root,&json!({"vaultDir":vault})).unwrap();
    crate::workspaces::atomic_json(&root.join(".research-workbench.json"),&json!({"schemaVersion":1,"id":workspace.unwrap_or("workspace-managed-storage-fixture"),"name":"Isolated managed storage fixture","paths":paths.describe()})).unwrap();
    Core::open(root).unwrap()
}

fn skill_package(root:&Path,name:&str,body:&str)->PathBuf {
    let source=root.join(name);fs::create_dir_all(source.join("empty")).unwrap();fs::create_dir_all(source.join("assets")).unwrap();
    fs::write(source.join("SKILL.md"),format!("---\r\nname: {name}\r\ndescription: Complete storage fixture\r\n---\r\n{body}\r\n")).unwrap();
    fs::write(source.join("assets/original.bin"),[0,255,7,0]).unwrap();source
}

fn skill_import(core:&Core,source:&Path,resolution:Value)->Value {
    let preview=core.call("skills.import.preview",json!({"sourceDir":source})).unwrap();
    core.call("skills.import.confirm",json!({"preview":preview["preview"],"previewFingerprint":preview["previewFingerprint"],"resolution":resolution,"confirmed":true})).unwrap()["skill"].clone()
}

fn project_import(core:&Core,project:&Value,source:&Path)->Value {
    let preview=core.call("projects.knowledge.import.preview",json!({"projectId":project["id"],"path":source})).unwrap()["preview"].clone();
    core.call("projects.knowledge.import.confirm",json!({"preview":preview,"confirmed":true})).unwrap()["file"].clone()
}

struct ManagedFixture {
    core:Core,
    skill:Value,
    project:Value,
    files:Vec<Value>,
    run:Value,
    sources:Vec<PathBuf>,
}

fn managed_fixture(root:&Path,vault:&Path,sources:&Path)->ManagedFixture {
    let core=custom_vault_core(root,vault,None);let workspace=crate::workspace_id(&core.root);
    let source=skill_package(sources,"storage-skill","Original complete version one.");
    let first=skill_import(&core,&source,json!({"kind":"create-copy"}));
    fs::write(source.join("SKILL.md"),"---\r\nname: storage-skill\r\ndescription: Complete version two\r\n---\r\nEdited instructions retain every original support file.\r\n").unwrap();
    let second=skill_import(&core,&source,json!({"kind":"replace-user","targetId":first["id"],"expectedRevision":first["revision"],"expectedTreeHash":first["treeHash"]}));
    let skill=core.call("skills.versions.restore",json!({"id":first["id"],"fromRevision":1,"expectedRevision":2,"expectedTreeHash":second["treeHash"],"confirmed":true})).unwrap()["skill"].clone();
    let project=core.call("projects.save",json!({"name":"Managed source fixture","question":"Keep complete historical files","workingDirectory":root})).unwrap();
    let document=sources.join("original-project.md");fs::write(&document,b"Original human project source\r\n$x=5$ MPa").unwrap();
    let file_one=project_import(&core,&project,&document);fs::write(&document,b"Second full human source\r\n$x=7$ MPa").unwrap();
    let file_two=project_import(&core,&project,&document);
    note(&core);
    core.call("model.runs.begin",json!({"id":"managed-storage-audit","workspaceId":workspace,"origin":{"module":"projects","objectId":project["id"],"projectId":project["id"],"cwd":root},"purpose":"Preserve original execution audit","request":{"prompt":"Synthetic saved request; no inference.","route":{"kind":"agent","agentKind":"codex"},"cwd":root,"cwdAudit":{"requestedCwd":root,"cwd":root,"cwdConfirmed":true,"cwdSource":"project"},"configurationSource":"existing-cli","contextRecord":{"sourceWorkspace":root}}})).unwrap();
    let run=core.call("model.runs.finish",json!({"id":"managed-storage-audit","workspaceId":workspace,"expectedRevision":1,"state":"completed","result":{"text":"Synthetic original saved answer; no inference.","cwdAudit":{"requestedCwd":root,"cwd":root,"cwdConfirmed":true,"cwdSource":"original-backend-result"}},"inferenceStarted":false})).unwrap()["run"].clone();
    ManagedFixture{core,skill,project,files:vec![file_one,file_two],run,sources:vec![source,document]}
}

fn copied_backup(source:&Core,target:&Core)->Value {
    let original=source.call("backup",json!({})).unwrap();let source=PathBuf::from(text(&original,"path"));
    let copied=target.paths.backups_dir.join("complete-source-backup");let (manifest,_)=complete_tree_bytes(&source);
    crate::managed_files::copy_tree_verified(&source,&copied,&manifest).unwrap();json!({"path":copied,"originalPath":source})
}

#[test]
fn production_backup_restore_keeps_distinct_skill_and_project_history_trees_and_original_audits() {
    let temp=tempfile::tempdir().unwrap();let source=managed_fixture(&temp.path().join("source"),&temp.path().join("source-vault"),&temp.path().join("human-sources"));
    let source_rows=every_sql_row(&source.core.db.lock().unwrap());let source_vault=complete_tree_bytes(&source.core.paths.vault_dir);
    let human_before=source.sources.iter().map(|path|complete_tree_bytes(path)).collect::<Vec<_>>();
    let workspace=crate::workspace_id(&source.core.root);
    let independent_identity=crate::workspace_id(&temp.path().join("target"));
    let target=custom_vault_core(&temp.path().join("target"),&temp.path().join("target-vault"),Some(&independent_identity));let current=note(&target);
    let target_identity=crate::workspace_id(&target.root);assert_ne!(target_identity,workspace);
    let current_rows=every_sql_row(&target.db.lock().unwrap());let current_vault=complete_tree_bytes(&target.paths.vault_dir);
    let backup=copied_backup(&source.core,&target);let original_backup=complete_tree_bytes(Path::new(text(&backup,"originalPath")));let copied_bytes=complete_tree_bytes(Path::new(text(&backup,"path")));
    let refs=crate::retained_managed_trees(&source.core.db.lock().unwrap()).unwrap();assert_eq!(refs.len(),5);
    let unique=refs.iter().map(|entry|entry.relative_root.clone()).collect::<std::collections::BTreeSet<_>>();assert_eq!(unique.len(),4);
    let manifest:Value=serde_json::from_slice(&fs::read(Path::new(text(&backup,"path")).join("manifest.json")).unwrap()).unwrap();assert_eq!(manifest["managedFiles"]["trees"],json!(refs));
    for reference in &refs {assert_eq!(complete_tree_bytes(&source.core.paths.vault_dir.join(&reference.relative_root)),complete_tree_bytes(&Path::new(text(&backup,"path")).join("managed").join(&reference.relative_root)));}
    let restored=restore(&target,&backup).unwrap();assert_eq!(restored["databaseRestored"],true);assert_eq!(restored["managedFiles"]["installed"],4);assert_eq!(restored["managedFiles"]["reused"],0);
    assert_eq!(restored["workspaceId"],workspace);assert_eq!(crate::workspace_id(&target.root),workspace);
    let before_manifest:Value=serde_json::from_slice(&fs::read(Path::new(text(&restored,"beforeRestoreBackup")).join("manifest.json")).unwrap()).unwrap();assert_eq!(before_manifest["workspaceId"],target_identity);
    assert_eq!(crate::retained_managed_trees(&target.db.lock().unwrap()).unwrap(),refs);
    for reference in &refs {assert_eq!(complete_tree_bytes(&target.paths.vault_dir.join(&reference.relative_root)),complete_tree_bytes(&source.core.paths.vault_dir.join(&reference.relative_root)));}
    assert_eq!(target.call("model.runs.get",json!({"id":source.run["id"],"workspaceId":workspace})).unwrap()["run"],source.run);
    let before_path=Path::new(text(&restored,"beforeRestoreBackup"));let before_db=Connection::open(before_path.join("workbench.sqlite")).unwrap();assert_eq!(every_sql_row(&before_db),current_rows);drop(before_db);
    assert_eq!(fs::read(before_path.join("notes").join(format!("{}.md",text(&current,"id")))).unwrap(),current_vault.1[&format!("notes/{}.md",text(&current,"id"))]);
    external_writer_can_start_and_roll_back(&target);assert_eq!(stage_count(&target),0);
    let target_root=target.root.clone();drop(target);let reopened=Core::open(&target_root).unwrap();assert_eq!(reopened.paths.vault_dir,temp.path().join("target-vault"));
    for revision in 1..=3 {assert!(reopened.call("skills.read",json!({"id":source.skill["id"],"revision":revision})).is_ok());}
    assert_eq!(reopened.call("skills.versions.list",json!({"id":source.skill["id"]})).unwrap()["items"].as_array().unwrap().len(),3);
    assert_eq!(reopened.call("projects.knowledge.list",json!({"projectId":source.project["id"]})).unwrap()["items"].as_array().unwrap().len(),1);
    assert_eq!(reopened.call("model.runs.get",json!({"id":source.run["id"],"workspaceId":workspace})).unwrap()["run"],source.run);
    assert_eq!(every_sql_row(&source.core.db.lock().unwrap()),source_rows);assert_eq!(complete_tree_bytes(&source.core.paths.vault_dir),source_vault);
    assert_eq!(complete_tree_bytes(Path::new(text(&backup,"originalPath"))),original_backup);assert_eq!(complete_tree_bytes(Path::new(text(&backup,"path"))),copied_bytes);
    for (path,before) in source.sources.iter().zip(human_before) {assert_eq!(complete_tree_bytes(path),before);}
}

#[test]
fn production_restore_failures_preserve_all_current_rows_and_bytes_and_release_external_writers() {
    for failure in ["missing-history","bad-hash","target-conflict","future-manifest","schema-manifest","missing-managed","future-managed","manifest-mismatch","install-copy-failure","missing-current","active-model"] {
        let temp=tempfile::tempdir().unwrap();let source=managed_fixture(&temp.path().join("source"),&temp.path().join("source-vault"),&temp.path().join("human-sources"));
        let workspace=crate::workspace_id(&source.core.root);let target=custom_vault_core(&temp.path().join("target"),&temp.path().join("target-vault"),Some(&workspace));note(&target);
        let backup=copied_backup(&source.core,&target);let directory=Path::new(text(&backup,"path"));let manifest_path=directory.join("manifest.json");
        let refs=crate::retained_managed_trees(&source.core.db.lock().unwrap()).unwrap();let last=refs.iter().rev().find(|entry|entry.relative_root!=refs[0].relative_root).unwrap();
        let file=last.manifest.entries.iter().find(|entry|entry.kind==crate::managed_files::EntryKind::File).unwrap();let relative=crate::managed_files::safe_relative_path(&file.relative_path).unwrap();
        match failure {
            "missing-history"=>fs::remove_file(directory.join("managed").join(&last.relative_root).join(&relative)).unwrap(),
            "bad-hash"=>fs::write(directory.join("managed").join(&last.relative_root).join(&relative),b"damaged original backup file").unwrap(),
            "target-conflict"=>{
                let conflict=target.paths.vault_dir.join(&last.relative_root);crate::managed_files::copy_tree_verified(&source.core.paths.vault_dir.join(&last.relative_root),&conflict,&last.manifest).unwrap();
                fs::write(conflict.join(&relative),b"Keep current conflict bytes").unwrap();
            },
            "install-copy-failure"=>fs::write(target.paths.vault_dir.join(".managed-staging"),b"Keep this user-owned blocking file").unwrap(),
            "missing-current"=>{
                let package=skill_package(&temp.path().join("target-human-source"),"current-skill","Keep current package");
                skill_import(&target,&package,json!({"kind":"create-copy"}));
                let current=crate::retained_managed_trees(&target.db.lock().unwrap()).unwrap();
                fs::remove_file(target.paths.vault_dir.join(&current[0].relative_root).join("SKILL.md")).unwrap();
            },
            "active-model"=>{
                target.call("model.runs.begin",json!({"id":"active-storage-fixture","workspaceId":workspace,"origin":{"module":"notes"},"purpose":"Fixture only","request":{"prompt":"No inference; verify active guard","route":{"kind":"agent"}}})).unwrap();
            },
            _=>{
                let mut manifest:Value=serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
                match failure {
                    "future-manifest"=>manifest["version"]=json!(99),
                    "schema-manifest"=>manifest["schemaVersion"]=json!(4),
                    "missing-managed"=>{manifest.as_object_mut().unwrap().remove("managedFiles");},
                    "future-managed"=>manifest["managedFiles"]["formatVersion"]=json!(99),
                    "manifest-mismatch"=>{manifest["managedFiles"]["trees"].as_array_mut().unwrap().pop();},
                    _=>unreachable!(),
                }
                fs::write(&manifest_path,serde_json::to_vec(&manifest).unwrap()).unwrap();
            },
        }
        let current_rows=every_sql_row(&target.db.lock().unwrap());let reopen_rows=rows_after_reopen_projection_check(&target.db.lock().unwrap());let current_files=complete_tree_bytes(&target.paths.vault_dir);let backup_files=complete_tree_bytes(directory);let original_files=complete_tree_bytes(Path::new(text(&backup,"originalPath")));
        let source_rows=every_sql_row(&source.core.db.lock().unwrap());let source_files=complete_tree_bytes(&source.core.paths.vault_dir);
        let error=restore(&target,&backup).unwrap_err();
        match failure {
            "missing-history"|"bad-hash"|"target-conflict"|"missing-current"=>assert_eq!(error,"文件包在读取后变化或缺失，当前版本已保留。","{failure}"),
            "future-manifest"|"schema-manifest"=>assert_eq!(error,"备份清单格式或数据库版本不一致，当前数据未修改。","{failure}"),
            "missing-managed"|"future-managed"=>assert_eq!(error,"备份受管文件清单较新或缺失，当前数据库未替换。","{failure}"),
            "manifest-mismatch"=>assert_eq!(error,"备份文件清单与数据库保留版本不同，当前数据库未替换。","{failure}"),
            "install-copy-failure"=>assert!(error.starts_with("核验受管绝对路径")||error.starts_with("创建包父目录"),"{failure}: {error}"),
            "active-model"=>assert!(error.contains("仍有运行中的任务"),"{failure}: {error}"),
            _=>unreachable!(),
        }
        assert_eq!(every_sql_row(&target.db.lock().unwrap()),current_rows,"{failure}");assert_eq!(complete_tree_bytes(&target.paths.vault_dir),current_files,"{failure}");
        assert_eq!(complete_tree_bytes(directory),backup_files,"{failure}");assert_eq!(complete_tree_bytes(Path::new(text(&backup,"originalPath"))),original_files,"{failure}");
        assert_eq!(stage_count(&target),0,"{failure}");external_writer_can_start_and_roll_back(&target);
        assert_eq!(every_sql_row(&target.db.lock().unwrap()),current_rows,"{failure}");
        assert_eq!(every_sql_row(&source.core.db.lock().unwrap()),source_rows,"{failure}");assert_eq!(complete_tree_bytes(&source.core.paths.vault_dir),source_files,"{failure}");
        let root=target.root.clone();drop(target);let reopened=Core::open(root).unwrap();assert_eq!(rows_after_reopen_projection_check(&reopened.db.lock().unwrap()),reopen_rows,"{failure}");assert_eq!(complete_tree_bytes(&reopened.paths.vault_dir),current_files,"{failure}");
    }
}

#[test]
fn custom_vault_migration_copies_every_managed_version_and_keeps_external_sources_and_execution_audits() {
    let temp=tempfile::tempdir().unwrap();let source=managed_fixture(&temp.path().join("source"),&temp.path().join("source-vault"),&temp.path().join("human-sources"));
    let source_rows=every_sql_row(&source.core.db.lock().unwrap());let source_vault=complete_tree_bytes(&source.core.paths.vault_dir);let human=source.sources.iter().map(|path|complete_tree_bytes(path)).collect::<Vec<_>>();
    let target=temp.path().join("migrated");let vault=temp.path().join("migrated-custom-vault");let args=json!({"path":target,"paths":{"vaultDir":vault}});
    let preview=source.core.call("workspaces.migration.preview",args.clone()).unwrap();assert!(!target.exists());assert!(!vault.exists());
    let (receipt,guard)=source.core.prepare_workspace_migration(&json!({"path":target,"paths":{"vaultDir":vault},"previewToken":preview["token"],"confirmed":true,"sourceWorkspaceId":crate::workspace_id(&source.core.root)})).unwrap();
    let writer=Connection::open(source.core.paths.database()).unwrap();writer.busy_timeout(Duration::from_millis(20)).unwrap();assert!(writer.execute_batch("BEGIN IMMEDIATE").is_err());drop(writer);
    let migrated=Core::open(&target).unwrap();assert_eq!(migrated.paths.vault_dir,vault);assert_eq!(crate::workspace_id(&migrated.root),crate::workspace_id(&source.core.root));
    let refs=crate::retained_managed_trees(&source.core.db.lock().unwrap()).unwrap();assert_eq!(crate::retained_managed_trees(&migrated.db.lock().unwrap()).unwrap(),refs);assert_eq!(complete_tree_bytes(&migrated.paths.vault_dir),source_vault);
    assert_eq!(migrated.call("model.runs.get",json!({"id":source.run["id"],"workspaceId":crate::workspace_id(&migrated.root)})).unwrap()["run"],source.run);
    for reference in &refs {assert_eq!(complete_tree_bytes(&migrated.paths.vault_dir.join(&reference.relative_root)),complete_tree_bytes(&source.core.paths.vault_dir.join(&reference.relative_root)));}
    for file in &source.files {assert!(migrated.paths.vault_dir.join(text(file,"relativeRoot")).is_dir());}
    let record:Value=serde_json::from_slice(&fs::read(Path::new(text(&receipt,"receiptPath"))).unwrap()).unwrap();assert_eq!(record["status"],"verified-copy-awaiting-switch");assert_eq!(record["managedFiles"]["trees"],json!(refs));
    drop(guard);external_writer_can_start_and_roll_back(&source.core);
    assert_eq!(every_sql_row(&source.core.db.lock().unwrap()),source_rows);assert_eq!(complete_tree_bytes(&source.core.paths.vault_dir),source_vault);
    for (path,before) in source.sources.iter().zip(human) {assert_eq!(complete_tree_bytes(path),before);}
    drop(migrated);let reopened=Core::open(&target).unwrap();assert_eq!(reopened.paths.vault_dir,vault);assert_eq!(reopened.call("model.runs.get",json!({"id":source.run["id"],"workspaceId":crate::workspace_id(&reopened.root)})).unwrap()["run"],source.run);
    assert_eq!(crate::retained_managed_trees(&reopened.db.lock().unwrap()).unwrap(),refs);
}

fn journal_activity_begin(core:&Core,id:&str) {
    core.call("model.runs.begin",json!({"id":id,"workspaceId":crate::workspace_id(&core.root),"origin":{"module":"journal-club"},"purpose":"Isolated activity guard","request":{"prompt":"Synthetic metadata only","route":{"kind":"agent"}}})).unwrap();
}

#[test]
fn journal_activity_active_and_unknown_block_cross_core_backup_restore_and_migration() {
    for unknown in [false,true] {
        let (temp,owner)=crate::test_support::core();let current=note(&owner);
        let backup=owner.call("backup",json!({})).unwrap();
        journal_activity_begin(&owner,"journal-storage-051");
        let owner=if unknown {
            let path=owner.paths.vault_dir.join("model-runs/activity").join(format!("{}.lock",crate::hash(b"journal-storage-051")));
            drop(owner);fs::remove_file(&path).unwrap();fs::create_dir(&path).unwrap();None
        } else {Some(owner)};
        let observer=Core::open(temp.path()).unwrap();
        let workspace=crate::workspace_id(&observer.root);
        let model=observer.call("model.runs.get",json!({"workspaceId":workspace,"id":"journal-storage-051"})).unwrap()["run"].clone();
        assert_eq!(model["state"],"running");
        if unknown {assert!(model["active"].is_null());assert!(model["activityError"].is_string());} else {assert_eq!(model["active"],true);}
        let before=every_sql_row(&observer.db.lock().unwrap());
        let bytes=fs::read(observer.paths.notes().join(format!("{}.md",text(&current,"id")))).unwrap();
        let backup_count=fs::read_dir(&observer.paths.backups_dir).unwrap().count();
        assert!(observer.call("backup",json!({})).is_err(),"unknown={unknown}");
        assert!(restore(&observer,&backup).is_err(),"unknown={unknown}");
        let destination=tempfile::tempdir().unwrap();let target=destination.path().join("migrated");
        assert!(observer.call("workspaces.migration.preview",json!({"path":target})).is_err(),"unknown={unknown}");
        assert!(observer.prepare_workspace_migration(&json!({"path":target,"confirmed":true})).is_err(),"unknown={unknown}");
        assert!(!target.exists());assert_eq!(every_sql_row(&observer.db.lock().unwrap()),before);
        assert_eq!(fs::read(observer.paths.notes().join(format!("{}.md",text(&current,"id")))).unwrap(),bytes);
        assert_eq!(fs::read_dir(&observer.paths.backups_dir).unwrap().count(),backup_count);assert_eq!(stage_count(&observer),0);
        drop(owner);
    }
}

#[test]
fn journal_activity_inactive_history_keeps_original_bytes_through_backup_restore_and_migration() {
    let (temp,owner)=crate::test_support::core();let current=note(&owner);
    journal_activity_begin(&owner,"journal-interrupted-051");
    let original:String=owner.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='journal-interrupted-051'",[],|row|row.get(0)).unwrap();
    drop(owner);let observer=Core::open(temp.path()).unwrap();
    let model=observer.call("model.runs.get",json!({"workspaceId":crate::workspace_id(&observer.root),"id":"journal-interrupted-051"})).unwrap()["run"].clone();
    assert_eq!(model["state"],"running");assert_eq!(model["active"],false);
    let backup=observer.call("backup",json!({})).unwrap();
    observer.call("notes.save",json!({"id":current["id"],"expectedUpdatedAt":current["updatedAt"],"title":"Later","content":"Temporary test edit"})).unwrap();
    assert_eq!(restore(&observer,&backup).unwrap()["databaseRestored"],true);
    assert_eq!(observer.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='journal-interrupted-051'",[],|row|row.get::<_,String>(0)).unwrap(),original);
    let destination=tempfile::tempdir().unwrap();let target=destination.path().join("migrated");
    let preview=observer.call("workspaces.migration.preview",json!({"path":target})).unwrap();
    let (_receipt,guard)=observer.prepare_workspace_migration(&json!({"path":target,"previewToken":preview["token"],"confirmed":true})).unwrap();
    let migrated=Core::open(&target).unwrap();
    assert_eq!(migrated.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='journal-interrupted-051'",[],|row|row.get::<_,String>(0)).unwrap(),original);
    assert_eq!(migrated.call("model.runs.get",json!({"workspaceId":crate::workspace_id(&migrated.root),"id":"journal-interrupted-051"})).unwrap()["run"]["active"],false);
    drop(guard);drop(migrated);let reopened=Core::open(&target).unwrap();
    assert_eq!(reopened.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='journal-interrupted-051'",[],|row|row.get::<_,String>(0)).unwrap(),original);
}

#[test]
fn journal_activity_committed_before_destination_lock_prevents_restore_replacement() {
    use std::sync::{Arc,Mutex};
    let (temp,observer)=crate::test_support::core();let current=note(&observer);
    let backup=observer.call("backup",json!({})).unwrap();
    let source=Path::new(text(&backup,"path")).join("workbench.sqlite");let source_bytes=fs::read(&source).unwrap();
    let retained=Arc::new(Mutex::new(None::<Core>));let expected=Arc::new(Mutex::new(None::<BTreeMap<String,Vec<String>>>));
    let held=Arc::clone(&retained);let rows=Arc::clone(&expected);let root=temp.path().to_path_buf();
    crate::backup_restore::set_test_hook(move |phase| {
        if phase=="before_destination_lock" {
            let owner=Core::open(&root).unwrap();journal_activity_begin(&owner,"journal-race-051");
            *rows.lock().unwrap()=Some(every_sql_row(&owner.db.lock().unwrap()));
            *held.lock().unwrap()=Some(owner);
        }
    });
    let result=restore(&observer,&backup);
    crate::backup_restore::set_test_hook(|_|{});
    assert!(result.is_err());let owner=retained.lock().unwrap().take().unwrap();
    assert_eq!(every_sql_row(&observer.db.lock().unwrap()),expected.lock().unwrap().as_ref().unwrap().clone());
    assert_eq!(fs::read(&source).unwrap(),source_bytes);
    assert_eq!(fs::read_to_string(observer.paths.notes().join(format!("{}.md",text(&current,"id")))).unwrap(),text(&current,"content"));
    assert_eq!(stage_count(&observer),0);external_writer_can_start_and_roll_back(&observer);
    assert_eq!(owner.call("model.runs.get",json!({"workspaceId":crate::workspace_id(&owner.root),"id":"journal-race-051"})).unwrap()["run"]["active"],true);
}
