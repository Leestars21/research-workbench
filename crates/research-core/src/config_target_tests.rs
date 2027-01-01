use crate::{text, Core};
use rusqlite::params;
use serde_json::{json, Value};

fn begin(core: &Core, run_id: &str, module: &str, kind: &str, object: Option<&Value>) -> Value {
    let target = match object {
        Some(object) => {
            json!({"kind":kind,"mode":"update","id":object["id"],"expectedVersion":if kind=="template"{&object["version"]}else{&object["configVersion"]},"expectedUpdatedAt":object["updatedAt"],"expectedFingerprint":object["configFingerprint"]})
        }
        None => json!({"kind":kind,"mode":"create"}),
    };
    core.call("model.runs.begin", json!({"id":run_id,"workspaceId":crate::workspace_id(&core.root),"origin":{"module":module,"objectId":object.map(|object|object["id"].clone()),"cwd":core.root},"purpose":"合成配置审核测试","request":{"prompt":"Synthetic configuration proposal; no model call.","route":{"kind":"agent","agentKind":"codex","adapter":"app-server"}},"target":target})).unwrap()["run"].clone()
}

fn finish(core: &Core, run: &Value, after: Value) -> Value {
    core.call("model.runs.finish",json!({"id":run["id"],"workspaceId":crate::workspace_id(&core.root),"expectedRevision":run["revision"],"state":"completed","inferenceStarted":false,"result":{"text":"Synthetic proposal"},"proposal":{"kind":run["target"]["kind"],"mode":run["target"]["mode"],"after":after,"explanation":"合成测试修改"}})).unwrap()["run"].clone()
}

fn apply_args(core: &Core, run: &Value) -> Value {
    json!({"id":run["id"],"workspaceId":crate::workspace_id(&core.root),"expectedRevision":run["revision"],"proposalFingerprint":run["proposal"]["fingerprint"],"confirmed":true})
}

fn role_after(name: &str) -> Value {
    json!({"name":name,"question":"Synthetic materials research question","queryGroups":[{"id":"synthetic","label":"Synthetic group","terms":["synthetic materials"],"weight":1,"minimumQueries":{"OpenAlex":1,"Crossref":1}}]})
}

fn template_after(name: &str) -> Value {
    json!({"name":name,"mode":"single","steps":[{"id":"s1","title":"合成阶段","prompt":"Read {{title}} using {{evidence}}.","focus":[]}]})
}

#[test]
fn three_config_creates_have_fixed_owned_ids_and_updates_keep_history() {
    let (_temp, core) = crate::test_support::core();
    for (index, module, kind, after) in [
        (
            0,
            "templates",
            "template",
            template_after("Synthetic template"),
        ),
        (
            1,
            "discovery",
            "research-role",
            role_after("Synthetic role"),
        ),
        (
            2,
            "automation",
            "automation-task",
            json!({"name":"Synthetic task","query":"synthetic materials","schedule":"manual"}),
        ),
    ] {
        let started = begin(&core, &format!("create-{index}"), module, kind, None);
        assert_eq!(started["origin"]["objectId"], started["target"]["id"]);
        assert!(started["target"]["before"].is_null());
        let done = finish(&core, &started, after);
        let mut unconfirmed = apply_args(&core, &done);
        unconfirmed["confirmed"] = json!(false);
        assert!(core.call("model.runs.proposal.apply", unconfirmed).is_err());
        let saved = core
            .call("model.runs.proposal.apply", apply_args(&core, &done))
            .unwrap();
        assert_eq!(saved["object"]["id"], started["target"]["id"]);
        assert_eq!(saved["run"]["proposal"]["applied"], true);
        assert_eq!(
            core.call("model.runs.proposal.apply", apply_args(&core, &done))
                .unwrap()["reused"],
            true
        );
        let object = &saved["object"];
        let update = begin(
            &core,
            &format!("update-{index}"),
            module,
            kind,
            Some(object),
        );
        let done = finish(
            &core,
            &update,
            json!({"name":"Updated synthetic configuration"}),
        );
        let changed = core
            .call("model.runs.proposal.apply", apply_args(&core, &done))
            .unwrap()["object"]
            .clone();
        assert_eq!(changed["id"], object["id"]);
        if kind == "template" {
            assert_eq!(changed["history"][0]["template"]["name"], object["name"]);
        } else {
            let op = if kind == "research-role" {
                "research.roles.history"
            } else {
                "tasks.history.config"
            };
            let history = core.call(op, json!({"id":object["id"]})).unwrap();
            assert_eq!(history["items"][0]["configuration"]["name"], object["name"]);
            assert_eq!(history["items"][0]["reason"], "agent-edit");
        }
        if kind == "automation-task" {
            assert_eq!(changed["enabled"], false);
            assert_eq!(changed["systemScheduleRegistered"], false);
            assert_eq!(changed["status"], "ready");
        }
        if kind == "research-role" {
            assert_eq!(changed["sourceSchedule"]["registered"], false);
            assert_eq!(changed["sourceSchedule"]["status"], "PAUSED");
            assert_eq!(changed["diaryPath"], "");
        }
    }
}

