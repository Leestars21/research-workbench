use crate::{hash, text, Core};
use rusqlite::params;
use serde_json::{json, Value};
use std::{fs, sync::{Arc, Barrier}};

fn handoff_args(core:&Core,packet:Value)->Value {
    json!({"id":packet["id"],"workspaceId":crate::workspace_id(&core.root),"expectedRevision":packet["expectedRevision"],"inferenceFinished":true,"pending":{"formatVersion":1,"packet":packet,"queuedAt":"2026-12-04T08:00:00Z"}})
}

fn save_recovery_args(core: &Core, packet: Value) -> Value {
    let mut args = handoff_args(core, packet);
    args.as_object_mut().unwrap().remove("inferenceFinished");
    args["confirmed"] = json!(true);
    args["executionEndedConfirmed"] = json!(true);
    args
}

fn pending_path(core:&Core,run_id:&str)->std::path::PathBuf {
    core.paths.vault_dir.join("model-runs/pending").join(format!("{run_id}.json"))
}

fn pending_finish_args(core:&Core,run_id:&str)->Value {
    let mut packet=finish_args(core,run_id);
    packet["result"].as_object_mut().unwrap().remove("rawBackend");
    packet["result"]["conversation"].as_object_mut().unwrap().remove("credential");
    packet["result"]["evidenceReceipt"]=json!({"items":2,"linkedPages":0,"withoutPageLink":2,"abstractOnly":0,"evidenceCharacters":240,"readingBudget":{"scientificCharacters":100,"omittedCharacters":20,"providedReferences":["E1"],"omittedReferences":["E2"],"omittedPassageReferences":["E1"]}});
    packet
}

#[test]
fn durable_terminal_handoff_allows_exit_preserves_running_bytes_and_reopens_without_inference() {
    let (temp,core)=crate::test_support::core();
    let begin=begin_args(&core,"pending-exit");core.call("model.runs.begin",begin.clone()).unwrap();
    let original=core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='pending-exit'",[],|row|row.get::<_,String>(0)).unwrap();
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_task_finish BEFORE UPDATE ON model_runs BEGIN SELECT RAISE(ABORT,'injected finish failure'); END;").unwrap();
    let mut packet=pending_finish_args(&core,"pending-exit");packet["result"]["usage"]=json!({"smallFloat":0.000001});
    assert!(core.call("model.runs.finish",packet.clone()).is_err());assert!(core.busy().unwrap());
    let args=handoff_args(&core,packet.clone());
    let receipt=core.call("model.runs.finish.handoff",args.clone()).unwrap();
    assert_eq!(receipt["durable"],true);assert_eq!(receipt["active"],false);assert_eq!(receipt["inferenceFinished"],true);assert!(!core.busy().unwrap());
    assert_eq!(serde_json::from_str::<Value>(text(&receipt,"canonicalPacket")).unwrap(),packet);
    assert_eq!(receipt["pendingFingerprint"],hash(text(&receipt,"canonicalPacket").as_bytes()));
    let bytes=fs::read(pending_path(&core,"pending-exit")).unwrap();
    assert_eq!(core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='pending-exit'",[],|row|row.get::<_,String>(0)).unwrap(),original);
    let mut repeated=args;repeated["pending"]["queuedAt"]=json!("2026-12-04T08:10:00Z");
    assert_eq!(core.call("model.runs.finish.handoff",repeated).unwrap()["reused"],true);assert_eq!(fs::read(pending_path(&core,"pending-exit")).unwrap(),bytes);
    assert!(core.call("model.runs.begin",begin_args(&core,"blocked-new-run")).unwrap_err().contains("重试保存"));
    assert!(core.call("backup",json!({})).unwrap_err().contains("重试保存"));
    assert!(core.call("providers.chat",json!({"providerId":"never-contact","costAcknowledged":true})).unwrap_err().contains("重试保存"));
    let blocked=core.chat_once(&json!({}),"fixture-model",&json!([]),&json!({}),std::time::Duration::from_secs(1)).unwrap_err();
    assert!(blocked.message.contains("重试保存"));
    drop(core);
    let reopened=Core::open(temp.path()).unwrap();
    assert_eq!(reopened.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='pending-exit'",[],|row|row.get::<_,String>(0)).unwrap(),original);
    assert_eq!(reopened.call("model.runs.begin",begin).unwrap()["inferenceAllowed"],false);
    let listed=reopened.call("model.runs.pending.list",json!({"workspaceId":crate::workspace_id(&reopened.root)})).unwrap();
    assert_eq!(listed["items"][0]["packet"],packet);assert_eq!(listed["items"][0]["formatVersion"],1);
    assert_eq!(listed["items"][0]["queuedAt"],"2026-12-04T08:00:00Z");assert!(!reopened.busy().unwrap());
    reopened.db.lock().unwrap().execute_batch("DROP TRIGGER fail_task_finish").unwrap();
    let finished=reopened.call("model.runs.finish",packet.clone()).unwrap();
    assert_eq!(finished["run"]["result"]["text"],packet["result"]["text"]);assert_eq!(finished["run"]["active"],false);
    assert_eq!(finished["run"]["result"]["evidenceReceipt"],packet["result"]["evidenceReceipt"]);
    assert!(!pending_path(&reopened,"pending-exit").exists());
    assert!(reopened.call("model.runs.pending.list",json!({"workspaceId":crate::workspace_id(&reopened.root)})).unwrap()["items"].as_array().unwrap().is_empty());
    assert_eq!(reopened.call("model.runs.begin",begin_args(&reopened,"after-save")).unwrap()["inferenceAllowed"],true);
}

#[test]
fn outbound_receipt_rejects_unbounded_or_raw_fields_without_overwriting_the_running_record() {
    let (_temp,core)=crate::test_support::core();
    core.call("model.runs.begin",begin_args(&core,"receipt-guard")).unwrap();
    let original=saved(&core,"receipt-guard");
    let receipts=vec![json!([]),json!({"items":-1}),json!({"items":0.5}),json!({"credential":"excluded"}),json!({"readingBudget":{"scientificCharacters":null}}),json!({"readingBudget":{"providedReferences":[{}]}}),json!({"readingBudget":{"providedReferences":["x".repeat(257)]}}),json!({"readingBudget":{"providedReferences":vec!["E1";4097]}})];
    for receipt in receipts {
        let mut packet=pending_finish_args(&core,"receipt-guard");packet["result"]["evidenceReceipt"]=receipt;
        assert!(core.call("model.runs.finish",packet.clone()).is_err());
        assert!(core.call("model.runs.finish.handoff",handoff_args(&core,packet)).is_err());
        assert_eq!(saved(&core,"receipt-guard"),original);assert!(core.busy().unwrap());
        assert!(!pending_path(&core,"receipt-guard").exists());
    }
    let completed=core.call("model.runs.finish",pending_finish_args(&core,"receipt-guard")).unwrap();
    assert_eq!(completed["run"]["result"]["evidenceReceipt"]["readingBudget"]["providedReferences"],json!(["E1"]));
}

#[test]
fn handoff_rejects_unconfirmed_incomplete_wrong_identity_or_revision_and_write_failure_without_release() {
    let (_temp,core)=crate::test_support::core();core.call("model.runs.begin",begin_args(&core,"guarded-handoff")).unwrap();
    let packet=pending_finish_args(&core,"guarded-handoff");let args=handoff_args(&core,packet);
    let mut invalid=Vec::new();
    let mut value=args.clone();value["inferenceFinished"]=json!(false);invalid.push(value);
    let mut value=args.clone();value["workspaceId"]=json!("another-workspace");invalid.push(value);
    let mut value=args.clone();value["pending"]["packet"]["id"]=json!("another-run");invalid.push(value);
    let mut value=args.clone();value["expectedRevision"]=json!(2);value["pending"]["packet"]["expectedRevision"]=json!(2);invalid.push(value);
    let mut value=args.clone();value["pending"]["packet"]["state"]=json!("running");invalid.push(value);
    let mut value=args.clone();value["pending"]["packet"]["result"]["text"]=Value::Null;invalid.push(value);
    let mut value=args.clone();value["pending"]["formatVersion"]=json!(2);invalid.push(value);
    let mut value=args.clone();value["pending"]["packet"]["result"]["conversation"]["threadId"]=json!("../invalid");invalid.push(value);
    let mut value=args.clone();value["pending"]["packet"]["result"]["conversation"]["credential"]=json!("excluded");invalid.push(value);
    let mut value=args.clone();value["pending"]["packet"]["result"]["rawBackend"]=json!({"credential":"excluded"});invalid.push(value);
    for value in invalid {assert!(core.call("model.runs.finish.handoff",value).is_err());assert!(core.busy().unwrap());assert!(!pending_path(&core,"guarded-handoff").exists());}
    let blocked=core.paths.vault_dir.join("model-runs");fs::write(&blocked,b"existing user file").unwrap();
    assert!(core.call("model.runs.finish.handoff",args).is_err());assert!(core.busy().unwrap());assert_eq!(fs::read(blocked).unwrap(),b"existing user file");
    assert_eq!(saved(&core,"guarded-handoff")["state"],"running");
}

#[test]
fn conflicting_corrupt_or_newer_pending_files_keep_originals_and_block_new_inference() {
    for mutation in ["conflict","corrupt","future","fingerprint"] {
        let (_temp,core)=crate::test_support::core();core.call("model.runs.begin",begin_args(&core,"kept-packet")).unwrap();
        let packet=pending_finish_args(&core,"kept-packet");let args=handoff_args(&core,packet.clone());
        core.call("model.runs.finish.handoff",args.clone()).unwrap();
        let path=pending_path(&core,"kept-packet");
        let mut value:Value=serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        match mutation {
            "corrupt"=>fs::write(&path,b"original invalid packet bytes").unwrap(),
            "future"=>{value["formatVersion"]=json!(99);fs::write(&path,value.to_string()).unwrap();},
            "fingerprint"=>{value["packet"]["result"]["text"]=json!("altered original packet");fs::write(&path,value.to_string()).unwrap();},
            _=>{},
        }
        let bytes=fs::read(&path).unwrap();
        let mut changed=args;changed["pending"]["packet"]["result"]["text"]=json!("different incoming answer");
        assert!(core.call("model.runs.finish.handoff",changed).is_err());
        let mut changed=packet;changed["result"]["text"]=json!("different incoming answer");
        assert!(core.call("model.runs.finish",changed).is_err());
        assert!(core.call("model.runs.begin",begin_args(&core,"another-new-run")).is_err());
        if mutation!="conflict" {assert!(core.call("model.runs.pending.list",json!({"workspaceId":crate::workspace_id(&core.root)})).is_err());}
        assert_eq!(fs::read(&path).unwrap(),bytes);assert_eq!(saved(&core,"kept-packet")["state"],"running");
    }
}

#[test]
fn fresh_cwd_audit_is_independent_of_session_identity_and_preserves_unknown_confirmation() {
    let (_temp,core)=crate::test_support::core();let mut args=begin_args(&core,"fresh-cwd");
    args["request"]["conversation"]=json!({"mode":"fresh"});args["request"]["cwd"]=json!(core.root);
    args["request"]["cwdAudit"]=json!({"requestedCwd":core.root,"cwd":core.root,"cwdConfirmed":null,"cwdSource":"workspace","credential":"excluded"});
    let begun=core.call("model.runs.begin",args).unwrap();
    assert_eq!(begun["run"]["request"]["cwdAudit"]["cwd"],json!(core.root));
    assert_eq!(begun["run"]["request"]["cwdAudit"]["cwdSource"],"workspace");assert!(begun["run"]["request"]["cwdAudit"]["cwdConfirmed"].is_null());
    assert!(begun["run"]["request"]["cwdAudit"].get("credential").is_none());assert!(begun["run"]["request"]["conversation"].get("taskSession").is_none());
    for audit in [json!({"cwd":"relative/path"}),json!({"cwd":core.root.join("missing")}),json!({"cwdSource":42}),json!({"cwdConfirmed":"true"}),json!("invalid")] {
        let mut args=begin_args(&core,"bad-audit");args["request"]["cwdAudit"]=audit;
        assert!(core.call("model.runs.begin",args).is_err());
    }
}

#[test]
fn frozen_old_workspaces_keep_all_original_rows_through_native_pending_handoff() {
    for schema in [2,3] {
        let temp=tempfile::tempdir().unwrap();let old=crate::agent_data_compatibility_tests::old_workspace_at_schema(temp.path(),schema);
        let before=crate::agent_data_compatibility_tests::legacy_rows(&old);drop(old);
        let core=Core::open(temp.path()).unwrap();let run_id=format!("old-{schema}-pending");
        core.call("model.runs.begin",begin_args(&core,&run_id)).unwrap();
        let packet=pending_finish_args(&core,&run_id);core.call("model.runs.finish.handoff",handoff_args(&core,packet.clone())).unwrap();
        assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),before);
        let bytes=fs::read(pending_path(&core,&run_id)).unwrap();drop(core);
        let reopened=Core::open(temp.path()).unwrap();
        assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&reopened.db.lock().unwrap()),before);
        assert_eq!(fs::read(pending_path(&reopened,&run_id)).unwrap(),bytes);
        reopened.call("model.runs.finish",packet).unwrap();
        assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&reopened.db.lock().unwrap()),before);
    }
}

