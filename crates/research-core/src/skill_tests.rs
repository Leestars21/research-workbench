use crate::{hash, text, Core};
use serde_json::{json, Value};
use std::{fs,path::Path};

fn package(root:&Path,name:&str)->std::path::PathBuf {
    let path=root.join(name);fs::create_dir_all(path.join("empty")).unwrap();fs::create_dir_all(path.join("assets")).unwrap();fs::create_dir_all(path.join("references")).unwrap();
    fs::write(path.join("SKILL.md"),format!("---\r\nname: {name}\r\ndescription: |\r\n  First line\r\n  Second line\r\nmetadata:\r\n  owner: example\r\n---\r\n\r\nComplete instructions.\r\n")).unwrap();
    fs::write(path.join("references/detail.md"),"Complete supporting text.\r\n").unwrap();fs::write(path.join("assets/image.bin"),[0,255,7]).unwrap();path
}
fn preview(core:&Core,path:&Path)->Value {core.call("skills.import.preview",json!({"sourceDir":path})).unwrap()}
fn confirm(core:&Core,preview:&Value,resolution:Value)->Value {
    core.call("skills.import.confirm",json!({"workspaceId":crate::workspace_id(&core.root),"preview":preview["preview"],"previewFingerprint":preview["previewFingerprint"],"resolution":resolution,"confirmed":true})).unwrap()
}
fn read(core:&Core,skill:&Value)->Value {core.call("skills.read",json!({"id":skill["id"]})).unwrap()}

#[test]
fn public_catalog_starts_empty_and_import_keeps_public_fields_and_instructions() {
    let (temp,core)=crate::test_support::core();let list=core.call("skills.list",json!({})).unwrap();
    assert!(list["items"].as_array().unwrap().is_empty());
    assert!(core.call("skills.read",json!({"id":"paper-analysis"})).is_err());
    let source=package(&temp.path().join("sources"),"public-fixture");
    let result=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}));
    let items=core.call("skills.list",json!({})).unwrap();
    assert_eq!(items["items"].as_array().unwrap().len(),1);
    let skill=&result["skill"]; assert_eq!(skill["packageName"],"public-fixture"); assert_eq!(skill["origin"],"imported");
    let result=read(&core,skill); assert!(text(&result,"instructions").contains("Complete instructions."));
    assert_eq!(result["readIdentity"]["revision"],1);
}

#[test]
fn nested_imported_skill_files_restore_and_reopen_with_original_bytes() {
    let (temp,core)=crate::test_support::core();
    let source=package(&temp.path().join("sources"),"public-nested-fixture");
    fs::create_dir_all(source.join("nested")).unwrap();
    let original=b"Original synthetic nested text.\n";
    fs::write(source.join("nested/detail.txt"),original).unwrap();
    let first=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}));
    let skill=&first["skill"];let id=skill["id"].clone();
    let baseline=core.call("skills.read",json!({"id":id})).unwrap();
    assert!(baseline["inventory"].as_array().unwrap().iter().any(|entry|entry["path"]=="nested"&&entry["kind"]=="directory"));
    let original_file=core.call("skills.read",json!({"id":id,"path":"nested/detail.txt"})).unwrap();
    assert_eq!(text(&original_file["file"],"text").as_bytes(),original);
    fs::write(source.join("nested/detail.txt"),b"Changed synthetic text.\n").unwrap();
    let replaced=confirm(&core,&preview(&core,&source),json!({"kind":"replace-user","targetId":id,"expectedRevision":1,"expectedTreeHash":baseline["skill"]["treeHash"]}));
    core.call("skills.versions.restore",json!({"id":id,"fromRevision":1,"expectedRevision":2,"expectedTreeHash":replaced["skill"]["treeHash"],"confirmed":true})).unwrap();
    drop(core);
    let reopened=Core::open(temp.path()).unwrap();
    let restored=reopened.call("skills.read",json!({"id":id,"path":"nested/detail.txt"})).unwrap();
    assert_eq!(restored["manifest"],baseline["manifest"]);
    assert_eq!(restored["file"],original_file["file"]);
    assert_eq!(restored["skill"]["revision"],3);
}

#[test]
fn imported_complete_package_reopens_with_binary_empty_dirs_and_yaml_metadata() {
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");
    let original=fs::read(source.join("SKILL.md")).unwrap();let planned=preview(&core,&source);
    assert_eq!(planned["validation"]["ok"],true);assert_eq!(planned["metadata"]["description"],"First line\nSecond line\n");
    let imported=confirm(&core,&planned,json!({"kind":"create-copy"}));let skill=imported["skill"].clone();
    let result=read(&core,&skill);assert_eq!(text(&result,"instructions").as_bytes(),original);assert_eq!(result["skill"]["metadata"]["metadata"]["owner"],"example");
    let binary=core.call("skills.read",json!({"id":skill["id"],"path":"assets/image.bin"})).unwrap();
    assert_eq!(binary["file"]["textStatus"],"binary");assert!(binary["file"].get("text").is_none());
    assert!(result["inventory"].as_array().unwrap().iter().any(|value|value["path"]=="empty"&&value["kind"]=="directory"));
    drop(core);let reopened=Core::open(temp.path()).unwrap();
    assert_eq!(read(&reopened,&skill)["manifest"],result["manifest"]);assert_eq!(read(&reopened,&skill)["instructions"],result["instructions"]);
}

