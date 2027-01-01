use super::*;

fn activity() -> Value {
    json!({"startedAt":1000,"updatedAt":2000,"phase":"processing","milestones":[{"phase":"processing","at":2000}],
        "operationId":"activity-attempt","events":[{"sequence":1,"at":2000,"kind":"tool","label":"Read source","detail":"source.md",
        "diagnostic":{"arguments":{"prompt":"private request"},"authorization":"Bearer private-token","output":"access_token=private-token","url":"https://user:private-password@example.test","thought":{"type":"raw_analysis","text":"private reasoning"}}}],"eventCount":1,"droppedEvents":0})
}

fn begin(core: &Core) {
    core.call("reading.create", json!({"id":"activity-session","title":"Execution fixture"})).unwrap();
    core.call("reading.begin", json!({"sessionId":"activity-session","attemptId":"activity-attempt","question":"Question","context":{},"sources":[]})).unwrap();
}

fn budget_meter(core: &Core, run_id: &str, round: u64) -> Value {
    let measure = json!({"utf8Bytes":8,"unicodeCharacters":3,"javascriptLength":4,"estimatedTokens":1,"estimateMethod":"unicode-characters/4"});
    let cumulative = json!({"utf8Bytes":8*round,"unicodeCharacters":3*round,"javascriptLength":4*round,"estimatedTokens":(3*round).div_ceil(4),"estimateMethod":"unicode-characters/4"});
    let budget = json!({"formatVersion":1,"workspaceId":crate::workspace_id(&core.root),"taskId":run_id,"attemptId":run_id,
        "turnId":format!("turn-{round}"),"policyId":"paper-reading","status":"ready","roundCount":round,
        "limits":{"roundInputCharacters":88000,"taskInputCharacters":1144000,"readCharacters":24000,"maxRounds":13,
            "contextWindowTokens":null,"outputReserveTokens":null,"futureRoundReserveTokens":null},
        "currentInput":measure,"localInputFingerprint":"0123456789abcdef","cumulativeInput":cumulative,"cumulativeOutput":null,
        "readCharacters":0,"nativeThreadInputTokens":null,"capacityBasis":"unavailable","remainingEstimatedTokens":null});
    json!({"formatVersion":1,"initial":null,"history":null,"rules":null,"toolOutput":null,"currentInput":measure,
        "modelOutput":null,"cumulativeInput":cumulative,"cumulativeOutput":null,"reads":null,
        "actualTokens":{"promptTokens":null,"completionTokens":null,"totalTokens":null},"budget":budget})
}

fn root_budget_fixture(core: &Core, session_id: &str, run_id: &str) -> Value {
    core.call("reading.create", json!({"id":session_id,"title":"Root budget fixture"})).unwrap();
    let note = core.call("notes.save", json!({"title":"Budget source","content":"The original decision is five."})).unwrap()["note"].clone();
    let project = core.call("projects.save", json!({"name":"Budget contract","question":"Original decision","noteIds":[note["id"]]})).unwrap();
    let question = "What is the original decision?";
    let context = core.call("context.project.build", json!({"question":question,"scope":{"kind":"project","projectId":project["id"],"mode":"notes"}})).unwrap();
    let origin = json!({"module":"agent","projectId":project["id"]});
    let record = json!({"modelRunId":run_id,"sessionId":session_id,"origin":origin,"question":question,"context":context});
    core.call("model.runs.begin", json!({"id":run_id,"workspaceId":crate::workspace_id(&core.root),"origin":origin,"purpose":"Root budget contract",
        "request":{"prompt":"Read the original decision.","route":{"kind":"agent","agentKind":"codex","adapter":"app-server"},
            "context":context,"contextQuestion":question,"contextRecord":record}})).unwrap();
    record
}

fn begin_root_attempt(core: &Core, session_id: &str, attempt_id: &str, record: &Value) {
    core.call("reading.begin", json!({"sessionId":session_id,"attemptId":attempt_id,"question":record["question"],
        "context":record["context"],"contextRecord":record,"sources":[]})).unwrap();
}

fn root_observation(core: &Core, attempt_id: &str, run_id: &str, round: u64) -> Value {
    let mut observation = activity();
    observation["operationId"] = json!(attempt_id);
    observation["contextMeter"] = budget_meter(core, run_id, round);
    observation["execution"] = json!({"version":1,"requestId":run_id,"startedAt":1000,"updatedAt":2000,
        "stage":"generating","status":"running","stages":[{"stage":"generating","startedAt":1000,"status":"running"}],
        "save":{"status":"not-started"},"contextMeter":budget_meter(core, run_id, round)});
    observation
}