#[test]
fn pending_result_blocks_restore_and_migration_until_saved_and_uses_custom_vault() {
    let temp=tempfile::tempdir().unwrap();let root=temp.path().join("workspace");let vault=temp.path().join("custom-vault");
    let paths=crate::workspaces::CorePaths::configured(&root,&json!({"vaultDir":vault})).unwrap();
    fs::create_dir(&root).unwrap();
    crate::workspaces::atomic_json(&root.join(".research-workbench.json"),&json!({"schemaVersion":1,"id":"workspace-custom","name":"Custom","paths":paths.describe()})).unwrap();
    let core=Core::open(&root).unwrap();let note=core.call("notes.save",json!({"title":"Keep old note","content":"Human original $x=5$"})).unwrap()["note"].clone();
    let note_bytes=fs::read(core.paths.notes().join(format!("{}.md",text(&note,"id")))).unwrap();
    let backup=core.call("backup",json!({})).unwrap();let backup_bytes=fs::read(std::path::Path::new(text(&backup,"path")).join("workbench.sqlite")).unwrap();
    core.call("model.runs.begin",begin_args(&core,"custom-pending")).unwrap();let packet=pending_finish_args(&core,"custom-pending");
    core.call("model.runs.finish.handoff",handoff_args(&core,packet.clone())).unwrap();assert!(pending_path(&core,"custom-pending").starts_with(&vault));
    assert!(!root.join("vault/model-runs").exists());let bytes=fs::read(pending_path(&core,"custom-pending")).unwrap();
    assert!(core.call("backup.restore",json!({"path":backup["path"],"confirmed":true})).unwrap_err().contains("重试保存"));
    let target=temp.path().join("migration-target");let preview=core.call("workspaces.migration.preview",json!({"path":target})).unwrap();
    assert!(core.call("workspaces.migration.prepare",json!({"path":target,"previewToken":preview["token"],"confirmed":true})).unwrap_err().contains("重试保存"));
    assert_eq!(fs::read(pending_path(&core,"custom-pending")).unwrap(),bytes);
    assert_eq!(fs::read(core.paths.notes().join(format!("{}.md",text(&note,"id")))).unwrap(),note_bytes);
    assert_eq!(fs::read(std::path::Path::new(text(&backup,"path")).join("workbench.sqlite")).unwrap(),backup_bytes);
    drop(core);let reopened=Core::open(&root).unwrap();assert_eq!(reopened.paths.vault_dir,vault);
    assert_eq!(reopened.call("model.runs.pending.list",json!({"workspaceId":crate::workspace_id(&root)})).unwrap()["items"][0]["packet"],packet);
    reopened.call("model.runs.finish",packet).unwrap();reopened.call("backup",json!({})).unwrap();
}

#[cfg(windows)]
#[test]
fn pending_junction_is_rejected_without_writing_external_files_or_releasing_active_run() {
    fn junction(source:&std::path::Path,target:&std::path::Path) {
        let quoted=|path:&std::path::Path|path.to_string_lossy().replace('\'',"''");
        let script=format!("$ErrorActionPreference = 'Stop'\nNew-Item -ItemType Junction -Path '{}' -Target '{}' | Out-Null",quoted(source),quoted(target));
        let output=std::process::Command::new("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe").args(["-NoProfile","-NonInteractive","-Command",&script]).output().unwrap();
        assert!(output.status.success(),"junction creation failed: {}",String::from_utf8_lossy(&output.stderr));
    }
    let temp=tempfile::tempdir().unwrap();let core=Core::open(temp.path().join("workspace")).unwrap();let external=temp.path().join("external");fs::create_dir(&external).unwrap();
    let linked_path=core.paths.vault_dir.join("model-runs");
    junction(&linked_path,&external);
    core.call("model.runs.begin",begin_args(&core,"linked-run")).unwrap_err();
    assert!(fs::read_dir(&external).unwrap().next().is_none());
    fs::remove_dir(&linked_path).unwrap();core.call("model.runs.begin",begin_args(&core,"linked-run")).unwrap();
    junction(&linked_path,&external);
    assert!(core.call("model.runs.finish.handoff",handoff_args(&core,pending_finish_args(&core,"linked-run"))).is_err());
    assert!(core.busy().unwrap());assert!(fs::read_dir(&external).unwrap().next().is_none());
    fs::remove_dir(&linked_path).unwrap();
}

fn begin_args(core: &Core, run_id: &str) -> Value {
    json!({"id":run_id,"workspaceId":crate::workspace_id(&core.root),"origin":{"module":"notes","cwd":core.root},"purpose":"测试任务","request":{"prompt":"依据 E1 解释","route":{"kind":"agent","agentKind":"codex","adapter":"app-server","credential":"excluded"},"generation":{"model":"fixture-model","reasoningEffort":"high"},"context":{"items":[{"reference":"E1","quote":"Original $x=5$","page":1}],"partialCoverage":true},"contextRecord":{"notProvided":["paper-two"],"failed":["paper-three"]}}})
}