#[test]
fn preview_detects_source_and_target_changes_without_activating_or_overwriting() {
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");
    let planned=preview(&core,&source);fs::write(source.join("assets/image.bin"),[1,2,3]).unwrap();
    let bad=json!({"preview":planned["preview"],"previewFingerprint":planned["previewFingerprint"],"resolution":{"kind":"create-copy"},"confirmed":true});
    assert!(core.call("skills.import.confirm",bad).is_err());assert_eq!(core.call("skills.list",json!({})).unwrap()["items"].as_array().unwrap().len(),0);
    let planned=preview(&core,&source);let imported=confirm(&core,&planned,json!({"kind":"create-copy"}));let skill=&imported["skill"];
    let stale=preview(&core,&source);
    core.call("skills.versions.restore",json!({"id":skill["id"],"fromRevision":1,"expectedRevision":1,"expectedTreeHash":skill["treeHash"],"confirmed":true})).unwrap();
    assert!(core.call("skills.import.confirm",json!({"preview":stale["preview"],"previewFingerprint":stale["previewFingerprint"],"resolution":{"kind":"replace-user","targetId":skill["id"],"expectedRevision":1,"expectedTreeHash":skill["treeHash"]},"confirmed":true})).is_err());
    assert_eq!(read(&core,skill)["skill"]["revision"],2);
}

#[test]
fn imported_replacement_retains_baseline_and_restore_adds_activation_history() {
    let (temp,core)=crate::test_support::core();
    let source=package(&temp.path().join("sources"),"public-history-fixture");
    let first=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}));
    let id=first["skill"]["id"].clone();
    let baseline=core.call("skills.read",json!({"id":id})).unwrap();
    let original=fs::read_to_string(source.join("SKILL.md")).unwrap();
    fs::write(source.join("SKILL.md"),original.replace("Complete instructions.","Changed public fixture instructions.")).unwrap();
    let replaced=confirm(&core,&preview(&core,&source),json!({"kind":"replace-user","targetId":id,"expectedRevision":1,"expectedTreeHash":baseline["skill"]["treeHash"]}));
    assert_eq!(replaced["skill"]["revision"],2);assert_eq!(replaced["skill"]["origin"],"imported");
    let old=core.call("skills.read",json!({"id":id,"revision":1})).unwrap();assert_eq!(old["instructions"],baseline["instructions"]);
    let restored=core.call("skills.versions.restore",json!({"id":id,"fromRevision":1,"expectedRevision":2,"expectedTreeHash":replaced["skill"]["treeHash"],"confirmed":true})).unwrap();
    assert_eq!(restored["skill"]["revision"],3);assert_eq!(restored["skill"]["treeHash"],baseline["skill"]["treeHash"]);
    let versions=core.call("skills.versions.list",json!({"id":id})).unwrap();assert_eq!(versions["items"].as_array().unwrap().len(),3);
    assert_eq!(versions["items"][0]["sourceRevision"],1);assert_eq!(versions["items"][0]["current"],true);
    assert!(text(&core.call("skills.read",json!({"id":id,"revision":2})).unwrap(),"instructions").contains("Changed public fixture instructions."));
}

#[test]
fn invalid_yaml_and_missing_main_file_never_activate() {
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");
    fs::write(source.join("SKILL.md"),"---\nname: 'bad name'\ndescription: valid\n---\nBody").unwrap();
    let planned=preview(&core,&source);assert_eq!(planned["validation"]["ok"],false);
    assert!(core.call("skills.import.confirm",json!({"preview":planned["preview"],"previewFingerprint":planned["previewFingerprint"],"resolution":{"kind":"create-copy"},"confirmed":true})).is_err());
    assert_eq!(core.call("skills.list",json!({})).unwrap()["items"].as_array().unwrap().len(),0);
    fs::remove_file(source.join("SKILL.md")).unwrap();
    let missing=preview(&core,&source);assert_eq!(missing["validation"]["ok"],false);
    assert!(missing["validation"]["errors"].as_array().unwrap().iter().any(|error|error.as_str().unwrap().contains("文件不存在")));
}