fn saved_attempt(core: &Core, session_id: &str, attempt_id: &str) -> Value {
    core.call("reading.get", json!({"sessionId":session_id})).unwrap()["attempts"].as_array().unwrap()
        .iter().find(|attempt| text(attempt, "id") == attempt_id).unwrap().clone()
}

#[test]
fn model_operation_histories_are_validated_and_redacted_without_creating_missing_events() {
    let mut value = activity();
    value["operations"] = json!([activity(), {"startedAt":3000,"updatedAt":3000,"phase":"starting","milestones":[],"operationId":"other-operation","status":"cancelled"}]);
    let saved = model_activity(&value).unwrap();
    assert_eq!(saved["operations"].as_array().unwrap().len(), 2);
    assert_eq!(saved["operations"][1]["status"], "cancelled");
    assert!(saved["operations"][1].get("events").is_none());
    for secret in ["private request", "private-token", "private reasoning", "private-password"] { assert!(!saved.to_string().contains(secret)); }
    value["operations"][1]["updatedAt"] = json!(2999);
    assert!(model_activity(&value).is_err());
}

#[test]
fn observations_are_journaled_redacted_and_reopened_with_the_original_answer() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap(); begin(&core);
    let mut observation = activity();
    observation["finishedAt"] = json!(2500); observation["status"] = json!("completed");
    let saved = core.call("reading.event", json!({"sessionId":"activity-session","attemptId":"activity-attempt","sequence":1,"eventId":"observed-1","status":"completed","text":"Original answer","streamActivity":observation})).unwrap();
    let expected = saved["attempt"]["streamActivity"].clone();
    assert!(expected.is_object());
    assert!(!expected.to_string().contains("private request"));
    assert!(!expected.to_string().contains("private-token"));
    assert!(!expected.to_string().contains("private reasoning"));
    assert!(!expected.to_string().contains("private-password"));
    assert_eq!(expected["status"], "completed");
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let result = reopened.call("reading.get", json!({"sessionId":"activity-session"})).unwrap();
    assert_eq!(result["attempts"][0]["streamActivity"], expected);
    let answer = result["messages"].as_array().unwrap().iter().find(|message| text(message,"role") == "assistant").unwrap();
    assert_eq!(answer["text"], "Original answer"); assert_eq!(answer["streamActivity"], expected);
    let late = reopened.call("reading.event", json!({"sessionId":"activity-session","attemptId":"activity-attempt","sequence":2,"status":"completed","text":"Late answer","streamActivity":activity()})).unwrap();
    assert_eq!(late["applied"], false); assert_eq!(late["attempt"]["streamActivity"], expected);
}

#[test]
fn invalid_or_mismatched_observations_roll_back_without_changing_the_attempt() {
    let temp = tempfile::tempdir().unwrap(); let core = Core::open(temp.path()).unwrap(); begin(&core);
    let before = core.call("reading.get", json!({"sessionId":"activity-session"})).unwrap()["attempts"][0].clone();
    let mut mismatched = activity(); mismatched["operationId"] = json!("another-attempt");
    let mut backwards = activity(); backwards["events"][0]["at"] = json!(999);
    let mut oversized = activity(); oversized["events"] = Value::Array((1..=121).map(|number| json!({"sequence":number,"at":2000,"kind":"tool","label":"Tool"})).collect());
    let mut undercounted = activity(); undercounted["eventCount"] = json!(0);
    let mut invalid_summary = activity(); invalid_summary["summary"] = json!({"text":"invalid"});
    for invalid in [mismatched, backwards, oversized, undercounted, invalid_summary, json!("invalid")] {
        assert!(core.call("reading.event", json!({"sessionId":"activity-session","attemptId":"activity-attempt","sequence":1,"eventId":"invalid-event","status":"generating","text":"Invalid answer","streamActivity":invalid})).is_err());
        assert_eq!(core.call("reading.get", json!({"sessionId":"activity-session"})).unwrap()["attempts"][0], before);
    }
    assert!(before.get("streamActivity").is_none());
    let result = core.call("reading.get", json!({"sessionId":"activity-session"})).unwrap();
    assert!(result["messages"].as_array().unwrap().iter().all(|message| message.get("streamActivity").is_none()));
}