#[test]
fn journal_activity_is_visible_to_another_core_and_releases_after_interruption() {
    let (temp, core) = crate::test_support::core();
    let mut begin = begin_args(&core, "activity-051");
    begin["origin"]["module"] = json!("journal-club");
    core.call("model.runs.begin", begin).unwrap();
    let original = core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='activity-051'", [], |row| row.get::<_, String>(0)).unwrap();
    let observer = Core::open(temp.path().to_path_buf()).unwrap();
    assert_eq!(saved(&observer, "activity-051")["active"], true);
    assert!(observer.busy().unwrap());
    assert!(observer.call("backup", json!({})).unwrap_err().contains("独立进程"));
    assert!(observer.call("model.runs.finish", finish_args(&observer, "activity-051")).unwrap_err().contains("另一个进程"));
    drop(core);
    let interrupted = saved(&observer, "activity-051");
    assert_eq!(interrupted["state"], "running");
    assert_eq!(interrupted["active"], false);
    assert!(!observer.busy().unwrap());
    assert_eq!(observer.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='activity-051'", [], |row| row.get::<_, String>(0)).unwrap(), original);
    observer.call("model.runs.finish", finish_args(&observer, "activity-051")).unwrap();
    assert_eq!(saved(&observer, "activity-051")["active"], false);
}

#[test]
fn journal_save_recovery_preserves_legacy_pending_and_only_finishes_once() {
    for missing in ["execution-owner", "activity-file"] {
        let (temp, core) = crate::test_support::core();
        let run_id = format!("save-recovery-051-{missing}");
        let mut begin = begin_args(&core, &run_id);
        begin["origin"]["module"] = json!("journal-club");
        core.call("model.runs.begin", begin).unwrap();
        let packet = pending_finish_args(&core, &run_id);
        core.call("model.runs.finish.handoff", handoff_args(&core, packet.clone())).unwrap();
        drop(core);
        let core = Core::open(temp.path()).unwrap();
        if missing == "execution-owner" {
            core.db.lock().unwrap().execute("UPDATE model_runs SET data=json_remove(data,'$.executionOwner') WHERE id=?1", [&run_id]).unwrap();
        } else {
            let path = core.paths.vault_dir.join("model-runs/activity").join(format!("{}.lock", hash(run_id.as_bytes())));
            fs::remove_file(path).unwrap();
        }
        let original: String = core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1", [&run_id], |row| row.get(0)).unwrap();
        let original_run: Value = serde_json::from_str(&original).unwrap();
        let pending_bytes = fs::read(pending_path(&core, &run_id)).unwrap();
        assert!(saved(&core, &run_id)["active"].is_null());
        assert!(core.call("model.runs.finish", packet.clone()).is_err());
        let args = save_recovery_args(&core, packet.clone());
        let mut unconfirmed = args.clone();
        unconfirmed["executionEndedConfirmed"] = json!(false);
        assert!(core.call("model.runs.finish.recover", unconfirmed).is_err());
        core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_recovery_save BEFORE UPDATE ON model_runs BEGIN SELECT RAISE(ABORT,'injected recovery save failure'); END;").unwrap();
        assert!(core.call("model.runs.finish.recover", args.clone()).unwrap_err().contains("injected recovery save failure"));
        assert_eq!(core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1", [&run_id], |row| row.get::<_, String>(0)).unwrap(), original);
        assert_eq!(fs::read(pending_path(&core, &run_id)).unwrap(), pending_bytes);
        core.db.lock().unwrap().execute_batch("DROP TRIGGER fail_recovery_save").unwrap();
        let finished = core.call("model.runs.finish.recover", args.clone()).unwrap();
        let run = &finished["run"];
        assert_eq!(run["state"], "completed");
        assert_eq!(run["active"], false);
        assert_eq!(run["revision"], 2);
        assert_eq!(run["result"]["text"], packet["result"]["text"]);
        assert_eq!(run["result"]["evidenceReceipt"], packet["result"]["evidenceReceipt"]);
        for key in ["request", "requestFingerprint", "executionOwner", "toolClaims", "toolTrace"] { assert_eq!(run[key], original_run[key]); }
        assert_eq!(run["saveRecovery"]["kind"], "explicit-ended-save");
        assert_eq!(run["saveRecovery"]["packetFingerprint"], crate::model_runs::fingerprint(&packet));
        assert_eq!(run["saveRecovery"]["fromRevision"], 1);
        assert_eq!(run["saveRecovery"]["originalExecutionOwner"], original_run["executionOwner"]);
        assert!(!pending_path(&core, &run_id).exists());
        let saved_bytes: String = core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1", [&run_id], |row| row.get(0)).unwrap();
        let repeated = core.call("model.runs.finish.recover", args).unwrap();
        assert_eq!(repeated["reused"], true);
        assert_eq!(repeated["run"], finished["run"]);
        assert_eq!(core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1", [&run_id], |row| row.get::<_, String>(0)).unwrap(), saved_bytes);
        assert!(!pending_path(&core, &run_id).exists());
        assert_eq!(core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM model_runs", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
        assert!(core.active_model_runs.lock().unwrap().is_empty());
        assert!(core.model_activity_locks.lock().unwrap().is_empty());
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        assert_eq!(saved(&reopened, &run_id), finished["run"]);
    }
}

#[test]
fn journal_save_recovery_rejects_occupied_changed_and_unknown_paths() {
    for missing_owner in [false, true] {
        let (temp, core) = crate::test_support::core();
        let run_id = "save-recovery-guard-051";
        let mut begin = begin_args(&core, run_id);
        begin["origin"]["module"] = json!("journal-club");
        core.call("model.runs.begin", begin).unwrap();
        let packet = pending_finish_args(&core, run_id);
        let args = save_recovery_args(&core, packet.clone());
        assert!(core.call("model.runs.finish.recover", args.clone()).unwrap_err().contains("仍在执行"));
        core.call("model.runs.finish.handoff", handoff_args(&core, packet.clone())).unwrap();
        if missing_owner { core.db.lock().unwrap().execute("UPDATE model_runs SET data=json_remove(data,'$.executionOwner') WHERE id=?1", [run_id]).unwrap(); }
        let path = core.paths.vault_dir.join("model-runs/activity").join(format!("{}.lock", hash(run_id.as_bytes())));
        let owner = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        owner.try_lock().unwrap();
        let observer = Core::open(temp.path()).unwrap();
        let original: String = observer.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1", [run_id], |row| row.get(0)).unwrap();
        let pending_bytes = fs::read(pending_path(&observer, run_id)).unwrap();
        assert!(observer.call("model.runs.finish.recover", args.clone()).unwrap_err().contains("另一个进程"));
        drop(owner);
        let mut changed_revision = args.clone();
        changed_revision["expectedRevision"] = json!(2);
        changed_revision["pending"]["packet"]["expectedRevision"] = json!(2);
        let mut changed_result = args.clone();
        changed_result["pending"]["packet"]["result"]["text"] = json!("A different result must not replace the original packet");
        let mut unsupported = args.clone();
        unsupported["allowActive"] = json!(true);
        for invalid in [changed_revision, changed_result, unsupported] { assert!(observer.call("model.runs.finish.recover", invalid).is_err()); }
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(observer.call("model.runs.finish.recover", args.clone()).is_err());
        fs::remove_dir(&path).unwrap();
        let external = temp.path().join("external-activity");
        fs::create_dir(&external).unwrap();
        #[cfg(windows)] {
            let quote = |path: &std::path::Path| path.to_string_lossy().replace('\'', "''");
            let script = format!("$ErrorActionPreference = 'Stop'\nNew-Item -ItemType Junction -Path '{}' -Target '{}' | Out-Null", quote(&path), quote(&external));
            let output = std::process::Command::new("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        }
        #[cfg(not(windows))] std::os::unix::fs::symlink(&external, &path).unwrap();
        assert!(observer.call("model.runs.finish.recover", args.clone()).is_err());
        assert!(fs::read_dir(&external).unwrap().next().is_none());
        #[cfg(windows)] fs::remove_dir(&path).unwrap();
        #[cfg(not(windows))] fs::remove_file(&path).unwrap();
        assert_eq!(observer.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1", [run_id], |row| row.get::<_, String>(0)).unwrap(), original);
        assert_eq!(fs::read(pending_path(&observer, run_id)).unwrap(), pending_bytes);
        assert_eq!(observer.call("model.runs.finish.recover", args).unwrap()["run"]["state"], "completed");
        assert_eq!(observer.db.lock().unwrap().query_row("SELECT COUNT(*) FROM model_runs", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
    }
    let (_temp, core) = crate::test_support::core();
    core.call("model.runs.begin", begin_args(&core, "foreign-module-recovery")).unwrap();
    assert!(core.call("model.runs.finish.recover", save_recovery_args(&core, pending_finish_args(&core, "foreign-module-recovery"))).unwrap_err().contains("只适用于组会"));
}

#[test]
fn journal_activity_missing_owner_and_unreadable_lock_are_unknown() {
    let (temp, core) = crate::test_support::core();
    let mut begin = begin_args(&core, "unknown-051");
    begin["origin"]["module"] = json!("journal-club");
    core.call("model.runs.begin", begin).unwrap();
    drop(core);
    let observer = Core::open(temp.path().to_path_buf()).unwrap();
    let path = observer.paths.vault_dir.join("model-runs/activity").join(format!("{}.lock", hash(b"unknown-051")));
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let unknown = saved(&observer, "unknown-051");
    assert!(unknown["active"].is_null());
    assert!(unknown["activityError"].is_string());
    assert!(observer.busy().unwrap());
    assert!(observer.call("backup", json!({})).is_err());
    assert!(observer.call("model.runs.finish", finish_args(&observer, "unknown-051")).is_err());
}

#[test]
fn journal_activity_child_owner() {
    let Ok(root) = std::env::var("RWB_ACTIVITY_CHILD_ROOT_051") else { return; };
    let core = Core::open(&root).unwrap();
    let mut begin = begin_args(&core, "process-activity-051");
    begin["origin"]["module"] = json!("journal-club");
    core.call("model.runs.begin", begin).unwrap();
    fs::write(std::path::Path::new(&root).join("owner-ready-051"), b"ready").unwrap();
    let mut buffer = [0u8; 1];
    let _ = std::io::Read::read(&mut std::io::stdin(), &mut buffer);
}

#[test]
fn journal_activity_survives_another_process_and_abnormal_owner_exit() {
    let (temp, observer) = crate::test_support::core();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "model_run_tests::journal_activity_child_owner", "--nocapture"])
        .env("RWB_ACTIVITY_CHILD_ROOT_051", temp.path())
        .env("RWB_SECRET_STORE", "memory")
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .spawn().unwrap();
    let ready = temp.path().join("owner-ready-051");
    for _ in 0..100 {
        if ready.exists() || child.try_wait().unwrap().is_some() { break; }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    if !ready.exists() { let _ = child.kill(); let _ = child.wait(); panic!("isolated activity owner did not start"); }
    let active = saved(&observer, "process-activity-051");
    let active_proof = active["active"] == true && observer.busy().unwrap();
    let backup_refused = observer.call("backup", json!({})).is_err();
    child.kill().unwrap(); child.wait().unwrap();
    assert!(active_proof); assert!(backup_refused);
    let interrupted = saved(&observer, "process-activity-051");
    assert_eq!(interrupted["active"], false);
    assert_eq!(interrupted["state"], "running");
    assert_eq!(interrupted["requestFingerprint"], active["requestFingerprint"]);
}

fn finish_args(core: &Core, run_id: &str) -> Value {
    json!({"id":run_id,"workspaceId":crate::workspace_id(&core.root),"expectedRevision":1,"state":"completed","inferenceStarted":true,"result":{"text":"Derived answer [E1]","route":"agent","model":"fixture-model","truncated":false,"elapsedMs":10,"generation":{"confirmed":{"model":"fixture-model"}},"conversation":{"adapter":"app-server","threadId":"real-fixture-thread","retention":"retained","confirmedRetention":null,"cwd":core.root,"credential":"excluded"},"rawBackend":{"credential":"excluded"}}})
}

fn saved(core: &Core, run_id: &str) -> Value {
    core.call("model.runs.get",json!({"id":run_id,"workspaceId":crate::workspace_id(&core.root)})).unwrap()["run"].clone()
}

fn project_begin_args(core: &Core, run_id: &str) -> (Value, Value) {
    let note=core.call("notes.save",json!({"title":"原项目笔记","content":"校准实验原始结论"})).unwrap()["note"].clone();
    let project=core.call("projects.save",json!({"name":"任务核验项目","question":"校准实验","noteIds":[note["id"]]})).unwrap();
    let question="校准实验原始结论";
    let context=core.call("context.project.build",json!({"question":question,"scope":{"kind":"project","projectId":project["id"],"mode":"notes"}})).unwrap();
    assert!(!context["items"].as_array().unwrap().is_empty());
    let mut args=begin_args(core,run_id);
    args["origin"]=json!({"module":"projects","objectId":project["id"],"projectId":project["id"],"cwd":core.root});
    args["request"]["context"]=context;
    args["request"]["contextQuestion"]=json!(question);
    (args,note)
}

#[test]
fn project_task_begin_rejects_question_project_and_changed_sources_before_writing_a_run() {
    for mutation in ["missing-question","wrong-type","wrong-question","wrong-project","wrong-object","missing-project","changed-note"] {
        let (_temp,core)=crate::test_support::core();let (mut args,note)=project_begin_args(&core,"checked-project");
        match mutation {
            "missing-question"=>{args["request"].as_object_mut().unwrap().remove("contextQuestion");},
            "wrong-type"=>args["request"]["contextQuestion"]=json!({"question":"校准实验"}),
            "wrong-question"=>args["request"]["contextQuestion"]=json!("另一问题"),
            "wrong-project"=>args["origin"]["projectId"]=json!("another-project"),
            "wrong-object"=>args["origin"]["objectId"]=json!("another-project"),
            "missing-project"=>{args["origin"].as_object_mut().unwrap().remove("projectId");},
            _=>{core.call("notes.save",json!({"id":note["id"],"title":note["title"],"content":"人类更新的结论"})).unwrap();},
        }
        let before=core.db.lock().unwrap().query_row("SELECT data FROM projects LIMIT 1",[],|row|row.get::<_,String>(0)).unwrap();
        assert!(core.call("model.runs.begin",args).is_err(),"{mutation}");
        let db=core.db.lock().unwrap();
        assert_eq!(db.query_row("SELECT COUNT(*) FROM model_runs",[],|row|row.get::<_,i64>(0)).unwrap(),0,"{mutation}");
        assert_eq!(db.query_row("SELECT data FROM projects LIMIT 1",[],|row|row.get::<_,String>(0)).unwrap(),before);
        drop(db);assert!(!core.busy().unwrap());
    }
}

#[test]
fn project_task_question_and_sources_reopen_and_reuse_without_reverification_or_inference() {
    let (temp,core)=crate::test_support::core();let (args,note)=project_begin_args(&core,"persisted-project");
    let begun=core.call("model.runs.begin",args.clone()).unwrap();assert_eq!(begun["inferenceAllowed"],true);
    assert_eq!(begun["run"]["request"]["contextQuestion"],args["request"]["contextQuestion"]);
    let completed=core.call("model.runs.finish",finish_args(&core,"persisted-project")).unwrap()["run"].clone();
    core.call("notes.save",json!({"id":note["id"],"title":note["title"],"content":"后续人类结论"})).unwrap();
    drop(core);let reopened=Core::open(temp.path()).unwrap();
    assert_eq!(saved(&reopened,"persisted-project"),completed);
    let reused=reopened.call("model.runs.begin",args.clone()).unwrap();assert_eq!(reused["inferenceAllowed"],false);assert_eq!(reused["run"],completed);
    let mut new_request=args;new_request["id"]=json!("new-project-with-stale-source");
    assert!(reopened.call("model.runs.begin",new_request).is_err());
}

#[test]
fn historic_project_task_without_separate_question_keeps_its_original_fingerprint_and_result() {
    let (temp,core)=crate::test_support::core();let (mut args,note)=project_begin_args(&core,"historic-project");
    core.call("model.runs.begin",args.clone()).unwrap();
    let mut old=core.call("model.runs.finish",finish_args(&core,"historic-project")).unwrap()["run"].clone();
    // Freeze the earlier C archive format, whose request projection omitted this field.
    old["request"].as_object_mut().unwrap().remove("contextQuestion");
    args["request"].as_object_mut().unwrap().remove("contextQuestion");
    old["requestFingerprint"]=json!(crate::model_runs::fingerprint(&json!({"workspaceId":old["workspaceId"],"origin":old["origin"],"purpose":old["purpose"],"request":old["request"],"target":null})));
    core.db.lock().unwrap().execute("UPDATE model_runs SET data=?1,request_fingerprint=?2 WHERE id=?3",params![old.to_string(),text(&old,"requestFingerprint"),text(&old,"id")]).unwrap();
    core.call("notes.save",json!({"id":note["id"],"title":note["title"],"content":"后来改变的资料"})).unwrap();
    drop(core);let reopened=Core::open(temp.path()).unwrap();
    let reused=reopened.call("model.runs.begin",args.clone()).unwrap();assert_eq!(reused["inferenceAllowed"],false);assert_eq!(reused["run"],old);
    args["id"]=json!("new-without-question");assert!(reopened.call("model.runs.begin",args).unwrap_err().contains("检索问题"));
}

fn apply_args(core: &Core, run: &Value) -> Value {
    json!({"id":run["id"],"workspaceId":crate::workspace_id(&core.root),"expectedRevision":run["revision"],"proposalFingerprint":run["proposal"]["fingerprint"],"confirmed":true})
}

#[test]
fn task_roundtrip_keeps_actual_context_result_cwd_and_public_identity_only() {
    let (temp,core)=crate::test_support::core();
    let mut args=begin_args(&core,"roundtrip");
    args["request"]["conversation"]=json!({"mode":"current","credential":"excluded","taskSession":{"adapter":"app-server","threadId":"real-thread","retention":"retained","requestedCwd":core.root,"cwd":core.root,"cwdConfirmed":true,"cwdSource":"module","connectionDefaultCwd":core.root,"credential":"excluded"}});
    let begun=core.call("model.runs.begin",args.clone()).unwrap();
    assert_eq!(begun["inferenceAllowed"],true);
    assert_eq!(begun["run"]["revision"],1);
    assert!(begun["run"]["request"]["route"].get("credential").is_none());
    let mut finish=finish_args(&core,"roundtrip");
    finish["result"]["conversation"]["requestedCwd"]=json!(core.root);
    finish["result"]["conversation"]["cwdConfirmed"]=json!(true);
    finish["result"]["conversation"]["cwdSource"]=json!("module");
    finish["result"]["conversation"]["connectionDefaultCwd"]=json!(core.root);
    finish["result"]["proposalError"]=json!("回答已保留；提案格式无效");
    let done=core.call("model.runs.finish",finish).unwrap()["run"].clone();
    assert_eq!(done["request"]["context"],args["request"]["context"]);
    assert_eq!(done["request"]["contextRecord"],args["request"]["contextRecord"]);
    assert_eq!(done["origin"]["cwd"],json!(temp.path()));
    assert!(done["result"].get("rawBackend").is_none());
    assert!(done["result"]["conversation"].get("credential").is_none());
    assert!(done["result"]["conversation"]["confirmedRetention"].is_null());
    assert_eq!(done["result"]["conversation"]["requestedCwd"],json!(core.root));
    assert_eq!(done["result"]["conversation"]["cwdConfirmed"],true);
    assert_eq!(done["result"]["conversation"]["cwdSource"],"module");
    assert_eq!(done["result"]["conversation"]["connectionDefaultCwd"],json!(core.root));
    assert_eq!(done["result"]["proposalError"],"回答已保留；提案格式无效");
    assert!(done["request"]["conversation"].get("credential").is_none());
    assert!(done["request"]["conversation"]["taskSession"].get("credential").is_none());
    assert_eq!(done["request"]["conversation"]["taskSession"]["cwdConfirmed"],true);
    assert_eq!(core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM agent_sessions",[],|row|row.get::<_,i64>(0)).unwrap(),0);
    drop(core);
    let reopened=Core::open(temp.path()).unwrap();
    assert_eq!(saved(&reopened,"roundtrip"),done);
    let reused=reopened.call("model.runs.begin",args).unwrap();
    assert_eq!(reused["reused"],true);
    assert_eq!(reused["inferenceAllowed"],false);
    assert_eq!(reused["run"]["result"]["text"],"Derived answer [E1]");
}

#[test]
fn concurrent_begin_grants_one_inference_and_changed_id_payload_is_refused() {
    let (_temp,core)=crate::test_support::core();
    let args=begin_args(&core,"same-id");
    let core=Arc::new(core);
    let barrier=Arc::new(Barrier::new(3));
    let threads=(0..2).map(|_|{let core=core.clone();let barrier=barrier.clone();let args=args.clone();std::thread::spawn(move||{barrier.wait();core.call("model.runs.begin",args).unwrap()})}).collect::<Vec<_>>();
    barrier.wait();
    let results=threads.into_iter().map(|thread|thread.join().unwrap()).collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|result|result["inferenceAllowed"]==true).count(),1);
    let mut changed=args;changed["request"]["prompt"]=json!("another question");
    assert!(core.call("model.runs.begin",changed).is_err());
    assert_eq!(saved(&core,"same-id")["state"],"running");
}

#[test]
fn terminal_save_is_idempotent_and_cancelled_task_rejects_late_success() {
    let (_temp,core)=crate::test_support::core();
    core.call("model.runs.begin",begin_args(&core,"done")).unwrap();
    let finish=finish_args(&core,"done");
    let first=core.call("model.runs.finish",finish.clone()).unwrap();
    let repeated=core.call("model.runs.finish",finish).unwrap();
    assert_eq!(first["run"],repeated["run"]);assert_eq!(repeated["reused"],true);
    core.call("model.runs.begin",begin_args(&core,"cancelled")).unwrap();
    let cancelled=json!({"id":"cancelled","workspaceId":crate::workspace_id(&core.root),"expectedRevision":1,"state":"cancelled","inferenceStarted":true,"error":{"category":"cancelled","message":"Stopped","retryable":false}});
    let old=core.call("model.runs.finish",cancelled.clone()).unwrap();
    assert_eq!(core.call("model.runs.finish",cancelled).unwrap()["run"],old["run"]);
    assert!(core.call("model.runs.finish",finish_args(&core,"cancelled")).is_err());
    assert_eq!(saved(&core,"cancelled"),old["run"]);
}

fn model_activity_fixture(run_id:&str)->Value {
    json!({"modelRunId":run_id,"operationId":run_id,"adapter":"app-server","threadId":"real-fixture-thread","turnId":"last-turn",
        "startedAt":1000,"updatedAt":2000,"finishedAt":2500,"phase":"processing","status":"completed","milestones":[],
        "events":[{"sequence":1,"at":2000,"kind":"tool","label":"Read source","diagnostic":{"arguments":{"prompt":"private request"},"authorization":"Bearer private-token","output":"access_token=private-token","thought":{"type":"raw_analysis","text":"private reasoning"}}}],"eventCount":1,
        "operations":[{"operationId":"earlier-operation","adapter":"app-server","threadId":"earlier-thread","turnId":"earlier-turn","startedAt":500,"updatedAt":500,"phase":"starting","milestones":[]}]})
}

fn execution_summary_fixture(run_id: &str) -> Value {
    json!({"version":1,"requestId":run_id,"startedAt":1000,"updatedAt":2500,"stage":"saving","status":"running",
        "preparationMs":250,"firstResponseMs":400,"save":{"status":"saving"},
        "stages":[{"stage":"preparing","startedAt":1000,"finishedAt":1250,"status":"completed"},
            {"stage":"generating","startedAt":1250,"finishedAt":2000,"status":"completed"},
            {"stage":"saving","startedAt":2000,"status":"running"}],
        "selected":{"route":{"kind":"agent","adapter":"app-server"},"model":"fixture-model"},
        "sent":{"route":{"kind":"agent","adapter":"app-server"},"model":"fixture-model","configurationSource":"request"},
        "confirmed":{"model":null,"reasoningEffort":null,"temperature":null,"maxTokens":null},
        "contextMeter":{"formatVersion":1,"initial":null,"history":null,"toolOutput":null,
            "currentInput":{"utf8Bytes":8,"unicodeCharacters":3,"javascriptLength":4,"estimatedTokens":1,"estimateMethod":"unicode-characters/4"},
            "reads":null,"actualTokens":{"promptTokens":null,"completionTokens":null,"totalTokens":null}}})
}

fn execution_budget_fixture(run_id: &str, workspace_id: &str) -> Value {
    let mut summary = execution_summary_fixture(run_id);
    let measure = summary["contextMeter"]["currentInput"].clone();
    summary["contextMeter"]["rules"] = Value::Null;
    summary["contextMeter"]["modelOutput"] = Value::Null;
    summary["contextMeter"]["cumulativeInput"] = measure.clone();
    summary["contextMeter"]["cumulativeOutput"] = Value::Null;
    summary["contextMeter"]["budget"] = json!({"formatVersion":1,"workspaceId":workspace_id,"taskId":run_id,"attemptId":run_id,
        "turnId":"first-turn","policyId":"project-question","status":"ready","roundCount":1,
        "limits":{"roundInputCharacters":88000,"taskInputCharacters":1144000,"readCharacters":24000,"maxRounds":13,
            "contextWindowTokens":null,"outputReserveTokens":null,"futureRoundReserveTokens":null},
        "currentInput":measure,"localInputFingerprint":"0123456789abcdef","cumulativeInput":measure,"cumulativeOutput":null,
        "readCharacters":0,"nativeThreadInputTokens":null,"capacityBasis":"unavailable","remainingEstimatedTokens":null});
    summary
}

#[test]
fn execution_budget_050_contract_rejects_foreign_excess_and_private_receipts_then_reopens_original_history() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    let id = "budget-contract-050";
    let original = core.call("model.runs.begin", begin_args(&core, id)).unwrap()["run"].clone();
    let summary = execution_budget_fixture(id, &crate::workspace_id(&core.root));
    for mutation in ["foreign-attempt", "foreign-workspace", "private", "negative", "mismatch", "over-limit"] {
        let mut packet = finish_args(&core, id);
        let mut activity = model_activity_fixture(id);
        let mut invalid = summary.clone();
        match mutation {
            "foreign-attempt" => invalid["contextMeter"]["budget"]["attemptId"] = json!("another-attempt"),
            "foreign-workspace" => invalid["contextMeter"]["budget"]["workspaceId"] = json!("another-workspace"),
            "private" => invalid["contextMeter"]["budget"]["prompt"] = json!("private request"),
            "negative" => invalid["contextMeter"]["budget"]["nativeThreadInputTokens"] = json!(-1),
            "mismatch" => invalid["contextMeter"]["cumulativeInput"]["unicodeCharacters"] = json!(4),
            _ => {
                for key in ["currentInput", "cumulativeInput"] {
                    invalid["contextMeter"][key]["unicodeCharacters"] = json!(88001);
                    invalid["contextMeter"]["budget"][key]["unicodeCharacters"] = json!(88001);
                }
            }
        }
        activity["execution"] = invalid;
        packet["result"]["activity"] = activity;
        assert!(core.call("model.runs.finish", packet).is_err(), "{mutation}");
        assert_eq!(saved(&core, id), original, "{mutation}");
    }
    let mut packet = finish_args(&core, id);
    let mut activity = model_activity_fixture(id);
    activity["execution"] = summary.clone();
    packet["result"]["activity"] = activity;
    let finished = core.call("model.runs.finish", packet.clone()).unwrap()["run"].clone();
    assert_eq!(finished["result"]["activity"]["execution"], summary);
    assert!(finished["result"]["activity"]["execution"]["contextMeter"]["budget"]["nativeThreadInputTokens"].is_null());
    let raw: String = core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1", [id], |row| row.get(0)).unwrap();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(saved(&reopened, id), finished);
    assert_eq!(reopened.call("model.runs.finish", packet).unwrap()["reused"], true);
    assert_eq!(reopened.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1", [id], |row| row.get::<_, String>(0)).unwrap(), raw);
}

#[test]
fn execution_summary_survives_event_trimming_and_same_database_reopen_without_rewriting_packets() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    let id = "execution-summary-reopen";
    core.call("model.runs.begin", begin_args(&core, id)).unwrap();
    let mut packet = finish_args(&core, id);
    let mut activity = model_activity_fixture(id);
    activity["events"] = json!([]);
    activity["droppedEvents"] = json!(1);
    activity["execution"] = execution_summary_fixture(id);
    packet["result"]["activity"] = activity;
    let expected = core.call("model.runs.finish", packet.clone()).unwrap()["run"].clone();
    assert_eq!(expected["result"]["activity"]["execution"], execution_summary_fixture(id));
    assert_eq!(expected["result"]["activity"]["events"], json!([]));
    assert_eq!(expected["result"]["activity"]["execution"]["save"]["status"], "saving");
    let raw: String = core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1", [id], |row| row.get(0)).unwrap();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(saved(&reopened, id), expected);
    assert_eq!(reopened.call("model.runs.finish", packet).unwrap()["reused"], true);
    assert_eq!(reopened.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1", [id], |row| row.get::<_, String>(0)).unwrap(), raw);
    assert_eq!(expected["state"], "completed", "saved run state is independent from the immutable pre-save observation");
}

#[test]
fn execution_summary_rejects_foreign_identity_private_fields_invalid_metrics_and_time_order() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    let id = "execution-summary-reject";
    let before = core.call("model.runs.begin", begin_args(&core, id)).unwrap()["run"].clone();
    for mutation in ["foreign", "private", "metric", "time", "unknown-model-field", "foreign-native-receipt", "foreign-native-status"] {
        let mut packet = finish_args(&core, id);
        let mut activity = model_activity_fixture(id);
        let mut summary = execution_summary_fixture(id);
        match mutation {
            "foreign" => summary["requestId"] = json!("another-run"),
            "private" => summary["prompt"] = json!("private request"),
            "metric" => summary["contextMeter"]["currentInput"]["utf8Bytes"] = json!(-1),
            "time" => summary["stages"][1]["startedAt"] = json!(1100),
            "foreign-native-receipt" => packet["result"]["nativeReceipt"] = json!({"rawInput":"private request"}),
            "foreign-native-status" => {
                packet["result"]["route"]=json!("native");packet["result"]["status"]=json!("completed");
                packet["result"]["nativeReceipt"]=json!({"backend":"workbench-native","completed":true});
            },
            _ => summary["selected"]["rawInput"] = json!("private request"),
        }
        activity["execution"] = summary;
        packet["result"]["activity"] = activity;
        assert!(core.call("model.runs.finish", packet).is_err(), "{mutation}");
        assert_eq!(saved(&core, id), before, "{mutation}");
    }
}

#[test]
fn model_activity_completed_and_failed_runs_reopen_redacted_and_idempotent() {
    let temp=tempfile::tempdir().unwrap();let core=Core::open(temp.path()).unwrap();
    let mut packets=Vec::new();
    let mut expected=Vec::new();
    for (id,state) in [("observed-completed","completed"),("observed-failed","failed")] {
        let mut begin=begin_args(&core,id);begin["request"]["route"]["backendInstance"]=json!("real-backend");
        core.call("model.runs.begin",begin).unwrap();
        let mut packet=finish_args(&core,id);
        if state=="completed" {packet["result"]["activity"]=model_activity_fixture(id);}
        else {packet["state"]=json!(state);packet["result"]=Value::Null;packet["error"]=json!({"category":"network","message":"Interrupted","retryable":true,"activity":model_activity_fixture(id)});packet["error"]["activity"]["status"]=json!("failed");}
        let finished=core.call("model.runs.finish",packet.clone()).unwrap()["run"].clone();
        let activity=if state=="completed" {&finished["result"]["activity"]} else {&finished["error"]["activity"]};
        assert_eq!(activity["modelRunId"],id);assert_eq!(activity["backendInstance"],"real-backend");
        assert_eq!(activity["operations"][0]["threadId"],"earlier-thread");assert_eq!(activity["operations"][0]["turnId"],"earlier-turn");
        assert!(activity["operations"][0].get("events").is_none());
        for secret in ["private request","private-token","private reasoning"] {assert!(!activity.to_string().contains(secret));}
        assert!(finished["result"].get("streamActivity").is_none());assert!(finished["error"].get("streamActivity").is_none());
        if state=="failed" {assert_eq!(finished["error"]["category"],"network");}
        expected.push(finished);packets.push(packet);
    }
    drop(core);let reopened=Core::open(temp.path()).unwrap();
    for (packet,expected) in packets.iter().zip(expected.iter()) {
        assert_eq!(saved(&reopened,text(packet,"id")),*expected);
        let repeated=reopened.call("model.runs.finish",packet.clone()).unwrap();assert_eq!(repeated["reused"],true);assert_eq!(repeated["run"],*expected);
        let mut changed=packet.clone();let key=if text(packet,"state")=="completed" {"result"} else {"error"};
        changed[key]["activity"]["events"][0]["label"]=json!("Changed observation");
        assert!(reopened.call("model.runs.finish",changed).is_err());assert_eq!(saved(&reopened,text(packet,"id")),*expected);
    }
}

#[test]
fn model_activity_rejects_foreign_identity_and_over_limit_before_saving_120_events() {
    let (_temp,core)=crate::test_support::core();let id="bounded-observations";
    let mut begin=begin_args(&core,id);begin["request"]["route"]["backendInstance"]=json!("real-backend");
    core.call("model.runs.begin",begin).unwrap();let before=saved(&core,id);
    let mut packet=finish_args(&core,id);packet["result"]["activity"]=model_activity_fixture(id);
    let mut foreign=packet.clone();foreign["result"]["activity"]["modelRunId"]=json!("foreign-run");
    let mut wrong_adapter=packet.clone();wrong_adapter["result"]["activity"]["operations"][0]["adapter"]=json!("claude-cli");
    let mut wrong_backend=packet.clone();wrong_backend["result"]["activity"]["backendInstance"]=json!("foreign-backend");
    let mut oversized=packet.clone();oversized["result"]["activity"]["events"]=Value::Array((1..=121).map(|sequence|json!({"sequence":sequence,"at":2000,"kind":"tool","label":"Read"})).collect());oversized["result"]["activity"]["eventCount"]=json!(121);
    for invalid in [foreign,wrong_adapter,wrong_backend,oversized] {assert!(core.call("model.runs.finish",invalid).is_err());assert_eq!(saved(&core,id),before);}
    packet["result"]["activity"]["events"]=Value::Array((1..=120).map(|sequence|json!({"sequence":sequence,"at":2000,"kind":"tool","label":"Read"})).collect());packet["result"]["activity"]["eventCount"]=json!(120);
    let run=core.call("model.runs.finish",packet).unwrap()["run"].clone();assert_eq!(run["result"]["activity"]["events"].as_array().unwrap().len(),120);
}

#[test]
fn model_activity_missing_fields_and_legacy_pending_envelopes_remain_compatible() {
    let (_temp,core)=crate::test_support::core();
    core.call("model.runs.begin",begin_args(&core,"without-activity")).unwrap();
    let run=core.call("model.runs.finish",finish_args(&core,"without-activity")).unwrap()["run"].clone();
    assert!(run["result"].get("activity").is_none());assert!(run["error"].get("activity").is_none());
    core.call("model.runs.begin",begin_args(&core,"legacy-activity")).unwrap();
    let mut packet=pending_finish_args(&core,"legacy-activity");packet["result"]["activity"]=json!({"startedAt":1000,"updatedAt":1000,"phase":"starting","milestones":[]});
    let handoff=core.call("model.runs.finish.handoff",handoff_args(&core,packet.clone())).unwrap();assert_eq!(handoff["durable"],true);
    let run=core.call("model.runs.finish",packet.clone()).unwrap()["run"].clone();
    let activity=&run["result"]["activity"];assert_eq!(activity["modelRunId"],"legacy-activity");
    for key in ["events","operationId","threadId","turnId","backendInstance"] {assert!(activity.get(key).is_none());}
    assert_eq!(core.call("model.runs.finish",packet).unwrap()["run"],run);
}

#[test]
fn model_activity_pending_packets_reopen_without_persisting_private_or_unknown_fields() {
    for (id,state) in [("pending-observed-result","completed"),("pending-observed-error","failed")] {
        let temp=tempfile::tempdir().unwrap();let core=Core::open(temp.path()).unwrap();
        core.call("model.runs.begin",begin_args(&core,id)).unwrap();
        let mut packet=pending_finish_args(&core,id);
        let activity=json!({"modelRunId":id,"operationId":id,"adapter":"app-server","startedAt":1000,"updatedAt":1000,"phase":"starting","status":state,"milestones":[],"events":[{"sequence":1,"at":1000,"kind":"tool","label":"Read source"}],"eventCount":1,"droppedEvents":0});
        let key=if state=="completed" {"result"} else {packet["state"]=json!(state);packet["result"]=Value::Null;packet["error"]=json!({"category":"network","message":"Interrupted","retryable":true});"error"};
        packet[key]["activity"]=activity.clone();
        let mut private=packet.clone();private[key]["activity"]["events"][0]["diagnostic"]=json!({"authorization":"Bearer private-token"});
        let mut unknown=packet.clone();unknown[key]["activity"]["rawBackend"]=json!({"text":"excluded"});
        for invalid in [private,unknown] {
            assert!(core.call("model.runs.finish.handoff",handoff_args(&core,invalid)).is_err());
            assert!(!pending_path(&core,id).exists());assert!(core.busy().unwrap());
        }
        assert_eq!(core.call("model.runs.finish.handoff",handoff_args(&core,packet.clone())).unwrap()["durable"],true);
        drop(core);let reopened=Core::open(temp.path()).unwrap();
        let pending=reopened.call("model.runs.pending.list",json!({"workspaceId":crate::workspace_id(&reopened.root)})).unwrap();
        assert_eq!(pending["items"][0]["packet"],packet);
        assert_eq!(reopened.call("model.runs.finish",packet).unwrap()["run"][key]["activity"],activity);
        assert!(!pending_path(&reopened,id).exists());
    }
}

#[test]
fn workspace_mismatch_invalid_identity_and_bad_records_never_overwrite_history() {
    let (_temp,core)=crate::test_support::core();
    let mut args=begin_args(&core,"protected");args["workspaceId"]=json!("workspace-other");
    assert!(core.call("model.runs.begin",args).is_err());
    core.call("model.runs.begin",begin_args(&core,"protected")).unwrap();
    let mut finish=finish_args(&core,"protected");finish["result"]["conversation"]["agentKind"]=json!("claude-code");
    assert!(core.call("model.runs.finish",finish).is_err());
    assert_eq!(saved(&core,"protected")["state"],"running");
    core.db.lock().unwrap().execute("UPDATE model_runs SET data='retained invalid bytes' WHERE id='protected'",[]).unwrap();
    assert!(core.call("model.runs.begin",begin_args(&core,"protected")).is_err());
    assert_eq!(core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='protected'",[],|row|row.get::<_,String>(0)).unwrap(),"retained invalid bytes");
}

#[test]
fn note_proposal_needs_confirmation_and_keeps_later_manual_edits_on_repeat() {
    let (_temp,core)=crate::test_support::core();
    let old=core.call("notes.save",json!({"title":"Original","content":"Keep $x=5$"})).unwrap()["note"].clone();
    let mut begin=begin_args(&core,"edit-note");begin["origin"]["objectId"]=old["id"].clone();begin["target"]=json!({"kind":"note","mode":"update","id":old["id"],"expectedUpdatedAt":old["updatedAt"],"contentFingerprint":hash(text(&old,"content").as_bytes())});
    core.call("model.runs.begin",begin).unwrap();
    let mut finish=finish_args(&core,"edit-note");finish["proposal"]=json!({"kind":"note","mode":"update","after":{"content":"Proposed $x=5$ [E1]"},"explanation":"Reorganize"});
    let run=core.call("model.runs.finish",finish.clone()).unwrap()["run"].clone();
    assert_eq!(core.call("notes.get",json!({"id":old["id"]})).unwrap()["note"]["content"],old["content"]);
    let mut confirm=apply_args(&core,&run);confirm["confirmed"]=json!(false);
    assert!(core.call("model.runs.proposal.apply",confirm).is_err());
    let applied=core.call("model.runs.proposal.apply",apply_args(&core,&run)).unwrap();
    assert_eq!(applied["object"]["content"],"Proposed $x=5$ [E1]");
    assert_eq!(applied["object"]["title"],"Original");
    let manual=core.call("notes.save",json!({"id":old["id"],"expectedUpdatedAt":applied["object"]["updatedAt"],"title":"Human","content":"Later human text"})).unwrap()["note"].clone();
    let repeated=core.call("model.runs.proposal.apply",apply_args(&core,&run)).unwrap();assert_eq!(repeated["reused"],true);
    let current=core.call("notes.get",json!({"id":old["id"]})).unwrap()["note"].clone();
    for key in ["id","paperId","title","content","updatedAt"] {assert_eq!(current[key],manual[key]);}
    assert_eq!(core.call("model.runs.finish",finish).unwrap()["reused"],true);
}

#[test]
fn create_note_is_applied_once_and_original_project_fields_and_links_survive_edit() {
    let (_temp,core)=crate::test_support::core();
    let mut begin=begin_args(&core,"new-note");begin["target"]=json!({"kind":"note","mode":"create"});
    core.call("model.runs.begin",begin).unwrap();
    let mut finish=finish_args(&core,"new-note");finish["proposal"]=json!({"kind":"note","mode":"create","after":{"title":"New independent note","content":"Generated proposal"}});
    let run=core.call("model.runs.finish",finish).unwrap()["run"].clone();
    let applied=core.call("model.runs.proposal.apply",apply_args(&core,&run)).unwrap();
    let again=core.call("model.runs.proposal.apply",apply_args(&core,&run)).unwrap();
    assert_eq!(applied["object"]["id"],again["object"]["id"]);
    assert_eq!(core.call("notes.list",json!({})).unwrap()["items"].as_array().unwrap().len(),1);
    let legacy=json!({"id":"project-old","name":"Original","question":"Original goal","updatedAt":"old-time","custom":{"kept":true},"noteIds":[applied["object"]["id"]],"paperIds":[],"sessionIds":[]});
    core.db.lock().unwrap().execute("INSERT INTO projects VALUES(?1,?2)",params!["project-old",legacy.to_string()]).unwrap();
    let mut begin=begin_args(&core,"edit-project");begin["origin"]=json!({"module":"projects","objectId":"project-old","projectId":"project-old"});begin["target"]=json!({"kind":"project","mode":"update","id":"project-old","expectedUpdatedAt":"old-time"});
    core.call("model.runs.begin",begin).unwrap();
    let mut finish=finish_args(&core,"edit-project");finish["proposal"]=json!({"kind":"project","mode":"update","after":{"description":"New progress","workingDirectory":core.root}});
    let run=core.call("model.runs.finish",finish).unwrap()["run"].clone();
    let applied=core.call("model.runs.proposal.apply",apply_args(&core,&run)).unwrap();
    assert_eq!(applied["object"]["custom"],legacy["custom"]);assert_eq!(applied["object"]["noteIds"],legacy["noteIds"]);assert_eq!(applied["object"]["question"],legacy["question"]);assert_eq!(applied["object"]["workingDirectory"],json!(core.root));
}

#[test]
fn stale_and_managed_note_proposals_are_refused_without_changing_user_text() {
    let (_temp,core)=crate::test_support::core();
    let old=core.call("notes.save",json!({"title":"Original","content":"Original"})).unwrap()["note"].clone();
    let mut begin=begin_args(&core,"stale");begin["origin"]["objectId"]=old["id"].clone();begin["target"]=json!({"kind":"note","mode":"update","id":old["id"],"expectedUpdatedAt":old["updatedAt"]});
    core.call("model.runs.begin",begin).unwrap();
    let mut finish=finish_args(&core,"stale");finish["proposal"]=json!({"kind":"note","mode":"update","after":{"content":"Stale proposal"}});
    let run=core.call("model.runs.finish",finish).unwrap()["run"].clone();
    core.call("notes.save",json!({"id":old["id"],"expectedUpdatedAt":old["updatedAt"],"title":"Original","content":"New human input"})).unwrap();
    assert!(core.call("model.runs.proposal.apply",apply_args(&core,&run)).is_err());
    assert_eq!(core.call("notes.get",json!({"id":old["id"]})).unwrap()["note"]["content"],"New human input");
    let session=core.call("reading.create",json!({"title":"Managed"})).unwrap();
    let managed=core.call("notes.get",json!({"id":session["session"]["noteId"]})).unwrap()["note"].clone();
    let mut begin=begin_args(&core,"managed");begin["origin"]["objectId"]=managed["id"].clone();begin["target"]=json!({"kind":"note","mode":"update","id":managed["id"],"expectedUpdatedAt":managed["updatedAt"]});
    assert!(core.call("model.runs.begin",begin).unwrap_err().contains("由阅读会话管理"));
}

#[test]
fn apply_transaction_rollback_keeps_note_and_proposal_after_task_write_failure() {
    let (_temp,core)=crate::test_support::core();
    let old=core.call("notes.save",json!({"title":"Original","content":"Original bytes"})).unwrap()["note"].clone();
    let mut begin=begin_args(&core,"rollback");begin["origin"]["objectId"]=old["id"].clone();begin["target"]=json!({"kind":"note","mode":"update","id":old["id"],"expectedUpdatedAt":old["updatedAt"]});
    core.call("model.runs.begin",begin).unwrap();
    let mut finish=finish_args(&core,"rollback");finish["proposal"]=json!({"kind":"note","mode":"update","after":{"content":"Must rollback"}});
    let run=core.call("model.runs.finish",finish).unwrap()["run"].clone();
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_task_apply BEFORE UPDATE ON model_runs BEGIN SELECT RAISE(ABORT,'injected task save failure'); END;").unwrap();
    assert!(core.call("model.runs.proposal.apply",apply_args(&core,&run)).is_err());
    assert_eq!(core.call("notes.get",json!({"id":old["id"]})).unwrap()["note"]["content"],old["content"]);
    assert_eq!(saved(&core,"rollback"),run);
    assert_eq!(fs::read_to_string(core.paths.notes().join(format!("{}.md",text(&old,"id")))).unwrap(),"Original bytes");
}

#[test]
fn list_filters_and_cursor_keep_modules_separate_and_do_not_return_full_material() {
    let (_temp,core)=crate::test_support::core();
    for index in 0..3 {let run_id=format!("run-{index}");core.call("model.runs.begin",begin_args(&core,&run_id)).unwrap();core.call("model.runs.finish",finish_args(&core,&run_id)).unwrap();}
    let first=core.call("model.runs.list",json!({"workspaceId":crate::workspace_id(&core.root),"module":"notes","limit":2})).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(),2);assert!(first["items"][0].get("request").is_none());
    let second=core.call("model.runs.list",json!({"workspaceId":crate::workspace_id(&core.root),"module":"notes","limit":2,"cursor":first["nextCursor"]})).unwrap();
    assert_eq!(second["items"].as_array().unwrap().len(),1);assert_ne!(second["items"][0]["id"],first["items"][0]["id"]);
    assert!(core.call("model.runs.list",json!({"workspaceId":crate::workspace_id(&core.root),"module":"skills"})).unwrap()["items"].as_array().unwrap().is_empty());
    for index in 0..3 {assert_list_summary(&core,&saved(&core,&format!("run-{index}")));}
}

#[test]
fn list_isolates_damaged_records_and_advances_past_empty_valid_pages_without_repairing_them() {
    let (_temp,core)=crate::test_support::core();
    let workspace=crate::workspace_id(&core.root);
    let timestamp="2026-12-09T12:00:00Z";
    for run_id in ["list-d","list-c","list-b","list-a"] {
        core.call("model.runs.begin",begin_args(&core,run_id)).unwrap();
        core.call("model.runs.finish",finish_args(&core,run_id)).unwrap();
        let mut run=saved(&core,run_id);
        run["updatedAt"]=json!(timestamp);
        if run_id=="list-c" {run["toolTrace"]=json!([{"runId":run_id,"workspaceId":workspace,"callId":"damaged-call","fingerprint":"invalid","token":"private-fixture-value"}]);}
        let raw=if run_id=="list-b" {"{damaged legacy JSON".to_string()}else{run.to_string()};
        core.db.lock().unwrap().execute("UPDATE model_runs SET data=?1,updated_at=?2 WHERE id=?3",params![raw,timestamp,run_id]).unwrap();
    }
    let originals=core.db.lock().unwrap().prepare("SELECT id,data,state,revision FROM model_runs ORDER BY id").unwrap()
        .query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,i64>(3)?))).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
    let first=core.call("model.runs.list",json!({"workspaceId":workspace,"module":"notes","limit":2})).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(),1);
    assert_eq!(first["items"][0]["id"],"list-d");
    assert_eq!(first["items"][0]["state"],"completed");
    assert_eq!(first["readFailures"][0]["id"],"list-c");
    let cursor:Value=serde_json::from_str(text(&first,"nextCursor")).unwrap();
    assert_eq!(cursor,json!({"id":"list-c","updatedAt":timestamp}));
    assert!(!first.to_string().contains("private-fixture-value"));
    let empty=core.call("model.runs.list",json!({"workspaceId":workspace,"module":"notes","limit":1,"cursor":first["nextCursor"]})).unwrap();
    assert!(empty["items"].as_array().unwrap().is_empty());
    assert_eq!(empty["readFailures"][0]["id"],"list-b");
    let last=core.call("model.runs.list",json!({"workspaceId":workspace,"module":"notes","limit":2,"cursor":empty["nextCursor"]})).unwrap();
    assert_eq!(last["items"].as_array().unwrap().len(),1);
    assert_eq!(last["items"][0]["id"],"list-a");
    assert!(last["readFailures"].as_array().unwrap().is_empty());
    assert!(last["nextCursor"].is_null());
    assert!(core.call("model.runs.get",json!({"workspaceId":workspace,"id":"list-c"})).unwrap_err().contains("工具执行回执指纹不一致"));
    assert!(core.call("model.runs.get",json!({"workspaceId":workspace,"id":"list-b"})).unwrap_err().contains("任务记录损坏"));
    let after=core.db.lock().unwrap().prepare("SELECT id,data,state,revision FROM model_runs ORDER BY id").unwrap()
        .query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,i64>(3)?))).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
    assert_eq!(after,originals);
}

