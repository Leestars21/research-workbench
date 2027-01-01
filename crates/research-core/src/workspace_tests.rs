use super::*;
use crate::workspaces::atomic_json;

const WORKSPACE_MANIFEST: &str = ".research-workbench.json";

fn legacy(root:&Path) {
    fs::create_dir_all(root.join("data/runtime")).unwrap();
    fs::create_dir_all(root.join("data/config")).unwrap();
    fs::create_dir_all(root.join("data/automation")).unwrap();
    fs::create_dir_all(root.join("reports/automation_runs")).unwrap();
    fs::write(root.join("data/automation/run_uq_automation.py"),"# fixture: never executed\nraise RuntimeError('must not execute')\n").unwrap();
    fs::write(root.join("data/config/current_research_profile.json"),json!({"schema_version":1,"thesis_title":"Fixture research","classification":{"weights":{"keyword":0.2,"reading_value":0.2,"research_fit":0.6},"minimum_core_fit":7},"fixture_secret":"remove from derived config"}).to_string()).unwrap();
    fs::write(root.join("data/config/uq_query_groups.json"),json!({"schema_version":2,"groups":[{"id":"fixture","terms":["composite calibration"]}]}).to_string()).unwrap();
    fs::write(root.join("data/config/priority_journals.json"),json!({"schema_version":1,"high":["Fixture Journal"]}).to_string()).unwrap();
    fs::write(root.join("reports/automation_runs/old.md"),"# Historical report\n\nOriginal 21.5 MPa\n").unwrap();
    let db=Connection::open(root.join("data/runtime/literature_registry.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE papers(paper_id TEXT PRIMARY KEY); CREATE TABLE screening_runs(run_id TEXT PRIMARY KEY,run_date TEXT,lookback_days INTEGER,report_path TEXT,created_at TEXT); CREATE TABLE source_attempts(status TEXT); CREATE TABLE user_decisions(user_label TEXT); CREATE TABLE screening_results(id TEXT); INSERT INTO papers VALUES('original'); INSERT INTO screening_runs VALUES('old-run','2026-11-17',365,'reports/automation_runs/old.md','2026-11-17'); INSERT INTO user_decisions VALUES('skip');").unwrap();
}

#[test]
fn custom_directories_are_used_for_database_notes_reports_backup_and_restart() {
    let temp=tempfile::tempdir().unwrap();
    let root=temp.path().join("workbench");
    let database=temp.path().join("database");
    let vault=temp.path().join("notes-vault");
    let reports=temp.path().join("reports");
    let backups=temp.path().join("backups");
    let cache=temp.path().join("parse-cache");
    let created=create_workspace(&json!({"path":root,"name":"Research project","defaultResearchTopic":"Original topic","paths":{"databaseDir":database,"vaultDir":vault,"reportsDir":reports,"backupsDir":backups,"cacheDir":cache}})).unwrap();
    let core=Core::open(&root).unwrap();
    assert_eq!(core.call("settings.get",json!({})).unwrap()["researchTopic"],"Original topic");
    core.call("settings.set",json!({"key":"researchTopic","value":"Edited topic"})).unwrap();
    let note=core.call("notes.save",json!({"title":"Real directory test","content":"Original $x=5$ MPa"})).unwrap();
    assert!(PathBuf::from(text(&note["note"],"path")).starts_with(&vault));
    assert!(database.join("workbench.sqlite").is_file());
    assert!(!root.join("workbench.sqlite").exists());
    core.call("evidence.save",json!({"paperId":"p1","field":"x","value":"5 MPa","quote":"Original x=5 MPa"})).unwrap();
    let export=core.call("evidence.export",json!({"format":"json"})).unwrap();
    assert!(PathBuf::from(text(&export,"path")).starts_with(&reports));
    let backup=core.call("backup",json!({})).unwrap();
    assert!(PathBuf::from(text(&backup,"path")).starts_with(&backups));
    assert!(core.paths().cache_dir==cache);
    drop(core);
    let reopened=Core::open(&root).unwrap();
    assert_eq!(reopened.call("settings.get",json!({})).unwrap()["researchTopic"],"Edited topic");
    assert_eq!(reopened.call("notes.list",json!({})).unwrap()["items"][0]["content"],"Original $x=5$ MPa");
    assert_eq!(workspace_descriptor(&reopened.paths())["name"],"Research project");
    let inspected=inspect_workspace(&root).unwrap();
    assert_eq!(inspected["openAllowed"],true);
    assert_eq!(inspected["id"],created["id"]);
}

#[test]
fn legacy_source_cannot_be_opened_or_used_as_a_writable_path() {
    let temp=tempfile::tempdir().unwrap();
    let source=temp.path().join("legacy");
    legacy(&source);
    let before=hash(&fs::read(source.join("data/runtime/literature_registry.sqlite")).unwrap());
    assert!(Core::open(&source).is_err());
    assert!(create_workspace(&json!({"path":source})).is_err());
    assert!(create_workspace(&json!({"path":temp.path().join("new"),"paths":{"vaultDir":source.join("notes")}})).is_err());
    assert_eq!(inspect_workspace(&source).unwrap()["readOnlyConnectionRequired"],true);
    assert!(!source.join("workbench.sqlite").exists());
    assert!(!source.join("vault").exists());
    assert_eq!(hash(&fs::read(source.join("data/runtime/literature_registry.sqlite")).unwrap()),before);
}

#[test]
#[cfg(windows)]
fn legacy_junctions_and_uncreated_descendants_are_rejected_before_workspace_writes() {
    let temp=tempfile::tempdir().unwrap();let source=temp.path().join("legacy");legacy(&source);
    let real=source.join("reports/deep");fs::create_dir_all(&real).unwrap();
    let alias=temp.path().join("linked-reports");
    let created=std::process::Command::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
        .args(["-NoProfile","-NonInteractive","-Command","$ErrorActionPreference = 'Stop'; New-Item -ItemType Junction -Path $env:RWB_TEST_JUNCTION -Value $env:RWB_TEST_JUNCTION_TARGET | Out-Null"])
        .env("RWB_TEST_JUNCTION",&alias).env("RWB_TEST_JUNCTION_TARGET",&real).output().unwrap();
    assert!(created.status.success(),"Junction fixture failed: {}",String::from_utf8_lossy(&created.stderr));
    let before=hash(&fs::read(source.join("data/runtime/literature_registry.sqlite")).unwrap());
    assert!(Core::open(&alias).is_err());
    let missing=alias.join("uncreated/nested");
    assert!(Core::open(&missing).is_err());
    assert!(create_workspace(&json!({"path":missing})).is_err());
    for key in ["databaseDir","vaultDir","reportsDir","cacheDir","backupsDir"] {
        let root=temp.path().join(format!("app-{key}"));let mut paths=json!({});paths[key]=json!(missing);
        assert!(create_workspace(&json!({"path":root,"paths":paths})).is_err());
        assert!(!root.exists());
    }
    let app=temp.path().join("manifest-app");create_workspace(&json!({"path":app})).unwrap();
    let manifest=app.join(".research-workbench.json");let mut stored:Value=serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    stored["paths"]["logsDir"]=json!(missing);fs::write(&manifest,stored.to_string()).unwrap();
    assert!(Core::open(&app).is_err());
    assert!(!real.join("workbench.sqlite").exists());assert!(!real.join("uncreated").exists());assert!(!real.join("vault").exists());
    assert_eq!(hash(&fs::read(source.join("data/runtime/literature_registry.sqlite")).unwrap()),before);
}

#[test]
fn legacy_connection_reads_reports_imports_paused_configuration_and_never_executes_source() {
    let temp=tempfile::tempdir().unwrap();
    let source=temp.path().join("legacy");legacy(&source);
    let before=hash(&fs::read(source.join("data/runtime/literature_registry.sqlite")).unwrap());
    let core=Core::open(temp.path().join("app")).unwrap();
    let inspection=core.call("automation.workspace.inspect",json!({"path":source})).unwrap();
    assert_eq!(inspection["database"]["counts"]["papers"],1);
    assert_eq!(inspection["compatibility"]["readAllowed"],true);
    assert_eq!(inspection["compatibility"]["adoptAllowed"],false);
    let connected=core.call("automation.workspace.connect",json!({"path":source})).unwrap();
    let history=core.call("automation.workspace.history",json!({"connectionId":connected["id"]})).unwrap();
    assert_eq!(history["items"][0]["id"],"old-run");
    let report=core.call("automation.workspace.report",json!({"connectionId":connected["id"],"runId":"old-run"})).unwrap();
    assert!(text(&report,"content").contains("21.5 MPa"));
    assert!(core.call("automation.workspace.report",json!({"connectionId":connected["id"]})).is_err());
    let request=json!({"path":source,"expectedFingerprint":inspection["fingerprint"]});
    let imported=core.call("automation.workspace.import",request.clone()).unwrap();
    core.call("automation.workspace.import",request).unwrap();
    assert_eq!(core.call("tasks.list",json!({})).unwrap()["items"].as_array().unwrap().len(),1);
    assert_eq!(imported["tasks"][0]["status"],"paused");
    let task_id=text(&imported["tasks"][0],"id");
    assert!(core.call("tasks.resume",json!({"id":task_id})).is_err());
    core.db.lock().unwrap().execute("UPDATE tasks SET status='ready' WHERE id=?1",[task_id]).unwrap();
    assert!(core.call("tasks.run",json!({"taskId":task_id})).unwrap_err().contains("不能用通用检索器"));
    assert!(core.call("automation.workspace.adopt",json!({"connectionId":connected["id"],"confirmed":true,"expectedFingerprint":inspection["fingerprint"]})).is_err());
    let config=fs::read_to_string(PathBuf::from(text(&imported["connection"],"configurationPath")).join("current_research_profile.json")).unwrap();
    assert!(!config.contains("fixture_secret"));
    assert_eq!(hash(&fs::read(source.join("data/runtime/literature_registry.sqlite")).unwrap()),before);
    assert!(!source.join("vault").exists());
}

#[test]
fn legacy_report_cannot_escape_source_and_changed_configuration_requires_reinspection() {
    let temp=tempfile::tempdir().unwrap();let source=temp.path().join("legacy");legacy(&source);
    let outside=temp.path().join("outside.md");fs::write(&outside,"must not read").unwrap();
    Connection::open(source.join("data/runtime/literature_registry.sqlite")).unwrap().execute("UPDATE screening_runs SET report_path=?1",[outside.to_string_lossy().as_ref()]).unwrap();
    let core=Core::open(temp.path().join("app")).unwrap();
    let inspected=core.call("automation.workspace.inspect",json!({"path":source})).unwrap();
    let connected=core.call("automation.workspace.connect",json!({"path":source})).unwrap();
    assert!(core.call("automation.workspace.report",json!({"connectionId":connected["id"],"runId":"old-run"})).is_err());
    fs::write(source.join("data/config/uq_query_groups.json"),json!({"schema_version":2,"groups":[],"changed":true}).to_string()).unwrap();
    assert!(core.call("automation.workspace.import",json!({"path":source,"expectedFingerprint":inspected["fingerprint"]})).is_err());
    assert_eq!(core.call("automation.workspace.validate",json!({"connectionId":connected["id"]})).unwrap()["sourceUnchanged"],false);
}

#[test]
fn workspace_registry_restores_selection_without_replacing_existing_data() {
    let temp=tempfile::tempdir().unwrap();let root=temp.path().join("one");
    create_workspace(&json!({"path":root,"name":"One"})).unwrap();
    let core=Core::open(&root).unwrap();core.call("notes.save",json!({"title":"Before selection","content":"Keep this"})).unwrap();
    let descriptor=workspace_descriptor(&core.paths());
    let bootstrap=temp.path().join("bootstrap");
    let mut registry=WorkspaceRegistry::open(bootstrap.clone()).unwrap();registry.select(descriptor.clone()).unwrap();registry.select(descriptor).unwrap();drop(registry);
    let reopened=WorkspaceRegistry::open(bootstrap).unwrap();
    assert_eq!(reopened.selected().unwrap(),root);
    assert_eq!(reopened.list()["items"].as_array().unwrap().len(),1);
    assert_eq!(core.call("notes.list",json!({})).unwrap()["items"][0]["content"],"Keep this");
    assert!(create_workspace(&json!({"path":root})).is_err());
}

#[test]
fn a_migrated_manifest_preserves_workspace_identity_and_original_note_content() {
    let temp=tempfile::tempdir().unwrap();let before=temp.path().join("before");let after=temp.path().join("after");
    create_workspace(&json!({"path":before,"name":"Original workspace"})).unwrap();
    let original=workspace_id(&before);
    let core=Core::open(&before).unwrap();
    let note=core.call("notes.save",json!({"title":"Human note","content":"Keep $x=2$ and the original wording"})).unwrap();
    drop(core);
    fs::rename(&before,&after).unwrap();
    let mut manifest:Value=serde_json::from_slice(&fs::read(after.join(WORKSPACE_MANIFEST)).unwrap()).unwrap();
    manifest["path"]=json!(after);manifest["paths"]=CorePaths::defaults(&after).describe();
    atomic_json(&after.join(WORKSPACE_MANIFEST),&manifest).unwrap();
    assert_eq!(workspace_id(&after),original);
    assert_eq!(inspect_workspace(&after).unwrap()["id"],original);
    let reopened=Core::open(&after).unwrap();
    assert_eq!(reopened.call("workspaces.current",json!({})).unwrap()["id"],original);
    assert_eq!(reopened.call("notes.get",json!({"id":note["note"]["id"]})).unwrap()["note"]["content"],"Keep $x=2$ and the original wording");
}

#[test]
fn invalid_manifest_identity_is_rejected_before_creating_a_database() {
    let temp=tempfile::tempdir().unwrap();let root=temp.path().join("workspace");
    create_workspace(&json!({"path":root,"name":"Existing"})).unwrap();
    let mut value:Value=serde_json::from_slice(&fs::read(root.join(WORKSPACE_MANIFEST)).unwrap()).unwrap();
    value["id"]=json!("../another-workspace");atomic_json(&root.join(WORKSPACE_MANIFEST),&value).unwrap();
    assert!(Core::open(&root).err().unwrap().contains("标识无效"));
    assert!(!root.join("workbench.sqlite").exists());
}

#[test]
fn development_defaults_are_external_and_explicit_test_roots_remain_exact() {
    let bootstrap=crate::development_default_root().unwrap();
    assert_eq!(bootstrap,dirs::data_local_dir().unwrap().join("ResearchWorkbenchDev"));
    assert_eq!(crate::default_workspace_root(&bootstrap),bootstrap.join("workspaces/default"));
    let temp=tempfile::tempdir().unwrap();
    assert_eq!(crate::default_workspace_root(temp.path()),temp.path());
}

#[test]
fn formal_app_subdirectories_and_custom_data_locations_are_rejected() {
    let formal=dirs::data_local_dir().unwrap().join("ResearchWorkbench");
    let destination=formal.join("workspaces/development-must-not-be-created");
    assert!(Core::open(&destination).err().unwrap().contains("未打开或迁移正式应用数据"));
    let temp=tempfile::tempdir().unwrap();let root=temp.path().join("new");
    assert!(create_workspace(&json!({"path":root,"paths":{"databaseDir":destination}})).err().unwrap().contains("未打开或迁移正式应用数据"));
    assert!(!root.exists());
}

#[test]
fn cli_workspace_inspection_is_read_only_scoped_and_does_not_claim_a_switch() {
    let temp=tempfile::tempdir().unwrap();let root=temp.path().join("isolated");let core=Core::open(&root).unwrap();
    let current=core.call("workspaces.current",json!({})).unwrap();
    assert_eq!(current["id"],workspace_id(&root));
    assert_eq!(workspace_id(&root),workspace_id(&root.canonicalize().unwrap()));
    let list=core.call("workspaces.list",json!({})).unwrap();
    assert_eq!(list["registryScope"],"current-core-root");
    assert_eq!(list["readOnly"],true);
    assert!(!root.join("workspaces.json").exists());
    assert!(core.call("workspaces.open",json!({"path":root})).is_err());
    assert!(core.call("workspaces.create",json!({"path":temp.path().join("new")})).is_err());
    assert!(!temp.path().join("new").exists());
}

fn minimal_pdf(text:&str) -> Vec<u8> {
    let stream=format!("BT /F1 12 Tf 20 150 Td ({text}) Tj ET");
    let objects=["<< /Type /Catalog /Pages 2 0 R >>".to_string(),"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),format!("<< /Length {} >>\nstream\n{stream}\nendstream",stream.len()),"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string()];
    let mut pdf="%PDF-1.4\n".to_string();let mut offsets=Vec::new();
    for (index,object) in objects.iter().enumerate(){offsets.push(pdf.len());pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n",index+1));}
    let xref=pdf.len();pdf.push_str("xref\n0 6\n0000000000 65535 f \n");
    for offset in offsets{pdf.push_str(&format!("{offset:010} 00000 n \n"));}
    pdf.push_str(&format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"));pdf.into_bytes()
}

#[test]
fn different_same_named_pdfs_use_content_identity_and_keep_legacy_annotations() {
    let temp=tempfile::tempdir().unwrap();let core=Core::open(temp.path().join("app")).unwrap();
    for dir in ["a","b","c"]{fs::create_dir_all(temp.path().join(dir)).unwrap();}
    let a=temp.path().join("a/paper.pdf");let b=temp.path().join("b/paper.pdf");let duplicate=temp.path().join("c/renamed.pdf");
    fs::write(&a,minimal_pdf("Source A 5 MPa")).unwrap();fs::write(&b,minimal_pdf("Source B 9 MPa")).unwrap();fs::copy(&a,&duplicate).unwrap();
    let legacy=core.save_paper(json!({"title":"paper","source":"local-pdf","pdfPath":a})).unwrap();
    let legacy_annotation=core.call("reader.annotation.save",json!({"paperId":legacy["id"],"page":1,"text":"Legacy ambiguous annotation"})).unwrap();
    let first=core.call("reader.load",json!({"path":a})).unwrap();let second=core.call("reader.load",json!({"path":b})).unwrap();
    assert_ne!(first["paperId"],second["paperId"]);assert!(text(&first,"paperId").starts_with("local-pdf-"));
    let annotation=core.call("reader.annotation.save",json!({"paperId":first["paperId"],"page":1,"text":"Source A 5 MPa"})).unwrap();
    let repeated=core.call("reader.load",json!({"path":duplicate})).unwrap();assert_eq!(repeated["paperId"],first["paperId"]);
    assert_eq!(core.call("reader.annotation.list",json!({"paperId":first["paperId"]})).unwrap()["items"][0]["id"],annotation["id"]);
    assert_eq!(core.paper(text(&legacy,"id")).unwrap(),legacy);
    assert_eq!(core.call("reader.annotation.list",json!({"paperId":legacy["id"]})).unwrap()["items"][0]["id"],legacy_annotation["id"]);
    let zotero=core.save_paper(json!({"key":"ZOTERO01","title":"Explicit Zotero fixture","source":"fixture"})).unwrap();
    assert!(core.call("reader.load",json!({"path":a,"paperId":zotero["id"]})).unwrap_err().contains("附件身份"));
    fs::write(&duplicate,minimal_pdf("Changed file content")).unwrap();
    assert!(core.call("reader.load",json!({"paperId":first["paperId"]})).unwrap_err().contains("旧版本"));
    assert_eq!(core.call("reader.annotation.list",json!({"paperId":first["paperId"]})).unwrap()["items"][0]["id"],annotation["id"]);
}

#[test]
fn independent_core_connections_bootstrap_and_write_concurrently_without_snapshot_upgrade_failures() {
    let temp=tempfile::tempdir().unwrap();let root=temp.path().join("shared-app");let barrier=std::sync::Arc::new(std::sync::Barrier::new(4));
    let workers=(0..4).map(|worker|{let root=root.clone();let ready=barrier.clone();std::thread::spawn(move||{
        ready.wait();let core=Core::open(&root)?;
        for index in 0..20 {
            core.save_paper(json!({"title":"Concurrent calibration","doi":"10.1234/shared","source":"fixture"}))?;
            core.call("notes.save",json!({"title":format!("Worker {worker} note {index}"),"content":"Original $x=5$ MPa"}))?;
            core.call("workspaces.current",json!({}))?;
        }
        Ok::<_,String>(())
    })}).collect::<Vec<_>>();
    for worker in workers{worker.join().unwrap().unwrap();}
    let reopened=Core::open(&root).unwrap();let status=reopened.call("status",json!({})).unwrap();
    assert_eq!(status["counts"]["papers"],1);assert_eq!(status["counts"]["notes"],80);
}
#[test]
fn legacy_connection_disconnect_restore_preserves_imported_fields_and_paused_tasks() {
    let temp=tempfile::tempdir().unwrap();
    let source=temp.path().join("legacy");legacy(&source);
    let original=hash(&fs::read(source.join("data/runtime/literature_registry.sqlite")).unwrap());
    let core=Core::open(temp.path().join("app")).unwrap();
    let checked=core.call("automation.workspace.inspect",json!({"path":source})).unwrap();
    let imported=core.call("automation.workspace.import",json!({"path":source,"expectedFingerprint":checked["fingerprint"]})).unwrap();
    let old=&imported["connection"];
    let reconnected=core.call("automation.workspace.connect",json!({"path":source})).unwrap();
    assert_eq!(reconnected["configurationPath"],old["configurationPath"]);
    assert_eq!(reconnected["importedAt"],old["importedAt"]);
    let disconnected=core.call("automation.workspace.disconnect",json!({"connectionId":old["id"]})).unwrap();
    assert!(!text(&disconnected,"disconnectedAt").is_empty());
    assert_eq!(core.call("automation.workspace.list",json!({})).unwrap()["items"].as_array().unwrap().len(),0);
    assert_eq!(core.call("automation.workspace.list",json!({"includeDisconnected":true})).unwrap()["items"].as_array().unwrap().len(),1);
    for op in ["automation.workspace.history","automation.workspace.report","automation.workspace.validate"] {
        assert!(core.call(op,json!({"connectionId":old["id"],"runId":"old-run"})).is_err());
    }
    assert_eq!(core.call("tasks.list",json!({})).unwrap()["items"][0]["status"],"paused");
    let restored=core.call("automation.workspace.restore",json!({"connectionId":old["id"]})).unwrap();
    assert_eq!(restored["id"],old["id"]);
    assert!(text(&restored,"disconnectedAt").is_empty());
    assert_eq!(restored["configurationPath"],old["configurationPath"]);
    assert_eq!(restored["importedAt"],old["importedAt"]);
    assert_eq!(core.call("automation.workspace.history",json!({"connectionId":old["id"]})).unwrap()["items"][0]["id"],"old-run");
    assert_eq!(hash(&fs::read(source.join("data/runtime/literature_registry.sqlite")).unwrap()),original);
}

#[test]
fn legacy_failed_restore_keeps_the_disconnected_record() {
    let temp=tempfile::tempdir().unwrap();
    let source=temp.path().join("legacy");legacy(&source);
    let core=Core::open(temp.path().join("app")).unwrap();
    let connection=core.call("automation.workspace.connect",json!({"path":source})).unwrap();
    let disconnected=core.call("automation.workspace.disconnect",json!({"connectionId":connection["id"]})).unwrap();
    // Missing databases are supported when configuration or reports remain readable.
    // Make the source itself unavailable to verify that a failed restore is atomic.
    fs::rename(&source,temp.path().join("unavailable-legacy-source")).unwrap();
    assert!(core.call("automation.workspace.restore",json!({"connectionId":connection["id"]})).is_err());
    let stored=core.call("automation.workspace.list",json!({"includeDisconnected":true})).unwrap();
    assert_eq!(stored["items"][0]["disconnectedAt"],disconnected["disconnectedAt"]);
    assert_eq!(stored["items"][0]["id"],connection["id"]);
}