#[test]
fn large_diagnostics_are_explicitly_excerpted_before_journaling() {
    let temp = tempfile::tempdir().unwrap(); let core = Core::open(temp.path()).unwrap(); begin(&core);
    let mut observation = activity();
    observation["events"][0]["diagnostic"]["output"] = json!(format!("token=private-value {}", "x".repeat(5000)));
    let saved = core.call("reading.event", json!({"sessionId":"activity-session","attemptId":"activity-attempt","sequence":1,"status":"generating","text":"Partial answer","streamActivity":observation})).unwrap();
    let diagnostic = &saved["attempt"]["streamActivity"]["events"][0]["diagnostic"];
    assert_eq!(diagnostic["truncated"], true);
    assert_eq!(diagnostic["excerpt"].as_str().unwrap().chars().count(), 4000);
    assert!(!diagnostic.to_string().contains("private-value"));
}

#[test]
fn standalone_context_meter_is_bounded_validated_and_reopened_without_an_execution_summary() {
    let temp = tempfile::tempdir().unwrap(); let core = Core::open(temp.path()).unwrap(); begin(&core);
    let measure = json!({"utf8Bytes":10,"unicodeCharacters":5,"javascriptLength":6,"estimatedTokens":2,"estimateMethod":"unicode-characters/4"});
    let meter = json!({"formatVersion":1,"initial":measure,"history":null,"toolOutput":null,"currentInput":measure,
        "reads":null,"actualTokens":{"promptTokens":null,"completionTokens":null,"totalTokens":null}});
    let mut observation = activity(); observation["contextMeter"] = meter.clone();
    let before = core.call("reading.get", json!({"sessionId":"activity-session"})).unwrap()["attempts"][0].clone();
    for invalid_meter in [json!({"formatVersion":2}), { let mut invalid = meter.clone(); invalid["initial"]["unicodeCharacters"] = json!(-1); invalid },
        { let mut invalid = meter.clone(); invalid["privatePrompt"] = json!("private request"); invalid }] {
        let mut invalid = observation.clone(); invalid["contextMeter"] = invalid_meter;
        assert!(core.call("reading.event", json!({"sessionId":"activity-session","attemptId":"activity-attempt","sequence":1,"status":"generating","text":"Invalid answer","streamActivity":invalid})).is_err());
        assert_eq!(core.call("reading.get", json!({"sessionId":"activity-session"})).unwrap()["attempts"][0], before);
    }
    observation["status"] = json!("completed"); observation["finishedAt"] = json!(2500);
    let saved = core.call("reading.event", json!({"sessionId":"activity-session","attemptId":"activity-attempt","sequence":1,"status":"completed","text":"Original answer","streamActivity":observation})).unwrap();
    assert_eq!(saved["attempt"]["streamActivity"]["contextMeter"], meter);
    assert!(saved["attempt"]["streamActivity"].get("execution").is_none());
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let result = reopened.call("reading.get", json!({"sessionId":"activity-session"})).unwrap();
    assert_eq!(result["attempts"][0]["streamActivity"]["contextMeter"], meter);
    let answer = result["messages"].as_array().unwrap().iter().find(|message| text(message,"role") == "assistant").unwrap();
    assert_eq!(answer["text"], "Original answer"); assert_eq!(answer["streamActivity"]["contextMeter"], meter);
}

#[test]
fn context_budget_050_reading_attempt_contract_keeps_unknown_usage_and_original_answer_on_reopen() {
    let temp = tempfile::tempdir().unwrap(); let core = Core::open(temp.path()).unwrap(); begin(&core);
    let meter = budget_meter(&core, "activity-attempt", 1);
    let mut observation = activity(); observation["contextMeter"] = meter.clone();
    let before = core.call("reading.get", json!({"sessionId":"activity-session"})).unwrap()["attempts"][0].clone();
    let mut invalid = observation.clone(); invalid["contextMeter"]["budget"]["attemptId"] = json!("another-attempt");
    assert!(core.call("reading.event", json!({"sessionId":"activity-session","attemptId":"activity-attempt","sequence":1,"status":"generating","text":"Invalid answer","streamActivity":invalid})).is_err());
    assert_eq!(core.call("reading.get", json!({"sessionId":"activity-session"})).unwrap()["attempts"][0], before);
    observation["status"] = json!("completed"); observation["finishedAt"] = json!(2500);
    let saved = core.call("reading.event", json!({"sessionId":"activity-session","attemptId":"activity-attempt","sequence":1,"status":"completed","text":"Original answer","streamActivity":observation})).unwrap();
    assert_eq!(saved["attempt"]["streamActivity"]["contextMeter"], meter);
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let result = reopened.call("reading.get", json!({"sessionId":"activity-session"})).unwrap();
    assert_eq!(result["attempts"][0]["streamActivity"]["contextMeter"], meter);
    assert!(result["attempts"][0]["streamActivity"]["contextMeter"]["actualTokens"]["totalTokens"].is_null());
    let answer = result["messages"].as_array().unwrap().iter().find(|message| text(message,"role") == "assistant").unwrap();
    assert_eq!(answer["text"], "Original answer");
}