fn assert_list_summary(core: &Core, run: &Value) -> Value {
    let listed = core.call("model.runs.list", json!({"workspaceId":crate::workspace_id(&core.root),"module":run["origin"]["module"],"objectId":run["origin"]["objectId"],"projectId":run["origin"]["projectId"]})).unwrap();
    let item = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == run["id"])
        .expect("Real Core list must contain the saved business run");
    assert_eq!(item["workspaceId"], crate::workspace_id(&core.root));
    for key in [
        "id",
        "workspaceId",
        "purpose",
        "state",
        "revision",
        "startedAt",
        "updatedAt",
        "completedAt",
        "active",
    ] {
        assert_eq!(item[key], run[key], "{key}");
    }
    let mut origin = serde_json::Map::new();
    for key in ["module", "objectId", "projectId", "cwd"] {
        assert_eq!(item[key], run["origin"][key], "legacy flat {key}");
        if let Some(value) = run["origin"].get(key) {
            origin.insert(key.into(), value.clone());
        }
    }
    assert_eq!(item["origin"], Value::Object(origin));
    assert_eq!(item["origin"]["module"], run["origin"]["module"]);
    if run["target"].is_object() {
        assert_eq!(item["target"]["kind"], run["target"]["kind"]);
        assert_eq!(item["target"]["mode"], run["target"]["mode"]);
        assert_eq!(item["target"].get("id"), run["target"].get("id"));
        assert!(item["target"]
            .as_object()
            .unwrap()
            .keys()
            .all(|key| ["kind", "mode", "id"].contains(&key.as_str())));
    } else {
        assert!(item["target"].is_null());
    }
    let applied = run["proposal"]["applied"] == true;
    assert_eq!(item["hasProposal"], run["proposal"].is_object());
    assert_eq!(item["applied"], applied);
    assert_eq!(
        item["proposal"],
        if run["proposal"].is_object() {
            json!({"applied":applied})
        } else {
            Value::Null
        }
    );
    assert_eq!(item["model"], run["result"]["model"]);
    assert_eq!(
        item["preview"],
        text(&run["result"], "text")
            .chars()
            .take(200)
            .collect::<String>()
    );
    assert!(item.as_object().unwrap().keys().all(|key| [
        "id",
        "workspaceId",
        "purpose",
        "state",
        "revision",
        "startedAt",
        "updatedAt",
        "completedAt",
        "origin",
        "module",
        "objectId",
        "projectId",
        "cwd",
        "target",
        "model",
        "preview",
        "hasProposal",
        "applied",
        "proposal",
        "active"
    ]
    .contains(&key.as_str())));
    assert!(
        item.to_string().len() < 3000,
        "List must stay a lightweight identity and state summary"
    );
    item.clone()
}