#[test]
fn every_skill_storage_activation_preserves_frozen_schema_two_three_and_actual_four_data() {
    for schema in [2,3,4] {
        let temp=tempfile::tempdir().unwrap();let root=temp.path().join("old");
        let db=if schema<4 {crate::agent_data_compatibility_tests::old_workspace_at_schema(&root,schema)}else{
            fs::create_dir_all(root.join("vault/notes")).unwrap();
            let fixture=include_str!("../tests/fixtures/agent-data-schema-0.1.5-stage-b.sql");
            assert_eq!(hash(fixture.replace("\r\n","\n").as_bytes()),"157fd0023f5e5b28c8b4da4399d6cb60575daad209cb64597af5737acb9c36f9");
            let db=rusqlite::Connection::open(root.join("workbench.sqlite")).unwrap();db.execute_batch(fixture).unwrap();
            db.execute("INSERT INTO notes VALUES('note-old','','Original independent note','Keep original bytes.','old-updated')",[]).unwrap();
            fs::write(root.join("vault/notes/note-old.md"),"Keep original bytes.").unwrap();db
        };
        assert_eq!(db.pragma_query_value(None,"user_version",|row|row.get::<_,i64>(0)).unwrap(),schema);
        let before=crate::agent_data_compatibility_tests::legacy_rows(&db);drop(db);
        let core=Core::open(&root).unwrap();assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),before);
        let source=package(&temp.path().join("sources"),"compat-skill");let imported=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}));
        assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),before);
        core.call("skills.versions.restore",json!({"id":imported["skill"]["id"],"fromRevision":1,"expectedRevision":1,"expectedTreeHash":imported["skill"]["treeHash"],"confirmed":true})).unwrap();
        assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),before);
        let target=update_target(&core,&imported["skill"],&["SKILL.md"]);
        let finished=finished(&core,"compat-skill-run",target.clone(),json!({"files":[{"path":"SKILL.md","operation":"write","expectedFileHash":target["readFiles"][0]["sha256"],"content":"---\nname: compat-skill\ndescription: Compatible edited package\n---\nComplete new local instructions."}]}));
        core.call("model.runs.proposal.apply",apply_args(&core,&finished["run"])).unwrap();
        assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap()),before);
        drop(core);let reopened=Core::open(&root).unwrap();assert_eq!(crate::agent_data_compatibility_tests::legacy_rows(&reopened.db.lock().unwrap()),before);
        assert_eq!(read(&reopened,&imported["skill"])["skill"]["revision"],3);
    }
}

fn begin_args(core:&Core,run_id:&str,target:Value)->Value {
    json!({"id":run_id,"workspaceId":crate::workspace_id(&core.root),"origin":{"module":"skills","objectId":target["id"]},"purpose":"Skill fixture","request":{"prompt":"Produce a reviewed local Skill proposal","route":{"kind":"agent","agentKind":"codex"},"contextRecord":{"fixture":true}},"target":target})
}
fn finished(core:&Core,run_id:&str,target:Value,after:Value)->Value {
    let mode=target["mode"].clone();
    core.call("model.runs.begin",begin_args(core,run_id,target)).unwrap();
    core.call("model.runs.finish",json!({"id":run_id,"workspaceId":crate::workspace_id(&core.root),"expectedRevision":1,"state":"completed","result":{"text":"Fixture proposal; no model inference."},"proposal":{"kind":"skill","mode":mode,"after":after,"explanation":"Complete fixture change"},"inferenceStarted":false})).unwrap()
}
fn update_target(core:&Core,skill:&Value,paths:&[&str])->Value {
    let main=read(core,skill);
    let mut files=Vec::new();
    for path in paths {
        let result=core.call("skills.read",json!({"id":skill["id"],"path":path})).unwrap();
        files.push(json!({"path":path,"sha256":result["file"]["sha256"],"bytes":result["file"]["bytes"],"textStatus":result["file"]["textStatus"],"text":result["file"]["text"]}));
    }
    json!({"kind":"skill","mode":"update","id":skill["id"],"expectedRevision":main["skill"]["revision"],"expectedTreeHash":main["skill"]["treeHash"],"readFiles":files})
}
fn apply_args(core:&Core,run:&Value)->Value {
    json!({"id":run["id"],"workspaceId":crate::workspace_id(&core.root),"expectedRevision":run["revision"],"proposalFingerprint":run["proposal"]["fingerprint"],"confirmed":true})
}
fn proposal_preview(core:&Core,run:&Value)->Value {
    core.call("skills.proposals.preview",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"expectedRunRevision":run["revision"],"proposalFingerprint":run["proposal"]["fingerprint"]})).unwrap()
}