#[test]
fn role_and_task_history_restore_requires_current_identity_and_keeps_new_history() {
    let (_temp, core) = crate::test_support::core();
    for (index, module, kind, after) in [
        (0, "discovery", "research-role", role_after("Original role")),
        (
            1,
            "automation",
            "automation-task",
            json!({"name":"Original task","query":"synthetic"}),
        ),
    ] {
        let started = begin(
            &core,
            &format!("restore-create-{index}"),
            module,
            kind,
            None,
        );
        let done = finish(&core, &started, after);
        let original = core
            .call("model.runs.proposal.apply", apply_args(&core, &done))
            .unwrap()["object"]
            .clone();
        let started = begin(
            &core,
            &format!("restore-update-{index}"),
            module,
            kind,
            Some(&original),
        );
        let done = finish(&core, &started, json!({"name":"Updated name"}));
        let current = core
            .call("model.runs.proposal.apply", apply_args(&core, &done))
            .unwrap()["object"]
            .clone();
        let (history_op, restore_op) = if kind == "research-role" {
            ("research.roles.history", "research.roles.restore")
        } else {
            ("tasks.history.config", "tasks.restore")
        };
        let history = core.call(history_op, json!({"id":current["id"]})).unwrap();
        let args = json!({"id":current["id"],"historyId":history["items"][0]["id"],"expectedVersion":current["configVersion"],"expectedFingerprint":current["configFingerprint"],"confirmed":true});
        let mut stale = args.clone();
        stale["expectedFingerprint"] = original["configFingerprint"].clone();
        assert!(core.call(restore_op, stale).is_err());
        let restored = core.call(restore_op, args).unwrap();
        let restored = if kind == "research-role" {
            &restored["role"]
        } else {
            &restored
        };
        assert_eq!(restored["name"], original["name"]);
        assert_eq!(restored["configVersion"], 3);
        let history = core.call(history_op, json!({"id":current["id"]})).unwrap();
        assert_eq!(history["items"].as_array().unwrap().len(), 2);
        assert_eq!(history["items"][1]["reason"], "restore");
    }
}

#[test]
fn extension_role_proposals_keep_existing_xa_xb_xc_quota_format() {
    let (_temp, core) = crate::test_support::core();
    let role = core.call("research.roles.list", json!({})).unwrap()["items"][1].clone();
    let started = begin(
        &core,
        "extension-quotas",
        "discovery",
        "research-role",
        Some(&role),
    );
    let done = finish(
        &core,
        &started,
        json!({"minimumTargets":{"XA":1,"XB":1,"XC":0},"maximumDisplay":{"XA":3,"XB":2,"XC":1}}),
    );
    assert!(done["proposal"].is_object());
    let saved = core
        .call("model.runs.proposal.apply", apply_args(&core, &done))
        .unwrap()["object"]
        .clone();
    assert_eq!(saved["maximumDisplay"]["XA"], 3);
    assert_eq!(saved["minimumTargets"], role["minimumTargets"]);
    assert_eq!(saved["track"], "extension");
    assert_eq!(saved["seedStatus"], role["seedStatus"]);
    assert_eq!(saved["sourceSchedule"]["registered"], false);
}