#[test]
fn list_summaries_keep_real_config_and_skill_identities_through_review_and_apply() {
    let (_temp, core) = crate::test_support::core();
    let project = core
        .call("projects.save", json!({"name":"Synthetic list scope"}))
        .unwrap();
    for (module, kind, after) in [
        (
            "templates",
            "template",
            json!({"name":"Synthetic list template","mode":"single","steps":[{"id":"s1","title":"Synthetic stage","prompt":"Read {{evidence}}.","focus":[]}]}),
        ),
        (
            "discovery",
            "research-role",
            json!({"name":"Synthetic list role","question":"Synthetic question","queryGroups":[{"id":"synthetic","label":"Synthetic group","terms":["synthetic"],"weight":1,"minimumQueries":{"OpenAlex":1,"Crossref":1}}]}),
        ),
        (
            "automation",
            "automation-task",
            json!({"name":"Synthetic list task","query":"synthetic","schedule":"manual"}),
        ),
        (
            "skills",
            "skill",
            json!({"files":[{"path":"SKILL.md","operation":"write","expectedFileHash":null,"content":format!("---\nname: synthetic-list-skill\ndescription: Synthetic list regression\n---\n{}","Complete synthetic instructions.\n".repeat(1000))}]}),
        ),
    ] {
        let run_id = format!("list-create-{kind}");
        let mut args = begin_args(&core, &run_id);
        args["origin"] = json!({"module":module,"projectId":project["id"],"cwd":core.root});
        args["target"] = json!({"kind":kind,"mode":"create"});
        args["request"]["prompt"] = json!("Synthetic request material. ".repeat(1000));
        let begun = core.call("model.runs.begin", args).unwrap()["run"].clone();
        let pending = assert_list_summary(&core, &begun);
        assert_eq!(pending["origin"]["objectId"], begun["target"]["id"]);
        assert_eq!(pending["target"]["mode"], "create");
        assert!(!text(&pending["target"], "id").is_empty());
        assert_eq!(pending["active"], true);
        let mut packet = finish_args(&core, &run_id);
        packet["inferenceStarted"] = json!(false);
        packet["result"]["text"] = json!("Synthetic complete answer. ".repeat(1000));
        packet["proposal"] = json!({"kind":kind,"mode":"create","after":after,"explanation":"Synthetic list regression; no model call."});
        let finished = core.call("model.runs.finish", packet).unwrap()["run"].clone();
        assert!(finished["proposal"].is_object(), "{finished}");
        let pending = assert_list_summary(&core, &finished);
        assert_eq!(pending["proposal"], json!({"applied":false}));
        assert_eq!(pending["active"], false);
        let receipt = core.call("model.runs.proposal.apply",json!({"id":run_id,"workspaceId":crate::workspace_id(&core.root),"expectedRevision":finished["revision"],"proposalFingerprint":finished["proposal"]["fingerprint"],"confirmed":true})).unwrap();
        assert_eq!(
            assert_list_summary(&core, &receipt["run"])["proposal"],
            json!({"applied":true})
        );

        if kind != "template" && kind != "skill" {
            continue;
        }
        let object = &receipt["object"];
        let (target, after) = if kind == "skill" {
            let read = core
                .call("skills.read", json!({"id":object["id"],"path":"SKILL.md"}))
                .unwrap();
            (
                json!({"kind":kind,"mode":"update","id":object["id"],"expectedRevision":read["skill"]["revision"],"expectedTreeHash":read["skill"]["treeHash"],"readFiles":[{"path":"SKILL.md","sha256":read["file"]["sha256"],"bytes":read["file"]["bytes"],"textStatus":read["file"]["textStatus"],"text":read["file"]["text"]}]}),
                json!({"files":[{"path":"SKILL.md","operation":"write","expectedFileHash":read["file"]["sha256"],"content":"---\nname: synthetic-list-skill\ndescription: Synthetic updated list regression\n---\nComplete updated synthetic instructions."}]}),
            )
        } else {
            (
                json!({"kind":kind,"mode":"update","id":object["id"],"expectedVersion":object["version"],"expectedFingerprint":object["configFingerprint"],"expectedUpdatedAt":object["updatedAt"]}),
                json!({"name":"Synthetic updated list template"}),
            )
        };
        let update_id = format!("list-update-{kind}");
        let mut args = begin_args(&core, &update_id);
        args["origin"] = json!({"module":module,"objectId":object["id"],"projectId":project["id"],"cwd":core.root});
        args["target"] = target;
        let begun = core.call("model.runs.begin", args).unwrap()["run"].clone();
        let update = assert_list_summary(&core, &begun);
        assert_eq!(update["origin"]["objectId"], object["id"]);
        assert_eq!(update["target"]["id"], object["id"]);
        assert_eq!(update["target"]["mode"], "update");
        let mut packet = finish_args(&core, &update_id);
        packet["inferenceStarted"] = json!(false);
        packet["proposal"] = json!({"kind":kind,"mode":"update","after":after,"explanation":"Synthetic update list regression."});
        let finished = core.call("model.runs.finish", packet).unwrap()["run"].clone();
        assert!(finished["proposal"].is_object(), "{finished}");
        assert_eq!(
            assert_list_summary(&core, &finished)["proposal"],
            json!({"applied":false})
        );
    }
}