#[test]
fn context_budget_050_two_local_rounds_keep_one_root_binding_after_completion_and_reopen() {
    let temp = tempfile::tempdir().unwrap(); let core = Core::open(temp.path()).unwrap();
    let session_id = "root-budget-session"; let run_id = "root-budget-run";
    let record = root_budget_fixture(&core, session_id, run_id);
    let mut expected = Vec::new();
    for (index, attempt_id) in ["root-budget-round-one", "root-budget-round-two"].iter().enumerate() {
        begin_root_attempt(&core, session_id, attempt_id, &record);
        if index == 1 {
            core.call("model.runs.finish", json!({"id":run_id,"workspaceId":crate::workspace_id(&core.root),"expectedRevision":1,
                "state":"completed","inferenceStarted":true,"result":{"text":"Root result","route":"agent","truncated":false,"elapsedMs":10}})).unwrap();
        }
        let mut updated_record = record.clone(); updated_record["projectReadTrace"] = json!([{"round":index+1,"status":"success"}]);
        let saved = core.call("reading.event", json!({"sessionId":session_id,"attemptId":attempt_id,"sequence":1,
            "status":"completed","text":format!("Answer for round {}", index+1),"contextRecord":updated_record,
            "streamActivity":root_observation(&core, attempt_id, run_id, index as u64+1)})).unwrap()["attempt"].clone();
        assert_eq!(saved["id"], *attempt_id); assert_eq!(saved["contextRecord"]["modelRunId"], run_id);
        assert_eq!(saved["streamActivity"]["contextMeter"]["budget"]["attemptId"], run_id);
        assert_eq!(saved["streamActivity"]["execution"]["contextMeter"], budget_meter(&core, run_id, index as u64+1));
        expected.push(saved);
    }
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    for attempt in expected {
        assert_eq!(saved_attempt(&reopened, session_id, text(&attempt, "id")), attempt);
    }
    assert_eq!(reopened.call("model.runs.get", json!({"id":run_id,"workspaceId":crate::workspace_id(&reopened.root)})).unwrap()["run"]["state"], "completed");
    let detail = reopened.call("reading.get", json!({"sessionId":session_id})).unwrap();
    let answers: Vec<_> = detail["messages"].as_array().unwrap().iter().filter(|message| text(message, "role") == "assistant").collect();
    assert_eq!(answers.len(), 2); assert_eq!(answers[0]["text"], "Answer for round 1"); assert_eq!(answers[1]["text"], "Answer for round 2");
    assert!(answers[1]["streamActivity"]["contextMeter"]["actualTokens"]["totalTokens"].is_null());
}

