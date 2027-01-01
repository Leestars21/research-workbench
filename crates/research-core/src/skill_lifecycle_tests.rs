use crate::{text, Core};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
};

fn package(root: &Path) -> std::path::PathBuf {
    let path = root.join("complete-skill");
    fs::create_dir_all(path.join("scripts")).unwrap();
    fs::create_dir_all(path.join("assets")).unwrap();
    fs::create_dir_all(path.join("empty")).unwrap();
    fs::write(path.join("SKILL.md"),"---\nname: complete-skill\ndescription: A complete package\nlicense: MIT\n---\nOriginal instructions.\n").unwrap();
    fs::write(path.join("scripts/check.py"), "print('original')\n").unwrap();
    fs::write(path.join("assets/a.bin"), [0, 255, 3]).unwrap();
    path
}
fn preview(core: &Core, source: Value) -> Value {
    core.call("skills.import.preview", json!({"source":source}))
        .unwrap()
}
fn confirm(core: &Core, preview: &Value, kind: &str) -> Value {
    core.call("skills.import.confirm",json!({"preview":preview["preview"],"previewFingerprint":preview["previewFingerprint"],"resolution":{"kind":kind},"confirmed":true})).unwrap()
}
fn guard(skill: &Value) -> Value {
    json!({"id":skill["id"],"expectedRevision":skill["revision"],"expectedTreeHash":skill["treeHash"]})
}
#[test]
fn dynamic_adapter_relations_are_frozen_for_upstream_review_and_rechecked_before_confirmation() {
    for shared in [false, true] {
        let (temp, core) = crate::test_support::core();
        let source = package(&temp.path().join("dynamic-upstream"));
        let adapter_source = package(&temp.path().join("dynamic-adapter"));
        fs::write(adapter_source.join("SKILL.md"), "---\nname: independent-adapter\ndescription: Independent adapter\n---\nAdaptation instructions.\n").unwrap();
        let imported = confirm(&core, &preview(&core, json!({"kind":if shared{"codex"}else{"directory"},"path":source,"mode":if shared{"shared"}else{"managed"}})), if shared{"register-shared"}else{"create-copy"});
        let first = &imported["skill"];
        let adapter = confirm(&core, &preview(&core, json!({"kind":"directory","path":adapter_source})), "create-copy");
        let save_relation = |note: &str| {
            let mut args = guard(first);
            args["adapter"] = json!({"skillId":adapter["skill"]["id"],"note":note});
            args["confirmed"] = json!(true);
            core.call("skills.adapter.save", args).unwrap()["adapter"].clone()
        };
        let relation = save_relation("first relation");
        assert_eq!(core.call("skills.read", json!({"id":first["id"]})).unwrap()["skill"]["adapter"], relation);
        fs::write(source.join("scripts/check.py"), "print('upstream changed')\n").unwrap();
        let update = core.call("skills.upstream.check", guard(first)).unwrap();
        assert_eq!(update["updatePreview"]["adapter"], relation);
        let read_args = json!({"updatePreview":update["updatePreview"],"updateFingerprint":update["updateFingerprint"],"path":"scripts/check.py"});
        assert_eq!(core.call("skills.upstream.read", read_args.clone()).unwrap()["comparison"]["after"]["text"], "print('upstream changed')\n");
        let changed_relation = save_relation("review changed relation");
        assert_ne!(changed_relation, relation);
        assert!(core.call("skills.upstream.read", read_args).unwrap_err().contains("适配关系已变化"));
        assert!(core.call("skills.upstream.confirm", json!({"updatePreview":update["updatePreview"],"updateFingerprint":update["updateFingerprint"],"resolution":"replace","confirmed":true})).unwrap_err().contains("适配关系已变化"));
        assert_eq!(core.call("skills.versions.list", json!({"id":first["id"]})).unwrap()["items"].as_array().unwrap().len(), 1);
        let refreshed = core.call("skills.upstream.check", guard(first)).unwrap();
        assert_eq!(refreshed["updatePreview"]["adapter"], changed_relation);
        let accepted = core.call("skills.upstream.confirm", json!({"updatePreview":refreshed["updatePreview"],"updateFingerprint":refreshed["updateFingerprint"],"resolution":"replace","confirmed":true})).unwrap();
        assert_eq!(accepted["skill"]["revision"], 2);
        assert_eq!(accepted["skill"]["adapter"], changed_relation);
        assert_eq!(core.call("skills.read", json!({"id":first["id"]})).unwrap()["skill"]["adapter"], changed_relation);
        assert_eq!(fs::read(adapter_source.join("scripts/check.py")).unwrap(), b"print('original')\n");
        assert_eq!(fs::read(source.join("scripts/check.py")).unwrap(), b"print('upstream changed')\n");
    }
}
#[test]
fn adapter_save_rechecks_optional_candidate_and_previous_relation_guards_in_transaction() {
    for shared in [false, true] {
        let (temp, core) = crate::test_support::core();
        let source = package(&temp.path().join("guarded-upstream"));
        let adapter_source = package(&temp.path().join("guarded-adapter"));
        let imported = confirm(&core, &preview(&core, json!({"kind":if shared{"codex"}else{"directory"},"path":source,"mode":if shared{"shared"}else{"managed"}})), if shared{"register-shared"}else{"create-copy"});
        let upstream = &imported["skill"];
        let adapted = confirm(&core, &preview(&core, json!({"kind":"directory","path":adapter_source})), "create-copy")["skill"].clone();
        let mut request = guard(upstream);
        request["adapter"] = json!({"skillId":adapted["id"],"expectedRevision":adapted["revision"],"expectedTreeHash":adapted["treeHash"],"note":"first"});
        request["expectedAdapter"] = Value::Null;
        request["confirmed"] = json!(true);
        let first = core.call("skills.adapter.save", request.clone()).unwrap()["adapter"].clone();
        assert!(core.call("skills.adapter.save", request.clone()).unwrap_err().contains("适配关系已变化"));
        request["expectedAdapter"] = first.clone();
        request["adapter"]["note"] = json!("second");
        let second = core.call("skills.adapter.save", request.clone()).unwrap()["adapter"].clone();
        assert!(core.call("skills.adapter.save", request.clone()).unwrap_err().contains("适配关系已变化"));
        let file = core.call("skills.read", json!({"id":adapted["id"],"path":"scripts/check.py"})).unwrap();
        let mut edit = guard(&adapted);
        edit["path"] = json!("scripts/check.py"); edit["expectedFileHash"] = file["file"]["sha256"].clone(); edit["content"] = json!("print('private adapter changed')\n");
        let planned = core.call("skills.files.edit.preview", edit).unwrap();
        let changed = core.call("skills.files.edit.confirm", json!({"editPreview":planned["editPreview"],"editFingerprint":planned["editFingerprint"],"confirmed":true})).unwrap()["skill"].clone();
        request["expectedAdapter"] = second.clone();
        assert!(core.call("skills.adapter.save", request.clone()).unwrap_err().contains("适配候选版本"));
        let mut hash_only = request.clone(); hash_only["adapter"].as_object_mut().unwrap().remove("expectedRevision");
        assert!(core.call("skills.adapter.save", hash_only).unwrap_err().contains("适配候选版本"));
        let mut revision_only = request.clone(); revision_only["adapter"].as_object_mut().unwrap().remove("expectedTreeHash");
        assert!(core.call("skills.adapter.save", revision_only).unwrap_err().contains("适配候选版本"));
        assert_eq!(core.call("skills.read", json!({"id":upstream["id"]})).unwrap()["skill"]["adapter"], second);
        request["adapter"]["expectedRevision"] = changed["revision"].clone();
        request["adapter"]["expectedTreeHash"] = changed["treeHash"].clone();
        let fresh = core.call("skills.adapter.save", request).unwrap()["adapter"].clone();
        assert_eq!(fresh["revision"], changed["revision"]); assert_eq!(fresh["treeHash"], changed["treeHash"]);
        let mut legacy = guard(upstream);
        legacy["adapter"] = json!({"skillId":changed["id"],"note":"legacy optional guards omitted"}); legacy["confirmed"] = json!(true);
        let legacy_relation = core.call("skills.adapter.save", legacy).unwrap()["adapter"].clone();
        let upstream_id = upstream["id"].clone();
        assert_eq!(fs::read(source.join("scripts/check.py")).unwrap(), b"print('original')\n");
        assert_eq!(fs::read(adapter_source.join("scripts/check.py")).unwrap(), b"print('original')\n");
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        assert_eq!(reopened.call("skills.read", json!({"id":upstream_id})).unwrap()["skill"]["adapter"], legacy_relation);
    }
}