#[test]
fn model_created_skill_requires_review_then_saves_same_stable_identity_and_reopens() {
    let (temp,core)=crate::test_support::core();
    let original_request=begin_args(&core,"create-skill-run",json!({"kind":"skill","mode":"create"}));
    let begin=core.call("model.runs.begin",original_request.clone()).unwrap();let target_id=begin["run"]["target"]["id"].clone();
    assert_eq!(core.call("model.runs.begin",original_request).unwrap()["run"]["target"]["id"],target_id);
    let content="---\nname: generated-skill\ndescription: Created from fixture\n---\nComplete instructions.";
    let finished=core.call("model.runs.finish",json!({"id":"create-skill-run","workspaceId":crate::workspace_id(&core.root),"expectedRevision":1,"state":"completed","result":{"text":"Fixture only"},"proposal":{"kind":"skill","mode":"create","after":{"files":[{"path":"SKILL.md","operation":"write","expectedFileHash":null,"content":content},{"path":"references/detail.md","operation":"write","expectedFileHash":null,"content":"Complete reference."}]},"explanation":"Create package"},"inferenceStarted":false})).unwrap();
    let run=&finished["run"];assert!(run["proposal"].is_object(),"{finished}");
    let planned=proposal_preview(&core,run);assert_eq!(planned["runRevision"],2);assert!(planned["targetRevision"].is_null());assert_eq!(planned["changes"].as_array().unwrap().len(),2);
    assert_eq!(core.call("skills.list",json!({})).unwrap()["items"].as_array().unwrap().len(),0);
    let mut unconfirmed=apply_args(&core,run);unconfirmed["confirmed"]=json!(false);assert!(core.call("model.runs.proposal.apply",unconfirmed).is_err());
    let applied=core.call("model.runs.proposal.apply",apply_args(&core,run)).unwrap();
    assert_eq!(applied["object"]["id"],target_id);assert_eq!(applied["object"]["origin"],"created");assert_eq!(applied["object"]["revision"],1);
    let history=core.call("model.runs.list",json!({"workspaceId":crate::workspace_id(&core.root),"module":"skills","objectId":target_id})).unwrap();
    assert_eq!(history["items"].as_array().unwrap().len(),1);assert_eq!(history["items"][0]["id"],"create-skill-run");
    assert_eq!(core.call("model.runs.proposal.apply",apply_args(&core,run)).unwrap()["reused"],true);
    assert_eq!(read(&core,&applied["object"])["instructions"],content);
    drop(core);let reopened=Core::open(temp.path()).unwrap();
    assert_eq!(read(&reopened,&applied["object"])["instructions"],content);
    assert_eq!(reopened.call("model.runs.get",json!({"workspaceId":crate::workspace_id(&reopened.root),"id":"create-skill-run"})).unwrap()["run"]["proposal"]["applied"],true);
    assert_eq!(reopened.call("model.runs.list",json!({"workspaceId":crate::workspace_id(&reopened.root),"module":"skills","objectId":target_id})).unwrap()["items"].as_array().unwrap().len(),1);
}

#[test]
fn model_update_keeps_unread_binary_empty_directories_and_original_unchanged_text() {
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");
    let skill=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}))["skill"].clone();
    let target=update_target(&core,&skill,&["SKILL.md"]);let content="---\nname: example-skill\ndescription: Updated fixture\n---\nUpdated complete instructions.";
    let finish=finished(&core,"update-skill-run",target.clone(),json!({"files":[{"path":"SKILL.md","operation":"write","expectedFileHash":target["readFiles"][0]["sha256"],"content":content}]}));
    assert!(finish["run"]["proposal"].is_object(),"{finish}");
    let planned=proposal_preview(&core,&finish["run"]);assert_eq!(planned["targetRevision"],1);
    assert!(planned["unchanged"].as_array().unwrap().iter().any(|entry|entry["path"]=="assets/image.bin"&&entry["textStatus"]=="binary"));
    assert!(planned["unchanged"].as_array().unwrap().iter().any(|entry|entry["path"]=="empty"&&entry["kind"]=="directory"));
    let applied=core.call("model.runs.proposal.apply",apply_args(&core,&finish["run"])).unwrap();assert_eq!(applied["object"]["revision"],2);
    assert_eq!(read(&core,&skill)["instructions"],content);
    let previous=core.call("skills.read",json!({"id":skill["id"],"revision":1})).unwrap();assert!(text(&previous,"instructions").contains("Complete instructions."));
    let refs=core.call("skills.read",json!({"id":skill["id"],"path":"references/detail.md"})).unwrap();assert_eq!(refs["file"]["text"],"Complete supporting text.\r\n");
}

#[test]
fn model_cannot_modify_unread_files_binary_or_inject_identity_fields() {
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");
    let skill=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}))["skill"].clone();
    let target=update_target(&core,&skill,&["SKILL.md"]);
    let finish=finished(&core,"unread-run",target,json!({"files":[{"path":"references/detail.md","operation":"write","expectedFileHash":hash(b"Complete supporting text.\r\n"),"content":"Unreviewed change"}]}));
    assert!(finish["run"]["proposal"].is_null());assert!(text(&finish["run"]["result"],"proposalError").contains("尚未读取"));assert_eq!(read(&core,&skill)["skill"]["revision"],1);
    let binary_target=update_target(&core,&skill,&["SKILL.md","assets/image.bin"]);
    assert!(core.call("model.runs.begin",begin_args(&core,"binary-read-run",binary_target)).is_err());
    assert!(core.call("model.runs.begin",begin_args(&core,"injected-create",json!({"kind":"skill","mode":"create","id":"injected"}))).is_err());
}