#[test]
fn list_summaries_preserve_sparse_legacy_records_and_frozen_workspace_rows() {
    for schema in [2, 3] {
        let temp = tempfile::tempdir().unwrap();
        let old =
            crate::agent_data_compatibility_tests::old_workspace_at_schema(temp.path(), schema);
        let legacy = crate::agent_data_compatibility_tests::legacy_rows(&old);
        drop(old);
        let core = Core::open(temp.path()).unwrap();
        core.call(
            "model.runs.begin",
            begin_args(&core, "legacy-list-discussion"),
        )
        .unwrap();
        core.call(
            "model.runs.finish",
            finish_args(&core, "legacy-list-discussion"),
        )
        .unwrap();
        let mut sparse = saved(&core, "legacy-list-discussion");
        sparse.as_object_mut().unwrap().remove("target");
        sparse.as_object_mut().unwrap().remove("proposal");
        sparse["origin"].as_object_mut().unwrap().remove("cwd");
        sparse["origin"]
            .as_object_mut()
            .unwrap()
            .remove("projectId");
        sparse["legacyExtension"] = json!({"retained":"Original optional v1 data"});
        core.db
            .lock()
            .unwrap()
            .execute(
                "UPDATE model_runs SET data=?1 WHERE id=?2",
                params![sparse.to_string(), "legacy-list-discussion"],
            )
            .unwrap();
        let mut args = begin_args(&core, "legacy-list-note");
        args["target"] = json!({"kind":"note","mode":"create"});
        core.call("model.runs.begin", args).unwrap();
        let mut packet = finish_args(&core, "legacy-list-note");
        packet["proposal"] = json!({"kind":"note","mode":"create","after":{"title":"Synthetic legacy note","content":"Complete synthetic legacy note body."},"explanation":"Synthetic legacy regression."});
        core.call("model.runs.finish", packet).unwrap();
        let originals = ["legacy-list-discussion", "legacy-list-note"].map(|id| {
            core.db
                .lock()
                .unwrap()
                .query_row("SELECT data FROM model_runs WHERE id=?1", [id], |row| {
                    row.get::<_, String>(0)
                })
                .unwrap()
        });
        let discussion = assert_list_summary(&core, &saved(&core, "legacy-list-discussion"));
        assert!(discussion["target"].is_null());
        assert!(discussion["proposal"].is_null());
        assert!(discussion["origin"].get("cwd").is_none());
        assert!(discussion["origin"].get("projectId").is_none());
        let note = assert_list_summary(&core, &saved(&core, "legacy-list-note"));
        assert!(note["target"].get("id").is_none());
        assert_eq!(note["proposal"], json!({"applied":false}));
        assert_eq!(
            crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),
            legacy
        );
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        for (index, id) in ["legacy-list-discussion", "legacy-list-note"]
            .iter()
            .enumerate()
        {
            let run = saved(&reopened, id);
            assert_list_summary(&reopened, &run);
            assert_eq!(
                reopened
                    .db
                    .lock()
                    .unwrap()
                    .query_row("SELECT data FROM model_runs WHERE id=?1", [id], |row| {
                        row.get::<_, String>(0)
                    })
                    .unwrap(),
                originals[index]
            );
        }
        assert_eq!(
            crate::agent_data_compatibility_tests::legacy_rows(&reopened.db.lock().unwrap()),
            legacy
        );
        assert_eq!(
            saved(&reopened, "legacy-list-discussion")["legacyExtension"],
            sparse["legacyExtension"]
        );
    }
}