#[test]
fn context_budget_050_root_binding_rejects_foreign_receipts_and_event_time_rebinding() {
    let temp = tempfile::tempdir().unwrap(); let core = Core::open(temp.path()).unwrap();
    let session_id = "reject-budget-session"; let attempt_id = "reject-budget-attempt"; let run_id = "reject-budget-run";
    let record = root_budget_fixture(&core, session_id, run_id);
    let foreign = root_budget_fixture(&core, "foreign-budget-session", "foreign-budget-run");
    begin_root_attempt(&core, session_id, attempt_id, &record);
    let before = saved_attempt(&core, session_id, attempt_id);
    for mutation in ["outer-workspace", "nested-workspace", "foreign-root", "modelRunId", "sessionId", "question", "origin", "context"] {
        let mut observation = root_observation(&core, attempt_id, run_id, 1);
        let mut incoming = record.clone();
        match mutation {
            "outer-workspace" => observation["contextMeter"]["budget"]["workspaceId"] = json!("foreign-workspace"),
            "nested-workspace" => observation["execution"]["contextMeter"]["budget"]["workspaceId"] = json!("foreign-workspace"),
            "foreign-root" => {
                observation["contextMeter"]["budget"]["attemptId"] = foreign["modelRunId"].clone();
                observation["execution"]["requestId"] = foreign["modelRunId"].clone();
                observation["execution"]["contextMeter"]["budget"]["attemptId"] = foreign["modelRunId"].clone();
            }
            "modelRunId" => incoming = foreign.clone(),
            "sessionId" => incoming["sessionId"] = foreign["sessionId"].clone(),
            "question" => incoming["question"] = json!("Changed decision?"),
            "origin" => incoming["origin"]["module"] = json!("notes"),
            _ => incoming["context"]["signature"] = json!("changed-original-package"),
        }
        assert!(core.call("reading.event", json!({"sessionId":session_id,"attemptId":attempt_id,"sequence":1,"eventId":"rejected-budget-event",
            "status":"generating","text":"Rejected answer","contextRecord":incoming,"streamActivity":observation})).is_err(), "{mutation}");
        assert_eq!(saved_attempt(&core, session_id, attempt_id), before, "{mutation}");
    }
    let saved = core.call("reading.event", json!({"sessionId":session_id,"attemptId":attempt_id,"sequence":1,"eventId":"rejected-budget-event",
        "status":"completed","text":"Accepted original answer","contextRecord":record,"streamActivity":root_observation(&core, attempt_id, run_id, 1)})).unwrap()["attempt"].clone();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap(); assert_eq!(saved_attempt(&reopened, session_id, attempt_id), saved);
}

#[test]
fn context_budget_050_root_alias_requires_the_original_session_origin_question_and_package() {
    let temp = tempfile::tempdir().unwrap(); let core = Core::open(temp.path()).unwrap();
    let session_id = "frozen-budget-session"; let run_id = "frozen-budget-run";
    let record = root_budget_fixture(&core, session_id, run_id);
    for (index, mutation) in ["session", "origin", "question", "context", "missing-root"].iter().enumerate() {
        let attempt_id = format!("frozen-budget-attempt-{index}");
        let mut original = record.clone();
        match *mutation {
            "session" => original["sessionId"] = json!("other-session"),
            "origin" => original["origin"]["module"] = json!("notes"),
            "question" => original["question"] = json!("Different question"),
            "context" => original["context"]["signature"] = json!("different-signature"),
            _ => original["modelRunId"] = json!("missing-model-run"),
        }
        begin_root_attempt(&core, session_id, &attempt_id, &original);
        let before = saved_attempt(&core, session_id, &attempt_id);
        assert!(core.call("reading.event", json!({"sessionId":session_id,"attemptId":attempt_id,"sequence":1,"status":"completed",
            "text":"Rejected answer","streamActivity":root_observation(&core, &attempt_id, text(&original, "modelRunId"), 1)})).is_err(), "{mutation}");
        assert_eq!(saved_attempt(&core, session_id, &attempt_id), before, "{mutation}");
        // Rejection rolls back the event, leaving this fixture active until cancelled.
        let cancelled = core.call("reading.cancel", json!({"sessionId":session_id,"attemptId":attempt_id,
            "reason":"Finish isolated rejected-binding fixture"})).unwrap();
        assert_eq!(cancelled["attempt"]["status"], "cancelled", "{mutation}");
    }
    let attempt_id = "foreign-workspace-attempt";
    begin_root_attempt(&core, session_id, attempt_id, &record);
    let before = saved_attempt(&core, session_id, attempt_id);
    let mut run = crate::model_runs::reading_budget_run(&core.db.lock().unwrap(), run_id).unwrap();
    run["workspaceId"] = json!("workspace-foreign-budget");
    core.db.lock().unwrap().execute("UPDATE model_runs SET workspace_id=?1,data=?2 WHERE id=?3",
        params![text(&run, "workspaceId"), run.to_string(), run_id]).unwrap();
    assert!(core.call("reading.event", json!({"sessionId":session_id,"attemptId":attempt_id,"sequence":1,"status":"completed",
        "text":"Rejected foreign workspace","streamActivity":root_observation(&core, attempt_id, run_id, 1)})).is_err());
    assert_eq!(saved_attempt(&core, session_id, attempt_id), before);
}