#[test]
fn invalid_and_protected_proposals_keep_result_without_saving_any_configuration() {
    let (_temp, core) = crate::test_support::core();
    for (index, module, kind, after) in [
        (
            0,
            "templates",
            "template",
            json!({"name":"x","id":"overwrite"}),
        ),
        (
            1,
            "templates",
            "template",
            json!({"name":"x","steps":[{"prompt":"{{evidence}}","script":"forbidden"}]}),
        ),
        (
            2,
            "discovery",
            "research-role",
            json!({"name":"x","sourceSchedule":{"registered":true}}),
        ),
        (
            3,
            "discovery",
            "research-role",
            json!({"name":"x","queryGroups":[{"id":"x","label":"x","terms":["x"],"weight":1,"minimumQueries":{"OpenAlex":1,"Crossref":1,"unknown":1}}]}),
        ),
        (
            4,
            "automation",
            "automation-task",
            json!({"name":"x","query":"x","enabled":true}),
        ),
        (
            5,
            "automation",
            "automation-task",
            json!({"name":"x","query":"x","windowDays":1826}),
        ),
    ] {
        let started = begin(&core, &format!("invalid-{index}"), module, kind, None);
        let done = finish(&core, &started, after);
        assert!(done["proposal"].is_null());
        assert!(done["result"]["proposalError"].is_string());
        assert_eq!(done["result"]["text"], "Synthetic proposal");
        assert!(core
            .call("model.runs.proposal.apply", apply_args(&core, &done))
            .is_err());
    }
    let db = core.db.lock().unwrap();
    for table in ["summary_templates", "tasks"] {
        assert_eq!(
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

#[test]
fn cross_module_targets_and_changed_full_config_are_rejected() {
    let (_temp, core) = crate::test_support::core();
    let task = core
        .call(
            "tasks.create",
            json!({"name":"Original","query":"synthetic"}),
        )
        .unwrap();
    let args = json!({"id":"wrong-module","workspaceId":crate::workspace_id(&core.root),"origin":{"module":"notes","objectId":task["id"],"cwd":core.root},"purpose":"合成测试","request":{"prompt":"Synthetic","route":{"kind":"agent"}},"target":{"kind":"automation-task","mode":"update","id":task["id"],"expectedVersion":task["configVersion"],"expectedFingerprint":task["configFingerprint"]}});
    assert!(core.call("model.runs.begin", args).is_err());
    let started = begin(
        &core,
        "changed-task",
        "automation",
        "automation-task",
        Some(&task),
    );
    let done = finish(&core, &started, json!({"name":"AI suggested name"}));
    let mut edited = task.clone();
    edited["unknownLegacyField"] = json!({"retained":true});
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE tasks SET data=?1 WHERE id=?2",
            params![edited.to_string(), text(&task, "id")],
        )
        .unwrap();
    assert!(core
        .call("model.runs.proposal.apply", apply_args(&core, &done))
        .is_err());
    assert_eq!(
        core.call("tasks.get", json!({"id":task["id"]})).unwrap()["unknownLegacyField"],
        edited["unknownLegacyField"]
    );
}

#[test]
fn running_and_legacy_tasks_keep_execution_gates_during_config_edits() {
    let (_temp, core) = crate::test_support::core();
    let mut task=core.call("tasks.create",json!({"name":"Legacy task","query":"synthetic","executionMode":"legacy-cli","connectionId":"original-connection","compatibilityValidated":false,"configurationPath":"original.json"})).unwrap();
    let started = begin(
        &core,
        "legacy-task",
        "automation",
        "automation-task",
        Some(&task),
    );
    let done = finish(&core, &started, json!({"name":"Updated legacy task"}));
    task = core
        .call("model.runs.proposal.apply", apply_args(&core, &done))
        .unwrap()["object"]
        .clone();
    assert_eq!(task["executionMode"], "legacy-cli");
    assert_eq!(task["connectionId"], "original-connection");
    assert_eq!(task["compatibilityValidated"], false);
    assert_eq!(task["configurationPath"], "original.json");
    assert_eq!(task["enabled"], false);
    let started = begin(
        &core,
        "running-task",
        "automation",
        "automation-task",
        Some(&task),
    );
    let done = finish(&core, &started, json!({"name":"Must not save"}));
    core.db.lock().unwrap().execute("INSERT INTO task_runs(id,task_id,state,data,started_at) VALUES('active-synthetic',?1,'running','{}','synthetic')",[text(&task,"id")]).unwrap();
    assert!(core
        .call("model.runs.proposal.apply", apply_args(&core, &done))
        .unwrap_err()
        .contains("运行"));
    assert!(
        core.call("tasks.history.config", json!({"id":task["id"]}))
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len()
            == 1
    );
}

#[test]
fn lost_historical_task_directory_does_not_block_unrelated_edits_but_new_directory_is_checked() {
    let (temp, core) = crate::test_support::core();
    let mut task = core.call("tasks.create", json!({"name":"Historical directory","query":"synthetic","workingDirectory":temp.path()})).unwrap();
    let missing = temp.path().join("never-created-directory");
    task["workingDirectory"] = json!(missing);
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE tasks SET data=?1 WHERE id=?2",
            params![task.to_string(), text(&task, "id")],
        )
        .unwrap();
    let task = core.call("tasks.get", json!({"id":task["id"]})).unwrap();
    let started = begin(
        &core,
        "historical-task-directory",
        "automation",
        "automation-task",
        Some(&task),
    );
    let done = finish(&core, &started, json!({"name":"Updated name"}));
    assert!(done["proposal"].is_object());
    let saved = core
        .call("model.runs.proposal.apply", apply_args(&core, &done))
        .unwrap()["object"]
        .clone();
    assert_eq!(saved["workingDirectory"], task["workingDirectory"]);
    assert!(core.call("tasks.save",json!({"id":saved["id"],"task":{"workingDirectory":missing},"expectedVersion":saved["configVersion"],"expectedFingerprint":saved["configFingerprint"]})).is_err());
    assert_eq!(
        core.call("tasks.get", json!({"id":saved["id"]})).unwrap(),
        saved
    );
}

#[test]
fn object_and_history_roll_back_if_model_receipt_write_fails() {
    let (_temp, core) = crate::test_support::core();
    for (index, module, kind, after) in [
        (
            0,
            "templates",
            "template",
            template_after("Original template"),
        ),
        (1, "discovery", "research-role", role_after("Original role")),
        (
            2,
            "automation",
            "automation-task",
            json!({"name":"Original task","query":"synthetic"}),
        ),
    ] {
        let started = begin(
            &core,
            &format!("rollback-create-{index}"),
            module,
            kind,
            None,
        );
        let done = finish(&core, &started, after);
        let original = core
            .call("model.runs.proposal.apply", apply_args(&core, &done))
            .unwrap()["object"]
            .clone();
        let started = begin(
            &core,
            &format!("rollback-update-{index}"),
            module,
            kind,
            Some(&original),
        );
        let done = finish(&core, &started, json!({"name":"Must roll back"}));
        let db = core.db.lock().unwrap();
        let before_settings: Vec<String> = db
            .prepare("SELECT key||value FROM settings ORDER BY key")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        db.execute_batch("CREATE TRIGGER reject_model_receipt BEFORE UPDATE ON model_runs BEGIN SELECT RAISE(ABORT,'synthetic receipt failure'); END;").unwrap();
        drop(db);
        assert!(core
            .call("model.runs.proposal.apply", apply_args(&core, &done))
            .is_err());
        let db = core.db.lock().unwrap();
        let after_settings: Vec<String> = db
            .prepare("SELECT key||value FROM settings ORDER BY key")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(before_settings, after_settings);
        let actual = match kind {
            "template" => core
                .summary_template_in_transaction(&db, text(&original, "id"))
                .unwrap(),
            "research-role" => core
                .role_by_id_in_transaction(&db, text(&original, "id"))
                .unwrap(),
            _ => core
                .task_read_in_transaction(&db, text(&original, "id"))
                .unwrap(),
        };
        assert_eq!(actual, original);
        db.execute_batch("DROP TRIGGER reject_model_receipt")
            .unwrap();
        drop(db);
        assert_eq!(
            core.call(
                "model.runs.get",
                json!({"id":done["id"],"workspaceId":crate::workspace_id(&core.root)})
            )
            .unwrap()["run"]["proposal"]["applied"],
            false
        );
    }
}

fn graph(core: &Core) -> (Value, Value, Value) {
    let first = core
        .save_paper(json!({"title":"Synthetic original A","doi":"10.0000/synthetic-a"}))
        .unwrap();
    let second = core
        .save_paper(json!({"title":"Synthetic original B","doi":"10.0000/synthetic-b"}))
        .unwrap();
    let edge = json!({"source":first["id"],"target":second["id"],"kind":"references","basis":"Synthetic verified fixture"});
    core.db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO citations(source_id,target_id,data) VALUES(?1,?2,?3)",
            params![text(&first, "id"), text(&second, "id"), edge.to_string()],
        )
        .unwrap();
    let saved=core.call("graph.save",json!({"name":"Synthetic graph","nodes":[{"id":first["id"]},{"id":second["id"]}],"edges":[{"source":first["id"],"target":second["id"]}],"view":{"layout":"timeline"}})).unwrap();
    (saved, first, second)
}