#[test]
fn project_and_reading_cwd_roundtrip_keep_old_fields_and_refuse_missing_directories() {
    let (temp,core)=crate::test_support::core();
    let project=core.call("projects.save",json!({"name":"With folder","workingDirectory":temp.path()})).unwrap();
    core.call("settings.set",json!({"key":"agentWorkingDirectory","value":temp.path()})).unwrap();
    assert!(core.call("settings.set",json!({"key":"agentWorkingDirectory","value":"relative-folder"})).is_err());
    assert!(core.call("settings.set",json!({"key":"agentWorkingDirectory","value":temp.path().join("missing")})).is_err());
    assert_eq!(core.get_setting("agentWorkingDirectory").unwrap(),Some(json!(temp.path())));
    let saved=core.call("projects.save",json!({"id":project["id"],"expectedUpdatedAt":project["updatedAt"],"description":"Later change"})).unwrap();
    assert_eq!(saved["workingDirectory"],project["workingDirectory"]);
    assert!(core.call("projects.save",json!({"id":saved["id"],"expectedUpdatedAt":saved["updatedAt"],"workingDirectory":temp.path().join("missing")})).is_err());
    assert!(!temp.path().join("missing").exists());
    let session=core.call("reading.create",json!({"title":"Directory snapshot","cwd":temp.path()})).unwrap()["session"].clone();
    let changed=core.call("reading.save",json!({"sessionId":session["id"],"expectedRevision":session["revision"],"draft":"Later draft"})).unwrap()["session"].clone();
    assert_eq!(changed["cwd"],session["cwd"]);
    let provider=json!({"adapter":"app-server","threadId":"same-thread","retention":"retained","confirmedRetention":null,"cwd":temp.path()});
    let changed=core.call("reading.save",json!({"sessionId":session["id"],"expectedRevision":changed["revision"],"providerConversation":provider})).unwrap()["session"].clone();
    drop(core);
    let reopened=Core::open(temp.path()).unwrap();
    assert_eq!(reopened.get_setting("agentWorkingDirectory").unwrap(),Some(json!(temp.path())));
    assert_eq!(reopened.call("reading.get",json!({"sessionId":session["id"]})).unwrap()["session"]["cwd"],session["cwd"]);
    assert_eq!(reopened.call("reading.get",json!({"sessionId":session["id"]})).unwrap()["session"]["providerConversation"],changed["providerConversation"]);
}