#[test]
fn stale_skill_target_and_sql_failure_preserve_current_package_and_unapplied_run() {
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");
    let skill=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}))["skill"].clone();
    let target=update_target(&core,&skill,&["SKILL.md"]);let after=json!({"files":[{"path":"SKILL.md","operation":"write","expectedFileHash":target["readFiles"][0]["sha256"],"content":"---\nname: example-skill\ndescription: Updated\n---\nComplete update"}]});
    let finish=finished(&core,"atomic-update",target,after);let original=read(&core,&skill);
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_skill_apply BEFORE UPDATE ON model_runs BEGIN SELECT RAISE(ABORT,'fixture SQL failure'); END;").unwrap();
    assert!(core.call("model.runs.proposal.apply",apply_args(&core,&finish["run"])).is_err());
    assert_eq!(read(&core,&skill)["manifest"],original["manifest"]);assert_eq!(read(&core,&skill)["skill"]["revision"],1);
    assert_eq!(core.call("model.runs.get",json!({"workspaceId":crate::workspace_id(&core.root),"id":"atomic-update"})).unwrap()["run"]["proposal"]["applied"],false);
    core.db.lock().unwrap().execute_batch("DROP TRIGGER fail_skill_apply").unwrap();
    core.call("skills.versions.restore",json!({"id":skill["id"],"fromRevision":1,"expectedRevision":1,"expectedTreeHash":skill["treeHash"],"confirmed":true})).unwrap();
    assert!(core.call("skills.proposals.preview",json!({"workspaceId":crate::workspace_id(&core.root),"runId":"atomic-update","expectedRunRevision":2,"proposalFingerprint":finish["run"]["proposal"]["fingerprint"]})).is_err());
    assert!(core.call("model.runs.proposal.apply",apply_args(&core,&finish["run"])).is_err());assert_eq!(read(&core,&skill)["skill"]["revision"],2);
}

#[test]
fn skill_retained_history_backup_roundtrip_preserves_every_version_and_detects_missing_tree() {
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");
    let skill=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}))["skill"].clone();
    core.call("skills.versions.restore",json!({"id":skill["id"],"fromRevision":1,"expectedRevision":1,"expectedTreeHash":skill["treeHash"],"confirmed":true})).unwrap();
    let refs=crate::skills::retained_trees(&core.db.lock().unwrap()).unwrap();assert_eq!(refs.len(),2);assert_eq!(refs[0].relative_root,refs[1].relative_root);
    let backup=temp.path().join("backup");let receipt=crate::managed_files::backup_trees(&core.paths.vault_dir,&backup,&refs).unwrap();assert_eq!(receipt["uniqueTreeCount"],1);
    let restored=temp.path().join("restored");assert_eq!(crate::managed_files::restore_trees_verified(&restored,&backup,&refs,&receipt).unwrap()["installed"],1);
    for reference in &refs{crate::managed_files::verify_tree(&restored.join(&reference.relative_root),&reference.manifest).unwrap();}
    fs::write(restored.join(&refs[0].relative_root).join("SKILL.md"),"damaged").unwrap();
    assert!(crate::managed_files::restore_trees_verified(&restored,&backup,&refs,&receipt).is_err());
}

#[cfg(windows)]
#[test]
fn skill_source_and_staging_junctions_are_rejected_without_writing_external_directory() {
    fn junction(source:&Path,target:&Path) {
        let quote=|path:&Path|path.to_string_lossy().replace('\'', "''");
        let script=format!("$ErrorActionPreference = 'Stop'\nNew-Item -ItemType Junction -Path '{}' -Target '{}' | Out-Null",quote(source),quote(target));
        let output=std::process::Command::new("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe").args(["-NoProfile","-NonInteractive","-Command",&script]).output().unwrap();
        assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    }
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");let linked=temp.path().join("source-link");
    junction(&linked,&source);assert!(core.call("skills.import.preview",json!({"sourceDir":linked})).is_err());fs::remove_dir(linked).unwrap();
    let planned=preview(&core,&source);let outside=temp.path().join("external");fs::create_dir(&outside).unwrap();
    let staging=core.paths.vault_dir.join(".managed-staging");junction(&staging,&outside);
    assert!(core.call("skills.import.confirm",json!({"preview":planned["preview"],"previewFingerprint":planned["previewFingerprint"],"resolution":{"kind":"create-copy"},"confirmed":true})).is_err());
    assert!(fs::read_dir(&outside).unwrap().next().is_none());assert_eq!(core.call("skills.list",json!({})).unwrap()["items"].as_array().unwrap().len(),0);
    fs::remove_dir(staging).unwrap();
}

#[test]
fn reviewed_file_delete_and_new_text_keep_unmodified_package_bytes_and_can_restore() {
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");
    let skill=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}))["skill"].clone();let original=read(&core,&skill)["instructions"].clone();
    let target=update_target(&core,&skill,&["SKILL.md","references/detail.md"]);
    let old_hash=target["readFiles"].as_array().unwrap().iter().find(|file|file["path"]=="references/detail.md").unwrap()["sha256"].clone();
    let finish=finished(&core,"delete-file-run",target,json!({"files":[{"path":"references/detail.md","operation":"delete","expectedFileHash":old_hash},{"path":"new/nested/reference.md","operation":"write","expectedFileHash":null,"content":"Complete new reference."}]}));
    assert!(finish["run"]["proposal"].is_object(),"{finish}");let planned=proposal_preview(&core,&finish["run"]);
    assert_eq!(planned["changes"][0]["operation"],"delete");assert!(planned["changes"][0]["after"].is_null());
    let applied=core.call("model.runs.proposal.apply",apply_args(&core,&finish["run"])).unwrap();
    assert_eq!(read(&core,&skill)["instructions"],original);
    assert!(core.call("skills.read",json!({"id":skill["id"],"path":"references/detail.md"})).is_err());
    assert_eq!(core.call("skills.read",json!({"id":skill["id"],"path":"new/nested/reference.md"})).unwrap()["file"]["text"],"Complete new reference.");
    core.call("skills.versions.restore",json!({"id":skill["id"],"fromRevision":1,"expectedRevision":2,"expectedTreeHash":applied["object"]["treeHash"],"confirmed":true})).unwrap();
    assert_eq!(core.call("skills.read",json!({"id":skill["id"],"path":"references/detail.md"})).unwrap()["file"]["text"],"Complete supporting text.\r\n");
}