#[test]
fn graph_proposals_only_change_real_nodes_layout_and_verified_edges() {
    let (_temp, core) = crate::test_support::core();
    let (original, first, second) = graph(&core);
    let started = begin(
        &core,
        "graph-layout",
        "research",
        "research-graph",
        Some(&original),
    );
    let done = finish(
        &core,
        &started,
        json!({"nodes":[{"id":first["id"],"position":{"x":40,"y":20}},{"id":second["id"]}],"edges":[{"source":first["id"],"target":second["id"]}]}),
    );
    let saved = core
        .call("model.runs.proposal.apply", apply_args(&core, &done))
        .unwrap()["object"]
        .clone();
    assert_eq!(saved["nodes"][0]["title"], first["title"]);
    assert_eq!(saved["nodes"][0]["position"]["x"], 40);
    assert_eq!(saved["edges"][0]["basis"], "Synthetic verified fixture");
    assert_eq!(saved["view"], original["view"]);
    let started = begin(
        &core,
        "graph-fact",
        "research",
        "research-graph",
        Some(&saved),
    );
    let done = finish(
        &core,
        &started,
        json!({"nodes":[{"id":first["id"],"title":"Invented title"}],"edges":[]}),
    );
    assert!(done["proposal"].is_null());
    assert!(done["result"]["proposalError"].is_string());
    let started = begin(
        &core,
        "graph-false-edge",
        "research",
        "research-graph",
        Some(&saved),
    );
    let done = finish(
        &core,
        &started,
        json!({"nodes":[{"id":first["id"]},{"id":second["id"]}],"edges":[{"source":second["id"],"target":first["id"]}]}),
    );
    assert!(core
        .call("model.runs.proposal.apply", apply_args(&core, &done))
        .unwrap_err()
        .contains("真实引用关系"));
    assert_eq!(
        core.call("graph.get", json!({"id":saved["id"]})).unwrap(),
        saved
    );
}