#[test]
fn frozen_schema_three_new_table_conflict_rolls_back_and_old_bytes_reopen_after_retry() {
    let temp=tempfile::tempdir().unwrap();
    let old=crate::agent_data_compatibility_tests::old_workspace_at_schema(temp.path(),3);
    let expected=crate::agent_data_compatibility_tests::legacy_rows(&old);
    let note_bytes=fs::read(temp.path().join("vault/notes/note-old.md")).unwrap();
    old.execute_batch("CREATE TABLE model_runs(id TEXT PRIMARY KEY);").unwrap();
    assert!(Core::open(temp.path()).is_err());
    assert_eq!(old.query_row("PRAGMA user_version",[],|row|row.get::<_,i64>(0)).unwrap(),3);
    assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&old),expected);
    assert_eq!(fs::read(temp.path().join("vault/notes/note-old.md")).unwrap(),note_bytes);
    old.execute_batch("DROP TABLE model_runs;").unwrap();drop(old);
    let core=Core::open(temp.path()).unwrap();
    assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),expected);
    assert_eq!(core.call("status",json!({})).unwrap()["schemaVersion"],crate::SCHEMA_VERSION);
    let mut args=begin_args(&core,"new-in-old");args["origin"]["projectId"]=json!("project-old");
    core.call("model.runs.begin",args).unwrap();core.call("model.runs.finish",finish_args(&core,"new-in-old")).unwrap();
    assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),expected);
    drop(core);
    let reopened=Core::open(temp.path()).unwrap();assert_eq!(saved(&reopened,"new-in-old")["result"]["text"],"Derived answer [E1]");
}

#[test]
fn invalid_proposal_saves_complete_answer_and_its_failure_without_touching_notes() {
    let (_temp,core)=crate::test_support::core();
    let old=core.call("notes.save",json!({"title":"Original","content":"Original content"})).unwrap()["note"].clone();
    let mut begin=begin_args(&core,"bad-proposal");begin["origin"]["objectId"]=old["id"].clone();begin["target"]=json!({"kind":"note","mode":"update","id":old["id"],"expectedUpdatedAt":old["updatedAt"]});
    core.call("model.runs.begin",begin).unwrap();
    let mut finish=finish_args(&core,"bad-proposal");finish["proposal"]=json!({"kind":"note","mode":"update","after":{"deleteEverything":true}});
    let done=core.call("model.runs.finish",finish.clone()).unwrap()["run"].clone();
    assert_eq!(done["state"],"completed");assert_eq!(done["result"]["text"],finish["result"]["text"]);assert!(done["proposal"].is_null());assert!(done["result"]["proposalError"].as_str().unwrap().contains("未支持"));
    assert_eq!(core.call("notes.get",json!({"id":old["id"]})).unwrap()["note"]["content"],old["content"]);
    assert_eq!(core.call("model.runs.finish",finish).unwrap()["reused"],true);
}

#[test]
fn changed_sql_identity_or_proposal_body_is_rejected_without_applying_it() {
    let (_temp,core)=crate::test_support::core();
    core.call("model.runs.begin",begin_args(&core,"bad-origin")).unwrap();
    core.db.lock().unwrap().execute("UPDATE model_runs SET module='other' WHERE id='bad-origin'",[]).unwrap();
    assert!(core.call("model.runs.get",json!({"id":"bad-origin","workspaceId":crate::workspace_id(&core.root)})).is_err());
    let mut begin=begin_args(&core,"changed-proposal");begin["target"]=json!({"kind":"note","mode":"create"});core.call("model.runs.begin",begin).unwrap();
    let mut finish=finish_args(&core,"changed-proposal");finish["proposal"]=json!({"kind":"note","mode":"create","after":{"title":"Original proposal","content":"Reviewed"}});
    let original=core.call("model.runs.finish",finish).unwrap()["run"].clone();let mut changed=original.clone();changed["proposal"]["after"]["content"]=json!("Changed after review");
    core.db.lock().unwrap().execute("UPDATE model_runs SET data=?1 WHERE id='changed-proposal'",[changed.to_string()]).unwrap();
    assert!(core.call("model.runs.proposal.apply",apply_args(&core,&original)).is_err());
    assert!(core.call("notes.list",json!({})).unwrap()["items"].as_array().unwrap().is_empty());
    assert_eq!(core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='changed-proposal'",[],|row|row.get::<_,String>(0)).unwrap(),changed.to_string());
}

#[test]
fn interrupted_run_reopens_without_claiming_activity_or_repeating_inference_and_accepts_late_packet() {
    let (temp,core)=crate::test_support::core();let args=begin_args(&core,"interrupted");
    let first=core.call("model.runs.begin",args.clone()).unwrap();assert_eq!(first["run"]["active"],true);assert!(core.busy().unwrap());
    let stored=core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='interrupted'",[],|row|row.get::<_,String>(0)).unwrap();
    assert!(serde_json::from_str::<Value>(&stored).unwrap().get("active").is_none());drop(core);
    let reopened=Core::open(temp.path()).unwrap();let original=saved(&reopened,"interrupted");assert_eq!(original["state"],"running");assert_eq!(original["active"],false);assert!(!reopened.busy().unwrap());
    assert_eq!(reopened.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id='interrupted'",[],|row|row.get::<_,String>(0)).unwrap(),stored);
    let reused=reopened.call("model.runs.begin",args).unwrap();assert_eq!(reused["inferenceAllowed"],false);assert_eq!(reused["run"]["active"],false);assert_eq!(reused["run"]["state"],"running");
    let packet=finish_args(&reopened,"interrupted");let done=reopened.call("model.runs.finish",packet.clone()).unwrap();assert_eq!(done["run"]["active"],false);assert_eq!(done["run"]["result"]["text"],packet["result"]["text"]);
    assert_eq!(reopened.call("model.runs.finish",packet).unwrap()["reused"],true);
}

#[test]
fn optional_user_question_is_preserved_reopened_and_invalid_types_are_rejected() {
    let (temp,core)=crate::test_support::core();
    let mut args=begin_args(&core,"user-question");args["request"]["userQuestion"]=json!("用户原始问题");
    let started=core.call("model.runs.begin",args.clone()).unwrap();
    assert_eq!(started["run"]["request"]["userQuestion"],"用户原始问题");
    assert_eq!(core.call("model.runs.begin",args).unwrap()["inferenceAllowed"],false);
    for (index,value) in [Value::Null,json!(42),json!({"text":"wrong shape"})].into_iter().enumerate() {
        let mut args=begin_args(&core,&format!("invalid-user-question-{index}"));args["request"]["userQuestion"]=value;
        assert!(core.call("model.runs.begin",args).is_err());
    }
    let legacy=core.call("model.runs.begin",begin_args(&core,"question-absent")).unwrap();
    assert!(legacy["run"]["request"].get("userQuestion").is_none());
    drop(core);let reopened=Core::open(temp.path()).unwrap();
    assert_eq!(saved(&reopened,"user-question")["request"]["userQuestion"],"用户原始问题");
    assert!(saved(&reopened,"question-absent")["request"].get("userQuestion").is_none());
}