#[test]
fn two_instances_serialize_skill_replacement_and_apply_one_immutable_activation() {
    use std::sync::{Arc,Barrier};
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");
    let skill=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}))["skill"].clone();
    let second=Core::open(temp.path()).unwrap();
    fs::write(source.join("SKILL.md"),"---\nname: example-skill\ndescription: Replacement\n---\nComplete replacement.").unwrap();
    let first_preview=preview(&core,&source);let second_preview=preview(&second,&source);
    let barrier=Arc::new(Barrier::new(2));
    let args=|plan:&Value|json!({"preview":plan["preview"],"previewFingerprint":plan["previewFingerprint"],"resolution":{"kind":"replace-user","targetId":skill["id"],"expectedRevision":1,"expectedTreeHash":skill["treeHash"]},"confirmed":true});
    let first_args=args(&first_preview);let second_args=args(&second_preview);
    let (first,second)=std::thread::scope(|scope|{
        let b=barrier.clone();let first_core=&core;let first=scope.spawn(move ||{b.wait();first_core.call("skills.import.confirm",first_args)});
        let b=barrier.clone();let other_core=&second;let second=scope.spawn(move ||{b.wait();other_core.call("skills.import.confirm",second_args)});
        (first.join().unwrap(),second.join().unwrap())
    });
    assert_eq!(usize::from(first.is_ok())+usize::from(second.is_ok()),1);assert_eq!(read(&core,&skill)["skill"]["revision"],2);
    let target=update_target(&core,&skill,&["SKILL.md"]);
    let finish=finished(&core,"concurrent-apply",target.clone(),json!({"files":[{"path":"SKILL.md","operation":"write","expectedFileHash":target["readFiles"][0]["sha256"],"content":"---\nname: example-skill\ndescription: Applied once\n---\nComplete reviewed change."}]}));
    let second_core=Core::open(temp.path()).unwrap();let barrier=Arc::new(Barrier::new(2));let args=apply_args(&core,&finish["run"]);
    let (first,second)=std::thread::scope(|scope|{
        let b=barrier.clone();let a=args.clone();let first_core=&core;let first=scope.spawn(move ||{b.wait();first_core.call("model.runs.proposal.apply",a)});
        let b=barrier.clone();let a=args.clone();let other_core=&second_core;let second=scope.spawn(move ||{b.wait();other_core.call("model.runs.proposal.apply",a)});
        (first.join().unwrap().unwrap(),second.join().unwrap().unwrap())
    });
    assert_ne!(first["reused"],second["reused"]);assert_eq!(read(&core,&skill)["skill"]["revision"],3);
    assert_eq!(core.call("skills.versions.list",json!({"id":skill["id"]})).unwrap()["items"].as_array().unwrap().len(),3);
}

#[test]
fn custom_vault_reopens_skill_registry_and_retained_file_paths_at_original_location() {
    let temp=tempfile::tempdir().unwrap();let root=temp.path().join("workspace");let vault=temp.path().join("custom-vault");
    fs::create_dir(&root).unwrap();
    let paths=crate::workspaces::CorePaths::configured(&root,&json!({"vaultDir":vault})).unwrap();
    crate::workspaces::atomic_json(&root.join(".research-workbench.json"),&json!({"schemaVersion":1,"id":"workspace-skill-custom","name":"Custom","paths":paths.describe()})).unwrap();
    let core=Core::open(&root).unwrap();let source=package(&temp.path().join("sources"),"example-skill");
    let skill=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}))["skill"].clone();
    let refs=crate::skills::retained_trees(&core.db.lock().unwrap()).unwrap();assert_eq!(refs.len(),1);
    assert!(vault.join(&refs[0].relative_root).join("assets/image.bin").is_file());assert!(!root.join("vault/skills").exists());
    let original=read(&core,&skill);drop(core);let reopened=Core::open(&root).unwrap();assert_eq!(reopened.paths.vault_dir,vault);
    assert_eq!(read(&reopened,&skill)["manifest"],original["manifest"]);assert_eq!(read(&reopened,&skill)["instructions"],original["instructions"]);
}

fn complete_package_bytes(root:&Path)->(crate::managed_files::TreeManifest,std::collections::BTreeMap<String,Vec<u8>>) {
    let limits=crate::managed_files::TreeLimits{max_entries:10_000,max_depth:32,max_total_bytes:256*1024*1024,max_file_bytes:64*1024*1024};
    let tree=crate::managed_files::scan_tree(root,&limits).unwrap();
    let bytes=tree.entries.iter().filter(|entry|entry.kind==crate::managed_files::EntryKind::File).map(|entry|{
        let path=crate::managed_files::safe_relative_path(&entry.relative_path).unwrap();
        (entry.relative_path.clone(),fs::read(root.join(path)).unwrap())
    }).collect();
    (tree,bytes)
}