#[test]
fn skill_reads_keep_actual_dependency_and_permission_metadata_for_all_saved_versions() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("dependency-source"));
    fs::write(source.join("SKILL.md"), "---\nname: complete-skill\ndescription: Complete\nallowed-tools: [Read, WebFetch]\n---\nInstructions.\n").unwrap();
    let original = b"numpy==2.0\n";
    fs::write(source.join("requirements.txt"), original).unwrap();
    let planned = preview(&core, json!({"kind":"directory","path":source}));
    let imported = confirm(&core, &planned, "create-copy");
    let first = &imported["skill"];
    let read = core.call("skills.read", json!({"id":first["id"],"path":"requirements.txt"})).unwrap();
    assert_eq!(read["dependencies"], planned["dependencies"]);
    assert_eq!(read["permissions"], planned["permissions"]);
    assert_eq!(read["permissions"]["declaredTools"], json!(["Read", "WebFetch"]));
    assert_eq!(read["permissions"]["scriptFiles"], json!(["scripts/check.py"]));
    let mut edit = guard(first);
    edit["path"] = json!("requirements.txt"); edit["expectedFileHash"] = read["file"]["sha256"].clone(); edit["content"] = json!("numpy==2.1\n");
    let changed = core.call("skills.files.edit.preview", edit).unwrap();
    let saved = core.call("skills.files.edit.confirm", json!({"editPreview":changed["editPreview"],"editFingerprint":changed["editFingerprint"],"confirmed":true})).unwrap();
    assert_eq!(core.call("skills.read", json!({"id":first["id"],"revision":1})).unwrap()["dependencies"], read["dependencies"]);
    assert_eq!(core.call("skills.read", json!({"id":first["id"],"revision":saved["skill"]["revision"]})).unwrap()["dependencies"]["manifests"][0]["content"], "numpy==2.1\n");
    let shared = confirm(&core, &preview(&core, json!({"kind":"codex","path":source,"mode":"shared"})), "register-shared");
    let shared_read = core.call("skills.read", json!({"id":shared["skill"]["id"]})).unwrap();
    assert_eq!(shared_read["dependencies"], read["dependencies"]);
    assert_eq!(shared_read["permissions"], read["permissions"]);
    assert!(core.call("skills.read", json!({"id":"deep-research"})).is_err());
    assert!(shared_read["dependencies"]["manifests"].is_array());
    assert_eq!(shared_read["permissions"]["scriptsExecuted"], false);
    assert_eq!(fs::read(source.join("requirements.txt")).unwrap(), original);
    assert_eq!(fs::read(source.join("scripts/check.py")).unwrap(), b"print('original')\n");
}
#[test]
fn shared_lifecycle_previews_survive_read_rejection_and_refuse_stale_versions() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("lifecycle-source"));
    let shared = confirm(&core, &preview(&core, json!({"kind":"codex","path":source,"mode":"shared"})), "register-shared");
    let first = &shared["skill"];
    fs::write(source.join("scripts/check.py"), "print('changed')\n").unwrap();
    assert!(core.call("skills.read", json!({"id":first["id"]})).is_err());
    let update = core.call("skills.upstream.check", guard(first)).unwrap();
    let remove = core.call("skills.registration.remove.preview", guard(first)).unwrap();
    assert_eq!(remove["preview"]["expectedRevision"], first["revision"]);
    let rebound = core.call("skills.upstream.confirm", json!({"updatePreview":update["updatePreview"],"updateFingerprint":update["updateFingerprint"],"resolution":"replace","confirmed":true})).unwrap();
    let second = &rebound["skill"];
    assert_eq!(second["revision"], 2);
    assert!(core.call("skills.upstream.check", guard(first)).is_err());
    assert!(core.call("skills.registration.remove.preview", guard(first)).is_err());
    assert!(core.call("skills.registration.remove.confirm", json!({"preview":remove["preview"],"previewFingerprint":remove["previewFingerprint"],"confirmed":true})).is_err());
    let missing = source.with_extension("missing"); fs::rename(&source, &missing).unwrap();
    assert!(core.call("skills.read", json!({"id":second["id"]})).is_err());
    assert!(core.call("skills.upstream.check", guard(second)).is_err());
    let remove_missing = core.call("skills.registration.remove.preview", guard(second)).unwrap();
    assert_eq!(remove_missing["preview"]["expectedTreeHash"], second["treeHash"]);
    core.call("skills.registration.remove.confirm", json!({"preview":remove_missing["preview"],"previewFingerprint":remove_missing["previewFingerprint"],"confirmed":true})).unwrap();
    assert_eq!(fs::read(missing.join("scripts/check.py")).unwrap(), b"print('changed')\n");
}
fn execution_begin(core: &Core, skill: &Value, run_id: &str) -> Value {
    json!({"workspaceId":crate::workspace_id(&core.root),"id":run_id,"origin":{"module":"skills","objectId":skill["id"]},"purpose":"Execute synthetic Skill","request":{"prompt":"Complete frozen instructions","route":{"kind":"agent"},"skillExecution":{"id":skill["id"],"revision":skill["revision"],"treeHash":skill["treeHash"]}}})
}
#[test]
fn model_run_skill_execution_rechecks_state_and_keeps_completed_history_reusable() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("execution-source"));
    let registered = confirm(&core, &preview(&core, json!({"kind":"codex","path":source,"mode":"shared"})), "register-shared");
    let skill = &registered["skill"];
    let original = execution_begin(&core, skill, "original-execution");
    let begun = core.call("model.runs.begin", original.clone()).unwrap();
    assert_eq!(begun["run"]["request"]["skillExecution"], original["request"]["skillExecution"]);
    core.call("model.runs.finish", json!({"workspaceId":original["workspaceId"],"id":original["id"],"expectedRevision":1,"state":"completed","inferenceStarted":true,"result":{"text":"Synthetic saved answer","route":"agent","model":"fixture","truncated":false,"elapsedMs":1}})).unwrap();
    let completed = core.call("model.runs.get", json!({"workspaceId":original["workspaceId"],"id":original["id"]})).unwrap()["run"].clone();
    core.put_setting("skillDisabled", &json!({(text(skill,"id")):true})).unwrap();
    assert!(core.call("model.runs.begin", execution_begin(&core,skill,"disabled-execution")).unwrap_err().contains("停用"));
    assert_eq!(core.call("model.runs.begin", original.clone()).unwrap()["inferenceAllowed"], false);
    core.put_setting("skillDisabled", &json!({})).unwrap();
    fs::write(source.join("scripts/check.py"), "changed external source\n").unwrap();
    assert!(core.call("model.runs.begin", execution_begin(&core,skill,"changed-execution")).is_err());
    assert_eq!(core.call("model.runs.begin", original.clone()).unwrap()["inferenceAllowed"], false);
    fs::write(source.join("scripts/check.py"), "print('original')\n").unwrap();
    let removed = core.call("skills.registration.remove.preview", guard(skill)).unwrap();
    core.call("skills.registration.remove.confirm", json!({"preview":removed["preview"],"previewFingerprint":removed["previewFingerprint"],"confirmed":true})).unwrap();
    assert!(core.call("model.runs.begin", execution_begin(&core,skill,"removed-execution")).unwrap_err().contains("移除"));
    assert_eq!(core.call("model.runs.begin", original.clone()).unwrap()["inferenceAllowed"], false);
    assert_eq!(core.call("model.runs.get",json!({"workspaceId":original["workspaceId"],"id":original["id"]})).unwrap()["run"], completed);
    assert_eq!(fs::read(source.join("scripts/check.py")).unwrap(), b"print('original')\n");
    assert!(!core.busy().unwrap());
}
#[test]
fn model_run_skill_execution_rejects_missing_source_stale_or_mismatched_binding() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("execution-source"));
    let registered = confirm(&core, &preview(&core, json!({"kind":"codex","path":source,"mode":"shared"})), "register-shared");
    let skill = &registered["skill"];
    for change in ["id", "revision", "treeHash", "origin", "nested", "missing"] {
        let mut args = execution_begin(&core, skill, &format!("invalid-{change}"));
        match change {
            "id" => args["request"]["skillExecution"]["id"] = json!("another-skill"),
            "revision" => args["request"]["skillExecution"]["revision"] = json!(2),
            "treeHash" => args["request"]["skillExecution"]["treeHash"] = json!("b".repeat(64)),
            "origin" => args["origin"]["module"] = json!("notes"),
            "nested" => args["request"]["contextRecord"]["agentTask"]["skillExecution"] = json!({"id":"another-skill","revision":1,"treeHash":skill["treeHash"]}),
            _ => { args["request"]["contextRecord"]["agentTask"]["skillExecution"] = args["request"]["skillExecution"].clone(); args["request"].as_object_mut().unwrap().remove("skillExecution"); }
        }
        assert!(core.call("model.runs.begin", args).is_err(), "{change}");
    }
    fs::rename(&source, source.with_extension("missing")).unwrap();
    assert!(core.call("model.runs.begin", execution_begin(&core,skill,"missing-source")).is_err());
    assert!(core.call("model.runs.list", json!({"workspaceId":crate::workspace_id(&core.root)})).unwrap()["items"].as_array().unwrap().is_empty());
}
#[test]
fn nonexecuting_skill_discussion_remains_available_when_execution_is_disabled() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("discussion-source"));
    let imported = confirm(&core, &preview(&core,json!({"kind":"directory","path":source})), "create-copy");
    let skill = &imported["skill"];
    core.put_setting("skillDisabled", &json!({(text(skill,"id")):true})).unwrap();
    let mut args = execution_begin(&core,skill,"explain-disabled");
    args["request"].as_object_mut().unwrap().remove("skillExecution");
    assert_eq!(core.call("model.runs.begin",args).unwrap()["inferenceAllowed"], true);
}
fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        writer
            .start_file(
                *name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn zip_import_retains_full_resources_and_rejects_changed_archive() {
    let (temp, core) = crate::test_support::core();
    let bytes = archive(&[
        (
            "repo/skill/SKILL.md",
            b"---\nname: zip-skill\ndescription: zip\n---\nBody",
        ),
        ("repo/skill/assets/raw.bin", &[0, 255, 9]),
        ("repo/skill/scripts/run.py", b"print(1)"),
    ]);
    let path = temp.path().join("package.zip");
    fs::write(&path, &bytes).unwrap();
    let planned = preview(
        &core,
        json!({"kind":"zip","path":path,"subdirectory":"skill"}),
    );
    assert_eq!(
        planned["inventory"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["kind"] == "binary")
            .count(),
        1
    );
    assert_eq!(planned["permissions"]["scriptsExecuted"], false);
    let imported = confirm(&core, &planned, "create-copy");
    assert_eq!(
        core.call(
            "skills.read",
            json!({"id":imported["skill"]["id"],"path":"assets/raw.bin"})
        )
        .unwrap()["file"]["textStatus"],
        "binary"
    );
    fs::write(&path, b"changed").unwrap();
    assert!(core.call("skills.import.confirm",json!({"preview":planned["preview"],"previewFingerprint":planned["previewFingerprint"],"resolution":{"kind":"create-copy"},"confirmed":true})).is_err());
}
#[test]
fn zip_rejects_traversal_ads_and_case_collisions_before_activation() {
    for entries in [
        vec![("../escape", b"bad".as_slice())],
        vec![("a.txt:stream", b"bad".as_slice())],
        vec![("A.txt", b"1".as_slice()), ("a.txt", b"2".as_slice())],
    ] {
        let (temp, core) = crate::test_support::core();
        let path = temp.path().join("bad.zip");
        fs::write(&path, archive(&entries)).unwrap();
        assert!(core
            .call(
                "skills.import.preview",
                json!({"source":{"kind":"zip","path":path}})
            )
            .is_err());
        assert_eq!(
            core.call("skills.list", json!({})).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            8
        );
        assert!(!temp.path().join("escape").exists());
    }
}
#[test]
fn shared_registration_detects_changes_and_remove_never_deletes_external_source() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("external"));
    let original = fs::read(source.join("SKILL.md")).unwrap();
    let planned = preview(&core, json!({"kind":"codex","path":source,"mode":"shared"}));
    let registered = confirm(&core, &planned, "register-shared");
    let skill = &registered["skill"];
    assert_eq!(skill["origin"], "shared");
    assert_eq!(registered["filesCopied"], false);
    assert!(!core
        .paths
        .vault_dir
        .join("skills")
        .join(text(skill, "id"))
        .exists());
    assert!(core.call("skills.execution.check", guard(skill)).is_ok());
    fs::write(source.join("scripts/check.py"), "print('changed')\n").unwrap();
    let list = core.call("skills.list", json!({})).unwrap();
    assert_eq!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == skill["id"])
            .unwrap()["status"],
        "source-changed"
    );
    assert!(core.call("skills.execution.check", guard(skill)).is_err());
    let planned = core
        .call(
            "skills.registration.remove.preview",
            json!({"id":skill["id"]}),
        )
        .unwrap();
    core.call("skills.registration.remove.confirm",json!({"preview":planned["preview"],"previewFingerprint":planned["previewFingerprint"],"confirmed":true})).unwrap();
    assert_eq!(fs::read(source.join("SKILL.md")).unwrap(), original);
    assert!(source.join("assets/a.bin").is_file());
    assert_eq!(
        core.call("skills.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    let db = core.db.lock().unwrap();
    assert!(crate::skills::retained_trees(&db).unwrap().is_empty());
}
#[test]
fn private_text_edit_is_guarded_and_upstream_conflicts_preserve_history() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("external"));
    let original = fs::read(source.join("scripts/check.py")).unwrap();
    let imported = confirm(
        &core,
        &preview(&core, json!({"kind":"directory","path":source})),
        "create-copy",
    );
    let first = &imported["skill"];
    let read = core
        .call(
            "skills.read",
            json!({"id":first["id"],"path":"scripts/check.py"}),
        )
        .unwrap();
    let mut args = guard(first);
    args["path"] = json!("scripts/check.py");
    args["expectedFileHash"] = read["file"]["sha256"].clone();
    args["content"] = json!("print('local')\n");
    let planned = core.call("skills.files.edit.preview", args).unwrap();
    let edited=core.call("skills.files.edit.confirm",json!({"editPreview":planned["editPreview"],"editFingerprint":planned["editFingerprint"],"confirmed":true})).unwrap();
    assert_eq!(edited["skill"]["revision"], 2);
    assert_eq!(edited["skill"]["provenance"]["localModified"], true);
    assert_eq!(fs::read(source.join("scripts/check.py")).unwrap(), original);
    assert!(core.call("skills.files.edit.confirm",json!({"editPreview":planned["editPreview"],"editFingerprint":planned["editFingerprint"],"confirmed":true})).is_err());
    fs::write(source.join("scripts/check.py"), "print('upstream')\n").unwrap();
    fs::write(source.join("new.txt"), "new resource").unwrap();
    let update = core
        .call("skills.upstream.check", guard(&edited["skill"]))
        .unwrap();
    assert_eq!(update["installed"], false);
    assert!(update["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["path"] == "scripts/check.py"));
    let frozen=core.call("skills.upstream.read",json!({"updatePreview":update["updatePreview"],"updateFingerprint":update["updateFingerprint"],"path":"scripts/check.py"})).unwrap();
    assert_eq!(frozen["comparison"]["before"]["text"], "print('local')\n");
    assert_eq!(frozen["comparison"]["after"]["text"], "print('upstream')\n");
    assert_eq!(
        frozen["comparison"]["base"]["text"],
        String::from_utf8(original.clone()).unwrap()
    );
    let merged=core.call("skills.upstream.confirm",json!({"updatePreview":update["updatePreview"],"updateFingerprint":update["updateFingerprint"],"resolution":"keep-local","confirmed":true})).unwrap();
    assert_eq!(merged["skill"]["revision"], 3);
    assert_eq!(
        core.call(
            "skills.read",
            json!({"id":first["id"],"path":"scripts/check.py"})
        )
        .unwrap()["file"]["text"],
        "print('local')\n"
    );
    assert_eq!(
        core.call("skills.read", json!({"id":first["id"],"path":"new.txt"}))
            .unwrap()["file"]["text"],
        "new resource"
    );
    assert_eq!(
        core.call(
            "skills.read",
            json!({"id":first["id"],"revision":1,"path":"scripts/check.py"})
        )
        .unwrap()["file"]["text"],
        String::from_utf8(original).unwrap()
    );
}
#[test]
fn codex_candidates_validate_root_metadata_and_preview_declared_tools() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("external"));
    fs::write(source.join("SKILL.md"), "---\nname: complete-skill\ndescription: Complete\nallowed-tools: [Read, WebFetch]\n---\nInstructions.\n").unwrap();
    let root_list = core
        .call("skills.sources.codex.list", json!({"sourceDirs":[source]}))
        .unwrap();
    assert_eq!(root_list["items"][0]["selectable"], true);
    assert_eq!(
        root_list["items"][0]["metadata"]["allowed-tools"],
        json!(["Read", "WebFetch"])
    );
    let planned = preview(&core, json!({"kind":"codex","path":source}));
    assert_eq!(
        planned["permissions"]["declaredTools"],
        json!(["Read", "WebFetch"])
    );
    assert_eq!(planned["permissions"]["scriptsExecuted"], false);
    fs::write(
        source.join("SKILL.md"),
        "---\nname: complete-skill\n---\nMissing description.\n",
    )
    .unwrap();
    for selected in [&source, source.parent().unwrap()] {
        let invalid = core
            .call(
                "skills.sources.codex.list",
                json!({"sourceDirs":[selected]}),
            )
            .unwrap();
        assert_eq!(invalid["items"][0]["selectable"], false);
        assert_eq!(invalid["items"][0]["status"], "invalid");
    }
}
#[test]
fn execution_rechecks_disabled_setting_and_cross_workspace_guard() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("external"));
    let imported = confirm(
        &core,
        &preview(&core, json!({"kind":"directory","path":source})),
        "create-copy",
    );
    let skill = &imported["skill"];
    core.put_setting("skillDisabled", &json!({text(skill,"id"):true}))
        .unwrap();
    assert!(core.call("skills.execution.check", guard(skill)).is_err());
    assert!(core.call("skills.read", json!({"id":skill["id"]})).is_ok());
    let mut args = guard(skill);
    args["workspaceId"] = json!("another-workspace");
    assert!(core.call("skills.execution.check", args).is_err());
    core.put_setting("skillDisabled", &json!({})).unwrap();
    let mut catalog_item = skill.clone();
    catalog_item["enabled"] = json!(false);
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE skill_versions SET data=?1 WHERE skill_id=?2 AND revision=?3",
            rusqlite::params![
                catalog_item.to_string(),
                text(skill, "id"),
                skill["revision"].as_i64().unwrap()
            ],
        )
        .unwrap();
    assert!(core
        .call("skills.execution.check", guard(skill))
        .unwrap_err()
        .contains("目录项已关闭"));
    assert!(core.call("skills.read", json!({"id":skill["id"]})).is_ok());
}
#[test]
fn private_delete_is_recoverable_preserves_full_history_in_backup_and_external_source() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("external"));
    let imported = confirm(
        &core,
        &preview(&core, json!({"kind":"directory","path":source})),
        "create-copy",
    );
    let skill = &imported["skill"];
    let planned = core
        .call("skills.private.delete.preview", guard(skill))
        .unwrap();
    let deleted=core.call("skills.private.delete.confirm",json!({"preview":planned["preview"],"previewFingerprint":planned["previewFingerprint"],"confirmed":true})).unwrap();
    assert_eq!(deleted["privateFilesRemoved"], true);
    assert!(source.join("assets/a.bin").is_file());
    assert!(!core
        .paths
        .vault_dir
        .join("skills")
        .join(text(skill, "id"))
        .exists());
    let refs = crate::skills::retained_trees(&core.db.lock().unwrap()).unwrap();
    assert_eq!(refs.len(), 1);
    assert!(refs[0].relative_root.starts_with("skills/.trash/"));
    let backup = temp.path().join("backup");
    let receipt =
        crate::managed_files::backup_trees(&core.paths.vault_dir, &backup, &refs).unwrap();
    assert_eq!(receipt["uniqueTreeCount"], 1);
    let restored = core
        .call(
            "skills.private.restore",
            json!({"trashId":deleted["trashId"],"confirmed":true}),
        )
        .unwrap();
    assert_eq!(restored["skill"]["id"], skill["id"]);
    assert_eq!(restored["skill"]["treeHash"], skill["treeHash"]);
    assert!(core
        .call(
            "skills.read",
            json!({"id":skill["id"],"path":"assets/a.bin"})
        )
        .is_ok());
    assert!(
        core.call("skills.private.trash.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
#[test]
fn private_delete_rejects_unowned_files_and_rolls_directory_back_on_sql_failure() {
    let (temp, core) = crate::test_support::core();
    let source = package(&temp.path().join("external"));
    let imported = confirm(
        &core,
        &preview(&core, json!({"kind":"directory","path":source})),
        "create-copy",
    );
    let skill = &imported["skill"];
    let owned = core.paths.vault_dir.join("skills").join(text(skill, "id"));
    fs::write(owned.join("user-file.txt"), "keep user bytes").unwrap();
    assert!(core
        .call("skills.private.delete.preview", guard(skill))
        .is_err());
    fs::remove_file(owned.join("user-file.txt")).unwrap();
    let planned = core
        .call("skills.private.delete.preview", guard(skill))
        .unwrap();
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER reject_skill_delete BEFORE DELETE ON skill_versions BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert!(core.call("skills.private.delete.confirm",json!({"preview":planned["preview"],"previewFingerprint":planned["previewFingerprint"],"confirmed":true})).is_err());
    assert!(owned.is_dir());
    assert!(core.call("skills.read", json!({"id":skill["id"]})).is_ok());
    assert!(
        core.call("skills.private.trash.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