#[test]
fn old_schema_config_edit_keeps_unrelated_rows_raw_templates_and_reopens_as_schema_six() {
    for schema in [2, 3] {
        let temp = tempfile::tempdir().unwrap();
        let old =
            crate::agent_data_compatibility_tests::old_workspace_at_schema(temp.path(), schema);
        let before = crate::agent_data_compatibility_tests::legacy_rows(&old);
        drop(old);
        let core = Core::open(temp.path()).unwrap();
        let original = core.summary_template("template-old").unwrap();
        let started = begin(
            &core,
            &format!("old-template-{schema}"),
            "templates",
            "template",
            Some(&original),
        );
        assert_eq!(
            started["target"]["before"]["storedConfiguration"]["name"],
            "Original valid template"
        );
        let done = finish(&core, &started, json!({"name":"Reviewed old template"}));
        let changed = core
            .call("model.runs.proposal.apply", apply_args(&core, &done))
            .unwrap()["object"]
            .clone();
        assert_eq!(
            changed["history"][0]["template"]["name"],
            "Original valid template"
        );
        let after = crate::agent_data_compatibility_tests::legacy_rows(&core.db.lock().unwrap());
        for table in [
            "papers",
            "attachments",
            "notes",
            "projects",
            "agent_sessions",
            "mineru_overrides",
        ] {
            assert_eq!(before[table], after[table], "schema {schema}: {table}");
        }
        assert_eq!(
            core.db
                .lock()
                .unwrap()
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            6
        );
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        assert_eq!(reopened.summary_template("template-old").unwrap(), changed);
        assert_eq!(reopened.call("model.runs.list",json!({"workspaceId":crate::workspace_id(&reopened.root),"module":"templates","objectId":"template-old"})).unwrap()["items"].as_array().unwrap().len(),1);
    }
}