#[test]
fn skill_preview_and_confirmation_reject_staging_overlap_without_changing_any_source_bytes() {
    for source_is_vault in [false,true] {
        let (temp,core)=crate::test_support::core();
        let fixture=package(&temp.path().join("sources"),"example-skill");
        let planned=preview(&core,&fixture);
        let source=if source_is_vault {
            fs::write(core.paths.vault_dir.join("SKILL.md"),fs::read(fixture.join("SKILL.md")).unwrap()).unwrap();
            core.paths.vault_dir.clone()
        }else {
            let source=core.paths.vault_dir.join(".managed-staging");
            fs::rename(&fixture,&source).unwrap();source
        };
        let before=complete_package_bytes(&source);
        assert!(core.call("skills.import.preview",json!({"sourceDir":source})).is_err());
        let mut supplied=planned["preview"].clone();
        supplied["sourceDir"]=json!(source);
        supplied["manifest"]=serde_json::to_value(&before.0).unwrap();
        supplied["sourceTreeHash"]=json!(before.0.tree_hash);
        assert!(core.call("skills.import.confirm",json!({"preview":supplied,"previewFingerprint":crate::model_runs::fingerprint(&supplied),"resolution":{"kind":"create-copy"},"confirmed":true})).is_err());
        assert_eq!(complete_package_bytes(&source),before);
        assert_eq!(core.call("skills.list",json!({})).unwrap()["items"].as_array().unwrap().len(),0);
        drop(core);let reopened=Core::open(temp.path()).unwrap();
        assert_eq!(complete_package_bytes(&source),before);
        assert_eq!(reopened.call("skills.list",json!({})).unwrap()["items"].as_array().unwrap().len(),0);
    }
}

#[test]
fn repeated_skill_restore_keeps_all_retained_bytes_and_removes_only_successful_staging_copies() {
    let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"example-skill");
    let source_before=complete_package_bytes(&source);
    let skill=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}))["skill"].clone();
    let target=update_target(&core,&skill,&["SKILL.md"]);
    let finish=finished(&core,"restore-cleanup-run",target.clone(),json!({"files":[{"path":"SKILL.md","operation":"write","expectedFileHash":target["readFiles"][0]["sha256"],"content":"---\nname: example-skill\ndescription: Version two\n---\nComplete edited instructions."}]}));
    let mut active=core.call("model.runs.proposal.apply",apply_args(&core,&finish["run"])).unwrap()["object"].clone();
    let retained=crate::skills::retained_trees(&core.db.lock().unwrap()).unwrap();
    let before=retained.iter().map(|entry|(entry.relative_root.clone(),complete_package_bytes(&core.paths.vault_dir.join(&entry.relative_root)))).collect::<std::collections::BTreeMap<_,_>>();
    let staging=core.paths.vault_dir.join(".managed-staging");
    let unrelated=staging.join("keep-unrelated");fs::create_dir(&unrelated).unwrap();fs::write(unrelated.join("keep.bin"),[3,0,255]).unwrap();
    let unrelated_before=complete_package_bytes(&unrelated);
    for _ in 0..3 {
        active=core.call("skills.versions.restore",json!({"id":skill["id"],"fromRevision":1,"expectedRevision":active["revision"],"expectedTreeHash":active["treeHash"],"confirmed":true})).unwrap()["skill"].clone();
        let mut children=fs::read_dir(&staging).unwrap().map(|entry|entry.unwrap().file_name()).collect::<Vec<_>>();children.sort();
        assert_eq!(children,vec![std::ffi::OsString::from("keep-unrelated")]);
        assert_eq!(complete_package_bytes(&unrelated),unrelated_before);
        assert_eq!(complete_package_bytes(&source),source_before);
        for (root,bytes) in &before {assert_eq!(&complete_package_bytes(&core.paths.vault_dir.join(root)),bytes);}
    }
    assert_eq!(active["revision"],5);
    drop(core);let reopened=Core::open(temp.path()).unwrap();
    assert_eq!(read(&reopened,&skill)["skill"]["revision"],5);
    assert_eq!(reopened.call("skills.versions.list",json!({"id":skill["id"]})).unwrap()["items"].as_array().unwrap().len(),5);
    for revision in 1..=5 {assert!(reopened.call("skills.read",json!({"id":skill["id"],"revision":revision})).is_ok());}
    for (root,bytes) in &before {assert_eq!(&complete_package_bytes(&reopened.paths.vault_dir.join(root)),bytes);}
    assert_eq!(complete_package_bytes(&unrelated),unrelated_before);
    assert_eq!(complete_package_bytes(&source),source_before);
}

fn raw_skill_rows(db:&rusqlite::Connection,table:&str)->Vec<Vec<rusqlite::types::Value>> {
    let sql=match table {
        "skill_packages"=>"SELECT * FROM skill_packages ORDER BY id",
        "skill_versions"=>"SELECT * FROM skill_versions ORDER BY skill_id,revision",
        _=>panic!("Unexpected fixture table"),
    };
    let mut statement=db.prepare(sql).unwrap();let count=statement.column_count();
    statement.query_map([],|row|(0..count).map(|index|row.get(index)).collect::<Result<Vec<_>,_>>()).unwrap().collect::<Result<Vec<_>,_>>().unwrap()
}

#[test]
fn retained_skill_trees_reject_partial_schema_instead_of_returning_legacy_empty_trees() {
    let empty=rusqlite::Connection::open_in_memory().unwrap();assert!(crate::skills::retained_trees(&empty).unwrap().is_empty());
    for missing in ["skill_versions","skill_packages"] {
        let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"schema-fixture");
        confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}));
        let vault_before=complete_package_bytes(&core.paths.vault_dir);
        let db=core.db.lock().unwrap();
        db.execute_batch(if missing=="skill_versions"{"DROP TABLE skill_versions"}else{"DROP TABLE skill_packages"}).unwrap();
        let remaining=if missing=="skill_versions"{"skill_packages"}else{"skill_versions"};
        let before=raw_skill_rows(&db,remaining);
        assert_eq!(crate::skills::retained_trees(&db).unwrap_err(),"Skill 存储结构不完整。");
        assert_eq!(raw_skill_rows(&db,remaining),before);
        assert_eq!(complete_package_bytes(&core.paths.vault_dir),vault_before);
    }
}

#[test]
fn retained_skill_trees_reject_future_and_malformed_records_without_rewriting_rows_or_package_bytes() {
    for mutation in ["future-registry","future-version","future-manifest","version-identity","source-revision"] {
        let (temp,core)=crate::test_support::core();let source=package(&temp.path().join("sources"),"record-fixture");
        let skill=confirm(&core,&preview(&core,&source),json!({"kind":"create-copy"}))["skill"].clone();
        let legacy_note=core.call("notes.save",json!({"title":"Original legacy note","content":"Keep every original note byte."})).unwrap();
        let vault_before=complete_package_bytes(&core.paths.vault_dir);
        let expected_error={
            let db=core.db.lock().unwrap();
            let table=if mutation=="future-registry"{"skill_packages"}else{"skill_versions"};
            let column=if mutation=="future-manifest"{"manifest"}else{"data"};
            let sql=match (table,column) {("skill_packages",_)=>"SELECT data FROM skill_packages WHERE id=?1",(_,"manifest")=>"SELECT manifest FROM skill_versions WHERE skill_id=?1 AND revision=1",_=>"SELECT data FROM skill_versions WHERE skill_id=?1 AND revision=1"};
            let raw:String=db.query_row(sql,[text(&skill,"id")],|row|row.get(0)).unwrap();let mut value:Value=serde_json::from_str(&raw).unwrap();
            let expected=match mutation {
                "future-registry"=>{value["version"]=json!(99);"Skill 注册表身份或版本不一致。"},
                "future-version"=>{value["version"]=json!(99);"Skill 版本身份或格式不一致，原版本已保留。"},
                "future-manifest"=>{value["formatVersion"]=json!(99);"文件包格式较新或损坏，当前版本已保留。"},
                "version-identity"=>{value["id"]=json!("another-skill");"Skill 版本身份或格式不一致，原版本已保留。"},
                "source-revision"=>{value["sourceRevision"]=json!(99);"Skill 版本身份或格式不一致，原版本已保留。"},
                _=>unreachable!(),
            };
            let update=match (table,column) {("skill_packages",_)=>"UPDATE skill_packages SET data=?2 WHERE id=?1",(_,"manifest")=>"UPDATE skill_versions SET manifest=?2 WHERE skill_id=?1 AND revision=1",_=>"UPDATE skill_versions SET data=?2 WHERE skill_id=?1 AND revision=1"};
            db.execute(update,rusqlite::params![text(&skill,"id"),value.to_string()]).unwrap();expected
        };
        let before={let db=core.db.lock().unwrap();(raw_skill_rows(&db,"skill_packages"),raw_skill_rows(&db,"skill_versions"))};
        {
            let db=core.db.lock().unwrap();assert_eq!(crate::skills::retained_trees(&db).unwrap_err(),expected_error,"{mutation}");
            assert_eq!((raw_skill_rows(&db,"skill_packages"),raw_skill_rows(&db,"skill_versions")),before);
        }
        assert_eq!(complete_package_bytes(&core.paths.vault_dir),vault_before);
        assert_eq!(core.call("notes.list",json!({})).unwrap()["items"][0]["id"],legacy_note["note"]["id"]);
        drop(core);let reopened=Core::open(temp.path()).unwrap();
        let db=reopened.db.lock().unwrap();assert_eq!(crate::skills::retained_trees(&db).unwrap_err(),expected_error,"{mutation}");
        assert_eq!((raw_skill_rows(&db,"skill_packages"),raw_skill_rows(&db,"skill_versions")),before);
        assert_eq!(complete_package_bytes(&reopened.paths.vault_dir),vault_before);
    }
}
