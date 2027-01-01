use crate::{hash, text, Core};
use rusqlite::{types::Value as SqlValue, Connection};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

fn prepared_core() -> (tempfile::TempDir, Core, Value) {
    let temp = tempfile::tempdir().unwrap();
    drop(crate::agent_data_compatibility_tests::old_workspace_at_schema(temp.path(), 4));
    let core = Core::open(temp.path()).unwrap();
    let mut metadata = core.paper("paper-old").unwrap();
    metadata["abstract"] =
        json!("原始摘要：calibration 与 independent validation 必须区分，x=5 MPa。");
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE papers SET metadata=?1 WHERE id='paper-old'",
            [metadata.to_string()],
        )
        .unwrap();
    let prepared=core.call("journal-club.prepare",json!({"workspaceId":crate::workspace_id(temp.path()),"papers":[{"paperId":"paper-old","metadataOnly":true}],"focus":"独立验证"})).unwrap()["prepared"].clone();
    assert_eq!(prepared["canRun"], true, "{prepared}");
    (temp, core, prepared)
}
fn start_args(core: &Core, prepared: Value, id: &str) -> Value {
    json!({"workspaceId":crate::workspace_id(&core.root),"id":id,"prepared":prepared,"cwd":core.root,"cwdAudit":{"requestedCwd":core.root,"cwd":core.root,"cwdConfirmed":null,"cwdSource":"workspace"},"generation":{"model":"fixture-model","reasoningEffort":"high"},"generationSelection":{"model":"fixture-model"},"configurationSource":"fixture","route":{"kind":"agent","agentKind":"codex","adapter":"app-server"}})
}
fn step_args(core: &Core, run_id: &str, step_id: &str) -> Value {
    json!({"workspaceId":crate::workspace_id(&core.root),"runId":run_id,"stepId":step_id})
}
fn begin_step(core: &Core, claim: &Value) {
    let request = &claim["request"];
    let generation = json!({"model":request["model"],"reasoningEffort":request["reasoningEffort"]});
    core.call("model.runs.begin",json!({"workspaceId":crate::workspace_id(&core.root),"id":claim["modelRunId"],"origin":request["origin"],"purpose":request["purpose"],"request":{"prompt":request["prompt"],"context":request["context"],"route":request["route"],"cwd":request["cwd"],"cwdAudit":request["cwdAudit"],"generation":generation,"configurationSource":request["configurationSource"],"conversation":{"mode":"fresh"}}})).unwrap();
}
fn finish_step(core: &Core, claim: &Value, answer: Value) {
    let request = &claim["request"];
    let (_, receipt) = research_agent::preview_prompt(text(request,"prompt"),Some(&request["context"])).unwrap();
    core.call("model.runs.finish",json!({"workspaceId":crate::workspace_id(&core.root),"id":claim["modelRunId"],"expectedRevision":1,"state":"completed","inferenceStarted":false,"result":{"text":answer,"evidenceReceipt":receipt}})).unwrap();
}
fn record_step(core: &Core, claim: &Value) -> Value {
    let mut args = step_args(core, text(claim, "runId"), text(&claim["step"], "id"));
    args["modelRunId"] = claim["modelRunId"].clone();
    core.call("journal-club.step.record", args).unwrap()
}

fn completed_report_fixture() -> (tempfile::TempDir, Core, Value) {
    let (temp,core,prepared)=prepared_core();
    let run=core.call("journal-club.run.start",start_args(&core,prepared,"club-agent-adoption")).unwrap()["run"].clone();
    let claim=core.call("journal-club.step.claim",step_args(&core,text(&run,"id"),text(&run["steps"][0],"id"))).unwrap();
    begin_step(&core,&claim);finish_step(&core,&claim,json!("实际摘要阅读，保留原来源与覆盖。"));record_step(&core,&claim);
    let synthesis=core.call("journal-club.step.claim",step_args(&core,text(&run,"id"),"synthesis")).unwrap();begin_step(&core,&synthesis);
    let sections=crate::journal_club::SECTION_IDS.iter().map(|id|json!({"id":id,"text":"原始报告正文","figureIds":[],"sourceReferences":[]})).collect::<Vec<_>>();
    finish_step(&core,&synthesis,json!(json!({"sections":sections,"figureRecommendations":[]}).to_string()));
    let saved=record_step(&core,&synthesis)["run"].clone();assert!(saved["report"].is_object(),"{saved}");
    (temp,core,saved)
}
fn report_candidate(core:&Core,run:&Value,id:&str,bad_figure:bool)->Value {
    let origin=json!({"module":"journal-club","objectId":run["id"],"projectId":run["request"]["projectId"]});
    let workspace=crate::workspace_id(&core.root);
    let sections=crate::journal_club::SECTION_IDS.iter().map(|id|json!({"id":id,"title":id,"text":"人工待审核的完整修订正文。","figureIds":if bad_figure{json!(["invented-figure"])}else{json!([])},"sourceReferences":[]})).collect::<Vec<_>>();
    let content=sections.iter().map(|section|format!("## {}\n\n{}",text(section,"title"),text(section,"text"))).collect::<Vec<_>>().join("\n\n");
    let papers=run["request"]["papers"].as_array().unwrap().iter().map(|paper|paper["paperId"].clone()).collect::<Vec<_>>();
    core.call("model.runs.begin",json!({"id":id,"workspaceId":workspace,"origin":origin,"purpose":"Report revision fixture","request":{"prompt":"Revise frozen report","route":{"kind":"agent"},"businessTools":{"formatVersion":1,"artifactDataVersion":1,"workspaceId":workspace,"origin":origin,"toolIds":["business.artifact.submit"],"paperIds":papers,"object":{"kind":"journal-club","id":run["id"],"expectedVersion":run["revision"],"expectedUpdatedAt":run["updatedAt"]},"allowNetwork":false,"maxCalls":5}}})).unwrap();
    core.call("model.runs.finish",json!({"id":id,"workspaceId":workspace,"expectedRevision":1,"state":"completed","result":{"text":content,"artifacts":[{"formatVersion":1,"kind":"journal-club","workspaceId":workspace,"runId":id,"origin":origin,"data":{"title":"修订汇报","content":content,"sections":sections},"sources":[]}]}})).unwrap()["run"].clone()
}
#[test]
fn journal_club_agent_report_adoption_preserves_original_report_steps_and_reopens() {
    let (temp,core,run)=completed_report_fixture();let model=report_candidate(&core,&run,"agent-report-valid",false);
    let args=json!({"workspaceId":run["workspaceId"],"id":run["id"],"expectedRevision":run["revision"],"expectedUpdatedAt":run["updatedAt"],"modelRunId":model["id"],"artifactFingerprint":model["result"]["artifacts"][0]["fingerprint"],"confirmed":true});
    let saved=core.call("journal-club.report.save",args.clone()).unwrap()["run"].clone();
    assert_eq!(saved["report"],run["report"]);assert_eq!(saved["steps"],run["steps"]);assert_eq!(saved["coverage"],run["coverage"]);
    assert_eq!(saved["reviewedReport"]["text"],model["result"]["artifacts"][0]["data"]["content"]);assert_eq!(saved["reportAdoptions"].as_array().unwrap().len(),1);
    assert_eq!(core.call("journal-club.report.save",args).unwrap()["reused"],true);
    let review=core.call("model.runs.artifact.review",json!({"workspaceId":model["workspaceId"],"id":model["id"],"expectedRevision":model["revision"],"artifactFingerprint":model["result"]["artifacts"][0]["fingerprint"],"decision":"accepted","confirmed":true,"target":{"kind":"journal-club","id":saved["id"],"expectedRevision":saved["revision"],"expectedUpdatedAt":saved["updatedAt"]}})).unwrap();assert_eq!(review["review"]["receipt"]["kind"],"journal-club");
    let registered=core.call("journal-club.run.get",json!({"workspaceId":saved["workspaceId"],"id":saved["id"]})).unwrap()["run"].clone();assert_eq!(saved["reportPersistence"]["state"],"adoption-pending");assert_eq!(registered["reportPersistence"]["state"],"adopted");
    drop(core);let reopened=Core::open(temp.path()).unwrap();let restored=reopened.call("journal-club.run.get",json!({"workspaceId":saved["workspaceId"],"id":saved["id"]})).unwrap()["run"].clone();assert_eq!(restored,registered);
}
#[test]
fn journal_club_agent_report_adoption_refuses_stale_unconfirmed_and_unknown_figure_candidates() {
    let (_temp,core,run)=completed_report_fixture();let model=report_candidate(&core,&run,"agent-report-invalid",true);
    let args=json!({"workspaceId":run["workspaceId"],"id":run["id"],"expectedRevision":run["revision"],"expectedUpdatedAt":run["updatedAt"],"modelRunId":model["id"],"artifactFingerprint":model["result"]["artifacts"][0]["fingerprint"],"confirmed":true});
    let before=rows(&core.db.lock().unwrap());
    for (key,value) in [("confirmed",json!(false)),("expectedRevision",json!(999)),("workspaceId",json!("foreign"))] {let mut invalid=args.clone();invalid[key]=value;assert!(core.call("journal-club.report.save",invalid).is_err());}
    assert!(core.call("journal-club.report.save",args).unwrap_err().contains("图片或来源"));assert_eq!(rows(&core.db.lock().unwrap()),before);
}

fn partial_reading_run(id: &str) -> (tempfile::TempDir, Core, Value) {
    let (temp, core, _) = prepared_core();
    let mut metadata = core.paper("paper-old").unwrap();
    metadata["id"] = json!("paper-second");
    metadata["key"] = json!("PAPER002");
    metadata["title"] = json!("Second study");
    metadata["abstract"] = json!("第二篇摘要的原始内容与失败阅读记录保留。");
    core.db.lock().unwrap().execute("INSERT INTO papers SELECT 'paper-second',doi,'PAPER002','Second study','secondstudy',?1,triage,cached_at FROM papers WHERE id='paper-old'",[metadata.to_string()]).unwrap();
    let prepared = core.call("journal-club.prepare",json!({"workspaceId":crate::workspace_id(&core.root),"papers":[{"paperId":"paper-old","metadataOnly":true},{"paperId":"paper-second","metadataOnly":true}]})).unwrap()["prepared"].clone();
    let run = core.call("journal-club.run.start", start_args(&core, prepared, id)).unwrap()["run"].clone();
    let reads = run["steps"].as_array().unwrap().iter().filter(|step| step["kind"] == "read").collect::<Vec<_>>();
    assert_eq!(reads.len(), 2);
    for (index, step) in reads.iter().enumerate() {
        let claim = core.call("journal-club.step.claim", step_args(&core, id, text(step, "id"))).unwrap();
        begin_step(&core, &claim);
        if index == 0 {
            finish_step(&core, &claim, json!("第一篇原阅读结果，未包含第二篇失败内容。"));
        } else {
            core.call("model.runs.finish",json!({"workspaceId":crate::workspace_id(&core.root),"id":claim["modelRunId"],"expectedRevision":1,"state":"failed","inferenceStarted":false,"error":{"category":"unknown","message":"explicit second reading failure","retryable":true}})).unwrap();
        }
        assert_eq!(record_step(&core, &claim)["step"]["state"], if index == 0 { "completed" } else { "failed" });
    }
    let failed = reads[1].clone();
    (temp, core, failed)
}

fn reject_frozen_read_retry(core: &Core, run_id: &str, failed_read: &Value) {
    let before = rows(&core.db.lock().unwrap());
    let mut args = step_args(core, run_id, text(failed_read, "id"));
    args["confirmed"] = json!(true);
    let error = match core.call("journal-club.step.retry", args) {
        Err(error) => error,
        Ok(_) => panic!("frozen synthesis allowed a preceding reading retry"),
    };
    assert!(error.contains("综合"));
    assert_eq!(rows(&core.db.lock().unwrap()), before);
    crate::journal_club::validate_records(&core.db.lock().unwrap()).unwrap();
}

#[test]
fn journal_club_read_retry_rejects_claimed_synthesis_without_model_and_preserves_all_rows() {
    let (_temp, core, failed) = partial_reading_run("club-frozen-claim");
    let claim = core.call("journal-club.step.claim", step_args(&core, "club-frozen-claim", "synthesis")).unwrap();
    assert_eq!(claim["step"]["state"], "claimed");
    assert!(core.call("model.runs.get",json!({"workspaceId":crate::workspace_id(&core.root),"id":claim["modelRunId"]})).is_err());
    assert_eq!(claim["step"]["context"]["readingRecords"].as_array().unwrap().len(), 1);
    reject_frozen_read_retry(&core, "club-frozen-claim", &failed);
}

#[test]
fn journal_club_read_retry_rejects_completed_synthesis_before_failed_parent_save() {
    let (_temp, core, failed) = partial_reading_run("club-frozen-save");
    let claim = core.call("journal-club.step.claim", step_args(&core, "club-frozen-save", "synthesis")).unwrap();
    begin_step(&core, &claim);
    let sections = crate::journal_club::SECTION_IDS.iter().map(|id| json!({"id":id,"text":"只综合第一篇原阅读，第二篇阅读失败。","figureIds":[],"sourceReferences":[]})).collect::<Vec<_>>();
    let answer = json!({"sections":sections,"figureRecommendations":[]}).to_string();
    finish_step(&core, &claim, json!(answer));
    let before_save = rows(&core.db.lock().unwrap());
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_synthesis_parent_save BEFORE UPDATE ON journal_club_steps WHEN NEW.id='synthesis' BEGIN SELECT RAISE(ABORT,'explicit synthesis parent save failure'); END;").unwrap();
    let mut args = step_args(&core, "club-frozen-save", "synthesis");
    args["modelRunId"] = claim["modelRunId"].clone();
    assert!(core.call("journal-club.step.record", args).unwrap_err().contains("explicit synthesis parent save failure"));
    assert_eq!(rows(&core.db.lock().unwrap()), before_save);
    core.db.lock().unwrap().execute_batch("DROP TRIGGER fail_synthesis_parent_save").unwrap();
    reject_frozen_read_retry(&core, "club-frozen-save", &failed);
    let saved = record_step(&core, &claim);
    assert_eq!(saved["run"]["state"], "partial");
    assert_eq!(saved["run"]["coverage"]["counts"]["completedGroups"], 1);
    assert_eq!(saved["run"]["coverage"]["counts"]["failedGroups"], 1);
    assert_eq!(saved["run"]["report"]["sourceModelRunId"], claim["modelRunId"]);
    let model = core.call("model.runs.get",json!({"workspaceId":crate::workspace_id(&core.root),"id":claim["modelRunId"]})).unwrap();
    assert_eq!(model["run"]["result"]["text"], answer);
    assert_eq!(model["run"]["request"]["context"], claim["request"]["context"]);
}

#[test]
fn journal_club_read_retry_rejects_failed_and_retried_synthesis_with_frozen_context() {
    let (_temp, core, failed) = partial_reading_run("club-frozen-failure");
    let claim = core.call("journal-club.step.claim", step_args(&core, "club-frozen-failure", "synthesis")).unwrap();
    begin_step(&core, &claim);
    core.call("model.runs.finish",json!({"workspaceId":crate::workspace_id(&core.root),"id":claim["modelRunId"],"expectedRevision":1,"state":"failed","inferenceStarted":false,"error":{"category":"unknown","message":"explicit synthesis failure","retryable":true}})).unwrap();
    assert_eq!(record_step(&core, &claim)["step"]["state"], "failed");
    reject_frozen_read_retry(&core, "club-frozen-failure", &failed);
    let mut args = step_args(&core, "club-frozen-failure", "synthesis");
    args["confirmed"] = json!(true);
    let retried = core.call("journal-club.step.retry", args).unwrap();
    assert_eq!(retried["step"]["attempt"], 2);
    assert_eq!(retried["step"]["context"], claim["step"]["context"]);
    reject_frozen_read_retry(&core, "club-frozen-failure", &failed);
}

#[test]
fn journal_club_read_retry_before_synthesis_freezes_is_allowed_including_cancelled_queue() {
    for cancelled in [false, true] {
        let (_temp, core, failed) = partial_reading_run("club-unfrozen-retry");
        if cancelled {
            core.call("journal-club.run.cancel",json!({"workspaceId":crate::workspace_id(&core.root),"runId":"club-unfrozen-retry"})).unwrap();
        }
        let mut args = step_args(&core, "club-unfrozen-retry", text(&failed, "id"));
        args["confirmed"] = json!(true);
        if cancelled {args["resumeCancelled"]=json!(true);}
        let retried = core.call("journal-club.step.retry", args).unwrap();
        assert_eq!(retried["step"]["attempt"], 2);
        assert_eq!(retried["step"]["state"], "ready");
        assert_eq!(retried["step"]["attempts"].as_array().unwrap().len(), 1);
        let synthesis = retried["run"]["steps"].as_array().unwrap().iter().find(|step| step["kind"] == "synthesis").unwrap();
        assert!(synthesis["context"].is_null());
        if cancelled {assert_eq!(synthesis["attempts"][0]["state"],"cancelled");}else {assert!(synthesis["attempts"].as_array().unwrap().is_empty());}
        crate::journal_club::validate_records(&core.db.lock().unwrap()).unwrap();
    }
}

#[test]
fn journal_club_fulltext_receipt_and_save_failure_keep_originals_and_reuse_model() {
    let f = crate::attachment_tests::fixture();
    let core = &f.core;
    let prepared=core.call("journal-club.prepare",json!({"workspaceId":crate::workspace_id(&core.root),"papers":[{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}],"maxStepCharacters":2000})).unwrap()["prepared"].clone();
    assert_eq!(prepared["papers"][0]["level"], "fulltext-mineru");
    assert_eq!(prepared["canRun"], true);
    let run = core
        .call(
            "journal-club.run.start",
            start_args(core, prepared, "club-fulltext"),
        )
        .unwrap()["run"]
        .clone();
    let claim = core
        .call(
            "journal-club.step.claim",
            step_args(core, "club-fulltext", text(&run["steps"][0], "id")),
        )
        .unwrap();
    begin_step(core, &claim);
    finish_step(core, &claim, json!("读取正文原组，公式与原来源保持。"));
    let before = core
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT data FROM journal_club_steps WHERE run_id='club-fulltext' AND id=?1",
            [text(&claim["step"], "id")],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_club_save BEFORE UPDATE ON journal_club_steps BEGIN SELECT RAISE(ABORT,'injected club save failure'); END;").unwrap();
    let mut record = step_args(core, "club-fulltext", text(&claim["step"], "id"));
    record["modelRunId"] = claim["modelRunId"].clone();
    assert!(core
        .call("journal-club.step.record", record.clone())
        .is_err());
    assert_eq!(
        core.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT data FROM journal_club_steps WHERE run_id='club-fulltext' AND id=?1",
                [text(&claim["step"], "id")],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        before
    );
    assert_eq!(
        core.call(
            "journal-club.step.claim",
            step_args(core, "club-fulltext", text(&claim["step"], "id"))
        )
        .unwrap()["nextAction"],
        "persist-existing"
    );
    core.db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_club_save")
        .unwrap();
    let saved = core.call("journal-club.step.record", record).unwrap();
    assert_eq!(saved["step"]["coverage"]["complete"], true);
    crate::journal_club::validate_records(&core.db.lock().unwrap()).unwrap();
    assert_eq!(
        core.call(
            "model.runs.list",
            json!({"workspaceId":crate::workspace_id(&core.root)})
        )
        .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn journal_club_synthesis_reports_truncated_child_records_even_after_fulltext_reading() {
    let f = crate::attachment_tests::fixture();
    let core = &f.core;
    let prepared=core.call("journal-club.prepare",json!({"workspaceId":crate::workspace_id(&core.root),"papers":[{"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"}]})).unwrap()["prepared"].clone();
    let run = core
        .call(
            "journal-club.run.start",
            start_args(core, prepared, "club-record-budget"),
        )
        .unwrap()["run"]
        .clone();
    for step in run["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["kind"] == "read")
    {
        let claim = core
            .call(
                "journal-club.step.claim",
                step_args(core, "club-record-budget", text(step, "id")),
            )
            .unwrap();
        begin_step(core, &claim);
        finish_step(core, &claim, json!("模型阅读记录。".repeat(1000)));
        record_step(core, &claim);
    }
    let read = core
        .call(
            "journal-club.run.get",
            json!({"workspaceId":crate::workspace_id(&core.root),"id":"club-record-budget"}),
        )
        .unwrap();
    assert_eq!(read["run"]["coverage"]["partial"], false);
    let claim = core
        .call(
            "journal-club.step.claim",
            step_args(core, "club-record-budget", "synthesis"),
        )
        .unwrap();
    assert!(
        claim["step"]["coverage"]["plannedCharacters"]
            .as_u64()
            .unwrap()
            > 0
    );
    begin_step(core, &claim);
    let sections=crate::journal_club::SECTION_IDS.iter().map(|id|json!({"id":id,"text":"依据已截取的模型阅读记录综合，原始全文先前已分组读取。","figureIds":[],"sourceReferences":[]})).collect::<Vec<_>>();
    finish_step(
        core,
        &claim,
        json!(json!({"sections":sections}).to_string()),
    );
    let saved = record_step(core, &claim);
    assert_eq!(saved["run"]["state"], "partial");
    assert_eq!(saved["run"]["coverage"]["papers"][0]["complete"], true);
    assert_eq!(saved["run"]["coverage"]["synthesis"]["complete"], true);
    assert!(
        saved["run"]["coverage"]["synthesis"]["readingRecordOmittedCharacters"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(saved["run"]["report"]["coverage"], saved["run"]["coverage"]);
}

#[test]
fn journal_club_competing_starts_never_replace_a_different_generation() {
    use std::sync::{Arc, Barrier};
    let (_temp, core, prepared) = prepared_core();
    let first = start_args(&core, prepared, "club-concurrent");
    let mut second = first.clone();
    second["generation"]["model"] = json!("other-model");
    let root = core.root.clone();
    drop(core);
    let gate = Arc::new(Barrier::new(2));
    let values = [first, second]
        .into_iter()
        .map(|args| {
            let root = root.clone();
            let gate = gate.clone();
            std::thread::spawn(move || {
                let core = Core::open(root).unwrap();
                gate.wait();
                core.call("journal-club.run.start", args)
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(values.iter().filter(|value| value.is_ok()).count(), 1);
    assert_eq!(
        values
            .iter()
            .filter(|value| value
                .as_ref()
                .is_err_and(|message| message.contains("不同请求")))
            .count(),
        1
    );
    let core = Core::open(&root).unwrap();
    let run = core
        .call(
            "journal-club.run.get",
            json!({"workspaceId":crate::workspace_id(&root),"id":"club-concurrent"}),
        )
        .unwrap();
    assert!(matches!(
        text(&run["run"]["generation"], "model"),
        "fixture-model" | "other-model"
    ));
    crate::journal_club::validate_records(&core.db.lock().unwrap()).unwrap();
}

#[test]
fn journal_club_pending_terminal_handoff_reopens_without_repeated_inference() {
    let (temp, core, prepared) = prepared_core();
    let run = core
        .call(
            "journal-club.run.start",
            start_args(&core, prepared, "club-pending"),
        )
        .unwrap()["run"]
        .clone();
    let claim = core
        .call(
            "journal-club.step.claim",
            step_args(&core, "club-pending", text(&run["steps"][0], "id")),
        )
        .unwrap();
    begin_step(&core, &claim);
    let packet = json!({"workspaceId":crate::workspace_id(&core.root),"id":claim["modelRunId"],"expectedRevision":1,"state":"completed","inferenceStarted":false,"result":{"text":"已完成但原生待保存的阅读"}});
    core.call("model.runs.finish.handoff",json!({"workspaceId":packet["workspaceId"],"id":packet["id"],"expectedRevision":1,"inferenceFinished":true,"pending":{"formatVersion":1,"packet":packet,"queuedAt":"2026-12-04T00:00:00Z"}})).unwrap();
    drop(core);
    let core = Core::open(temp.path()).unwrap();
    assert_eq!(
        core.call(
            "journal-club.step.claim",
            step_args(&core, "club-pending", text(&claim["step"], "id"))
        )
        .unwrap()["nextAction"],
        "persist-existing"
    );
    core.call("model.runs.finish", packet).unwrap();
    let saved = record_step(&core, &claim);
    assert_eq!(saved["step"]["state"], "completed");
    assert_eq!(saved["step"]["coverage"]["receiptKnown"], false);
    assert_eq!(saved["step"]["coverage"]["sentCharacters"], Value::Null);
    assert_eq!(
        core.call(
            "model.runs.list",
            json!({"workspaceId":crate::workspace_id(&core.root)})
        )
        .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn journal_club_two_paper_nine_section_report_keeps_actual_refs_and_parse_failure_history() {
    let (temp, core, _prepared) = prepared_core();
    let mut metadata = core.paper("paper-old").unwrap();
    metadata["id"] = json!("paper-second");
    metadata["key"] = json!("PAPER002");
    metadata["title"] = json!("Second study");
    metadata["abstract"] = json!("另一篇仅摘要：different calibration method。");
    core.db.lock().unwrap().execute("INSERT INTO papers SELECT 'paper-second',doi,'PAPER002','Second study','secondstudy',?1,triage,cached_at FROM papers WHERE id='paper-old'",[metadata.to_string()]).unwrap();
    let prepared=core.call("journal-club.prepare",json!({"workspaceId":crate::workspace_id(&core.root),"papers":[{"paperId":"paper-old","metadataOnly":true},{"paperId":"paper-second","metadataOnly":true}]})).unwrap()["prepared"].clone();
    let run = core
        .call(
            "journal-club.run.start",
            start_args(&core, prepared, "club-two"),
        )
        .unwrap()["run"]
        .clone();
    let mut refs = Vec::new();
    for step in run["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["kind"] == "read")
    {
        let claim = core
            .call(
                "journal-club.step.claim",
                step_args(&core, "club-two", text(step, "id")),
            )
            .unwrap();
        begin_step(&core, &claim);
        refs.push(claim["step"]["context"]["items"][0]["reference"].clone());
        finish_step(
            &core,
            &claim,
            json!(format!(
                "模型阅读记录，来自 [{}]；这是模型判断。",
                refs.last().unwrap().as_str().unwrap()
            )),
        );
        assert_eq!(record_step(&core, &claim)["step"]["state"], "completed");
    }
    let claim = core
        .call(
            "journal-club.step.claim",
            step_args(&core, "club-two", "synthesis"),
        )
        .unwrap();
    assert!(text(&claim["request"], "prompt").contains("模型阅读记录"));
    begin_step(&core, &claim);
    let mut sections=crate::journal_club::SECTION_IDS.iter().rev().map(|id|json!({"id":id,"title":"标题","text":"摘要级综合，原文事实与模型判断分开。","figureIds":[],"sourceReferences":refs})).collect::<Vec<_>>();
    sections[0]["sourceReferences"] = json!(["UNSENT-EVIDENCE"]);
    finish_step(
        &core,
        &claim,
        json!(json!({"sections":sections}).to_string()),
    );
    let failed = record_step(&core, &claim);
    assert_eq!(failed["step"]["state"], "failed");
    assert_eq!(failed["run"]["state"], "needs-attention");
    assert!(failed["run"]["report"].is_null());
    assert_eq!(record_step(&core, &claim)["reused"], true);
    let mut retry = step_args(&core, "club-two", "synthesis");
    retry["confirmed"] = json!(true);
    let retried = core.call("journal-club.step.retry", retry).unwrap();
    assert_eq!(retried["run"]["id"], "club-two");
    assert_eq!(retried["run"]["state"], "prepared");
    assert_eq!(retried["nextAction"], "generate");
    assert_eq!(retried["step"]["attempt"], 2);
    assert!(retried["step"]["sourceModelRunId"].is_null());
    assert!(retried["step"]["resultFingerprint"].is_null());
    assert!(retried["step"]["error"].is_null());
    assert_eq!(retried["step"]["coverage"]["complete"], false);
    assert_eq!(
        retried["run"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|step| step["id"] == "synthesis")
            .unwrap()["modelRunId"],
        retried["step"]["modelRunId"]
    );
    let retry_claim = core
        .call(
            "journal-club.step.claim",
            step_args(&core, "club-two", "synthesis"),
        )
        .unwrap();
    assert!(text(&retry_claim, "modelRunId").ends_with("-a2"));
    begin_step(&core, &retry_claim);
    sections[0]["sourceReferences"] = json!(refs);
    finish_step(
        &core,
        &retry_claim,
        json!(format!("```json\n{}\n```", json!({"sections":sections}))),
    );
    // A2 may finish before the UI registers the step. Its backup must restore
    // as persist-existing, independently of the retained A1 failure record.
    crate::journal_club::validate_records(&core.db.lock().unwrap()).unwrap();
    let backup = core.call("backup", json!({})).unwrap();
    let restored_temp = tempfile::tempdir().unwrap();
    fs::write(
        restored_temp.path().join(".research-workbench.json"),
        json!({"schemaVersion":1,"id":crate::workspace_id(&core.root),"paths":crate::CorePaths::defaults(restored_temp.path()).describe()}).to_string(),
    ).unwrap();
    let restored = Core::open(restored_temp.path()).unwrap();
    let restored_backup = restored.paths.backups_dir.join("a2-finished-before-record");
    copy_tree(Path::new(text(&backup, "path")), &restored_backup);
    assert_eq!(
        restored
            .call(
                "backup.restore",
                json!({"path":restored_backup,"confirmed":true})
            )
            .unwrap()["databaseRestored"],
        true
    );
    assert_eq!(
        restored
            .call(
                "journal-club.step.claim",
                step_args(&restored, "club-two", "synthesis")
            )
            .unwrap()["nextAction"],
        "persist-existing"
    );
    let restored_report = record_step(&restored, &retry_claim);
    assert_eq!(restored_report["run"]["state"], "partial");
    assert_eq!(
        restored_report["run"]["report"]["sections"]
            .as_array()
            .unwrap()
            .len(),
        9
    );
    let saved = record_step(&core, &retry_claim);
    assert_eq!(saved["run"]["state"], "partial");
    assert_eq!(
        saved["run"]["report"]["sections"].as_array().unwrap().len(),
        9
    );
    assert_eq!(saved["run"]["report"]["sections"][0]["id"], "background");
    assert_eq!(saved["run"]["coverage"]["counts"]["completedGroups"], 2);
    assert_eq!(saved["run"]["coverage"]["counts"]["abstractOnly"], 2);
    let old_model = core
        .call(
            "model.runs.get",
            json!({"workspaceId":crate::workspace_id(&core.root),"id":claim["modelRunId"]}),
        )
        .unwrap();
    assert!(text(&old_model["run"]["result"], "text").contains("UNSENT-EVIDENCE"));
    let report = saved["run"]["report"].clone();
    drop(core);
    let core = Core::open(temp.path()).unwrap();
    assert_eq!(
        core.call(
            "journal-club.run.get",
            json!({"workspaceId":crate::workspace_id(&core.root),"id":"club-two"})
        )
        .unwrap()["run"]["report"],
        report
    );
}

#[test]
fn journal_club_start_preserves_duplicate_and_unknown_claim_without_new_inference() {
    let (temp, core, prepared) = prepared_core();
    let args = start_args(&core, prepared, "club-reopen");
    let run = core.call("journal-club.run.start", args.clone()).unwrap()["run"].clone();
    assert_eq!(run["assetsReady"], true);
    assert!(run["coverage"]["partial"].as_bool().unwrap());
    assert_eq!(
        core.call("journal-club.run.start", args.clone()).unwrap()["reused"],
        true
    );
    let mut changed = args.clone();
    changed["generation"]["model"] = json!("different");
    assert!(core
        .call("journal-club.run.start", changed)
        .unwrap_err()
        .contains("不同请求"));
    let step_id = text(&run["steps"][0], "id");
    let claim = core
        .call(
            "journal-club.step.claim",
            step_args(&core, "club-reopen", step_id),
        )
        .unwrap();
    assert_eq!(claim["nextAction"], "generate");
    assert_eq!(claim["request"]["model"], "fixture-model");
    // A crash between claim and model begin is ambiguous. Reopening cannot run it twice.
    assert_eq!(
        core.call(
            "journal-club.step.claim",
            step_args(&core, "club-reopen", step_id)
        )
        .unwrap()["nextAction"],
        "needs-attention"
    );
    begin_step(&core, &claim);
    assert_eq!(
        core.call(
            "journal-club.step.claim",
            step_args(&core, "club-reopen", step_id)
        )
        .unwrap()["nextAction"],
        "wait"
    );
    drop(core);
    let core = Core::open(temp.path()).unwrap();
    assert_eq!(
        core.call(
            "journal-club.step.claim",
            step_args(&core, "club-reopen", step_id)
        )
        .unwrap()["nextAction"],
        "needs-attention"
    );
    assert_eq!(
        core.call(
            "model.runs.list",
            json!({"workspaceId":crate::workspace_id(&core.root)})
        )
        .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn journal_club_record_rejects_injected_text_and_persists_terminal_model_only() {
    let (_temp, core, prepared) = prepared_core();
    let run = core
        .call(
            "journal-club.run.start",
            start_args(&core, prepared, "club-record"),
        )
        .unwrap()["run"]
        .clone();
    let step_id = text(&run["steps"][0], "id");
    let args = step_args(&core, "club-record", step_id);
    let claim = core.call("journal-club.step.claim", args.clone()).unwrap();
    begin_step(&core, &claim);
    let model_id = text(&claim, "modelRunId");
    let refs = claim["step"]["context"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["reference"].clone())
        .collect::<Vec<_>>();
    let receipt = json!({"readingBudget":{"scientificCharacters":claim["step"]["coverage"]["plannedCharacters"],"omittedCharacters":0,"providedReferences":refs,"omittedReferences":[],"omittedPassageReferences":[]}});
    core.call("model.runs.finish",json!({"workspaceId":crate::workspace_id(&core.root),"id":model_id,"expectedRevision":1,"state":"completed","inferenceStarted":false,"result":{"text":"已保存的阅读记录","evidenceReceipt":receipt}})).unwrap();
    let mut record = args.clone();
    record["modelRunId"] = claim["modelRunId"].clone();
    record["text"] = json!("外部伪造");
    assert!(core
        .call("journal-club.step.record", record.clone())
        .is_err());
    record.as_object_mut().unwrap().remove("text");
    let saved = core
        .call("journal-club.step.record", record.clone())
        .unwrap();
    assert_eq!(saved["step"]["resultText"], "已保存的阅读记录");
    assert_eq!(saved["step"]["coverage"]["receiptKnown"], true);
    assert_eq!(saved["step"]["coverage"]["complete"], true);
    assert_eq!(
        core.call("journal-club.step.record", record).unwrap()["reused"],
        true
    );
    let db = core.db.lock().unwrap();
    crate::journal_club::validate_records(&db).unwrap();
    let original: String = db
        .query_row(
            "SELECT data FROM model_runs WHERE id=?1",
            [model_id],
            |row| row.get(0),
        )
        .unwrap();
    for (parent, key, value) in [
        ("request", "cwd", json!("C:/other-workspace")),
        ("request", "generation", json!({"model":"other-model"})),
        ("request", "configurationSource", json!("other-source")),
        (
            "request",
            "route",
            json!({"kind":"provider","providerId":"other"}),
        ),
        ("request", "prompt", json!("different original request")),
        ("request", "context", json!({"items":[]})),
        ("origin", "cwd", json!("C:/other-workspace")),
        ("origin", "projectId", json!("other-project")),
        ("", "purpose", json!("different purpose")),
    ] {
        let mut changed: Value = serde_json::from_str(&original).unwrap();
        if parent.is_empty() {
            changed[key] = value;
        } else {
            changed[parent][key] = value;
        }
        db.execute(
            "UPDATE model_runs SET data=?1 WHERE id=?2",
            rusqlite::params![changed.to_string(), model_id],
        )
        .unwrap();
        assert!(
            crate::journal_club::validate_records(&db)
                .unwrap_err()
                .contains("子任务身份不一致"),
            "{parent}.{key} must match the frozen journal-club request during recovery"
        );
    }
    db.execute(
        "UPDATE model_runs SET data=?1 WHERE id=?2",
        rusqlite::params![original, model_id],
    )
    .unwrap();
    crate::journal_club::validate_records(&db).unwrap();
}

fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
fn rows(db: &Connection) -> BTreeMap<String, Vec<String>> {
    let mut tables=db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '%fts%' ORDER BY name").unwrap();
    let names = tables
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    names
        .into_iter()
        .map(|name| {
            let mut query = db
                .prepare(&format!("SELECT * FROM \"{}\"", name.replace('"', "\"\"")))
                .unwrap();
            let columns = query.column_count();
            let refreshed = if name == "note_projections" {
                query
                    .column_names()
                    .iter()
                    .position(|column| *column == "updated_at")
            } else {
                None
            };
            let mut values = query
                .query_map([], |row| {
                    Ok(format!(
                        "{:?}",
                        (0..columns)
                            .map(|i| if refreshed == Some(i) {
                                Ok(SqlValue::Null)
                            } else {
                                row.get::<_, SqlValue>(i)
                            })
                            .collect::<Result<Vec<_>, _>>()?
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            values.sort();
            (name, values)
        })
        .collect()
}
fn file_hashes(root: &Path) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            for (path, sha) in file_hashes(&entry.path()) {
                result.insert(
                    format!("{}/{}", entry.file_name().to_string_lossy(), path),
                    sha,
                );
            }
        } else {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("workbench.sqlite") && name != ".research-workbench.json" {
                result.insert(name, hash(&fs::read(entry.path()).unwrap()));
            }
        }
    }
    result
}

#[test]
fn journal_club_051_second_step_failure_retries_only_it_and_preserves_first_checkpoint() {
    let (temp,core,failed)=partial_reading_run("club-051-retry");
    let first_raw:String=core.db.lock().unwrap().query_row("SELECT data FROM journal_club_steps WHERE run_id='club-051-retry' AND ordinal=0",[],|row|row.get(0)).unwrap();
    let before=core.call("journal-club.run.get",json!({"workspaceId":crate::workspace_id(&core.root),"id":"club-051-retry"})).unwrap()["run"].clone();
    let first=before["steps"][0].clone();assert!(first["checkpoint"]["inputFingerprint"].is_string());assert_eq!(first["checkpoint"]["resultSaved"],true);
    let mut retry=step_args(&core,"club-051-retry",text(&failed,"id"));retry["confirmed"]=json!(true);retry["expectedRevision"]=before["revision"].clone();
    let ready=core.call("journal-club.step.retry",retry.clone()).unwrap();assert_eq!(ready["step"]["attempt"],2);
    assert!(core.call("journal-club.step.retry",retry).unwrap_err().contains("版本已变化"));
    let claim=core.call("journal-club.step.claim",step_args(&core,"club-051-retry",text(&failed,"id"))).unwrap();begin_step(&core,&claim);finish_step(&core,&claim,json!("第二篇恢复的阅读记录"));record_step(&core,&claim);
    let synth=core.call("journal-club.step.claim",step_args(&core,"club-051-retry","synthesis")).unwrap();begin_step(&core,&synth);
    let sections=crate::journal_club::SECTION_IDS.iter().map(|id|json!({"id":id,"text":"三步隔离任务的最终汇报","figureIds":[],"sourceReferences":[]})).collect::<Vec<_>>();finish_step(&core,&synth,json!(json!({"sections":sections,"figureRecommendations":[]}).to_string()));
    let completed=record_step(&core,&synth)["run"].clone();assert!(completed["report"].is_object());assert_eq!(completed["steps"][0]["checkpoint"],first["checkpoint"]);
    let after_raw:String=core.db.lock().unwrap().query_row("SELECT data FROM journal_club_steps WHERE run_id='club-051-retry' AND ordinal=0",[],|row|row.get(0)).unwrap();assert_eq!(after_raw,first_raw);
    let raw_run:Value=serde_json::from_str(&core.db.lock().unwrap().query_row("SELECT data FROM journal_club_runs WHERE id='club-051-retry'",[],|row|row.get::<_,String>(0)).unwrap()).unwrap();
    assert!(raw_run.get("active").is_none());assert!(raw_run.get("executionState").is_none());assert!(raw_run.get("reportPersistence").is_none());assert!(raw_run["recoveryBudget"].get("reservedAttempts").is_none());
    let raw_step:Value=serde_json::from_str(&after_raw).unwrap();assert!(raw_step.get("checkpoint").is_none());assert!(raw_step.get("nextAction").is_none());
    drop(core);let reopened=Core::open(temp.path()).unwrap();let restored=reopened.call("journal-club.run.get",json!({"workspaceId":crate::workspace_id(&reopened.root),"id":"club-051-retry"})).unwrap();assert_eq!(restored["run"]["report"],completed["report"]);assert_eq!(restored["run"]["steps"][1]["attempts"][0]["state"],"failed");
}

#[test]
fn journal_club_051_interrupted_claim_requires_confirmation_and_keeps_unknown_attempt() {
    let (temp,core,prepared)=prepared_core();let run=core.call("journal-club.run.start",start_args(&core,prepared,"club-051-interrupted")).unwrap()["run"].clone();
    let claim=core.call("journal-club.step.claim",step_args(&core,text(&run,"id"),text(&run["steps"][0],"id"))).unwrap();
    drop(core);let core=Core::open(temp.path()).unwrap();let view=core.call("journal-club.run.get",json!({"workspaceId":crate::workspace_id(&core.root),"id":run["id"]})).unwrap()["run"].clone();assert_eq!(view["executionState"],"interrupted");assert_eq!(view["steps"][0]["active"],false);
    let mut retry=step_args(&core,text(&run,"id"),text(&run["steps"][0],"id"));retry["confirmed"]=json!(true);
    assert!(core.call("journal-club.step.retry",retry.clone()).is_err());retry["resultUnknownConfirmed"]=json!(true);let ready=core.call("journal-club.step.retry",retry).unwrap();assert_ne!(ready["step"]["modelRunId"],claim["modelRunId"]);assert_eq!(ready["step"]["attempts"][0]["resultKnown"],false);assert_eq!(ready["step"]["attempts"][0]["modelRunId"],claim["modelRunId"]);
}

#[test]
fn journal_club_051_failed_tool_readback_keeps_saved_response_and_failed_step() {
    let (temp,core,prepared)=prepared_core();
    let run=core.call("journal-club.run.start",start_args(&core,prepared,"club-051-tool-readback")).unwrap()["run"].clone();
    let claim=core.call("journal-club.step.claim",step_args(&core,text(&run,"id"),text(&run["steps"][0],"id"))).unwrap();
    let current=core.call("journal-club.run.get",json!({"workspaceId":run["workspaceId"],"id":run["id"]})).unwrap()["run"].clone();
    let request=&claim["request"];
    let generation=json!({"model":request["model"],"reasoningEffort":request["reasoningEffort"]});
    let tools=json!({"formatVersion":1,"workspaceId":run["workspaceId"],"origin":request["origin"],"toolIds":["business.task.read"],"paperIds":[],"object":{"kind":"journal-club","id":run["id"],"expectedVersion":current["revision"],"expectedUpdatedAt":current["updatedAt"]},"allowNetwork":false,"maxCalls":5});
    core.call("model.runs.begin",json!({"workspaceId":run["workspaceId"],"id":claim["modelRunId"],"origin":request["origin"],"purpose":request["purpose"],"request":{"prompt":request["prompt"],"context":request["context"],"route":request["route"],"cwd":request["cwd"],"cwdAudit":request["cwdAudit"],"generation":generation,"configurationSource":request["configurationSource"],"conversation":{"mode":"fresh"},"businessTools":tools}})).unwrap();
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_051_tool_receipt BEFORE UPDATE ON model_runs WHEN json_array_length(json_extract(NEW.data,'$.toolTrace'))>0 BEGIN SELECT RAISE(ABORT,'injected club receipt interruption'); END;").unwrap();
    let interrupted=core.call("business.tools.call",json!({"workspaceId":run["workspaceId"],"runId":claim["modelRunId"],"callId":"read","toolId":"business.task.read","arguments":{"kind":"journal-club","id":run["id"]}})).unwrap_err();
    assert!(interrupted.contains("injected club receipt"));
    core.db.lock().unwrap().execute_batch("DROP TRIGGER fail_051_tool_receipt").unwrap();
    finish_step(&core,&claim,json!("原模型响应已保存，工具结果尚未核对。"));
    let before=core.call("journal-club.run.get",json!({"workspaceId":run["workspaceId"],"id":run["id"]})).unwrap()["run"].clone();
    assert_eq!(before["steps"][0]["unconfirmedToolCalls"],1);assert_eq!(before["steps"][0]["nextAction"],"needs-attention");
    drop(core);
    let core=Core::open(temp.path()).unwrap();
    core.call("journal-club.run.cancel",json!({"workspaceId":run["workspaceId"],"runId":run["id"]})).unwrap();
    let checked=core.call("business.tools.reconcile",json!({"workspaceId":run["workspaceId"],"runId":claim["modelRunId"],"callId":"read","expectedRevision":2,"confirmed":true})).unwrap();
    assert_eq!(checked["state"],"failed");assert_eq!(checked["receipt"]["recovery"]["sourceVerified"],false);
    let recorded=record_step(&core,&claim);
    assert_eq!(recorded["step"]["state"],"failed");assert_eq!(recorded["step"]["error"]["category"],"source-read");assert_eq!(recorded["step"]["resultText"],"原模型响应已保存，工具结果尚未核对。");
    assert_eq!(recorded["run"]["state"],"cancelled");assert_eq!(recorded["run"]["steps"][0]["unconfirmedToolCalls"],0);
    assert_eq!(core.db.lock().unwrap().query_row("SELECT count(*) FROM model_runs",[],|row|row.get::<_,i64>(0)).unwrap(),1);
}

#[test]
fn journal_club_051_cancel_requires_explicit_resume_and_restores_unstarted_queue() {
    let (_temp,core,failed)=partial_reading_run("club-051-cancel");core.call("journal-club.run.cancel",json!({"workspaceId":crate::workspace_id(&core.root),"runId":"club-051-cancel"})).unwrap();
    let mut retry=step_args(&core,"club-051-cancel",text(&failed,"id"));retry["confirmed"]=json!(true);assert!(core.call("journal-club.step.retry",retry.clone()).unwrap_err().contains("明确恢复"));retry["resumeCancelled"]=json!(true);
    let ready=core.call("journal-club.step.retry",retry).unwrap();assert_eq!(ready["run"]["steps"][0]["state"],"completed");assert_eq!(ready["run"]["steps"][1]["state"],"ready");assert_eq!(ready["run"]["steps"][2]["state"],"ready");assert_eq!(ready["run"]["steps"][2]["attempts"][0]["state"],"cancelled");
}

#[test]
fn journal_club_051_adoption_failure_recovers_only_registration_once_after_reopen() {
    let (temp,core,run)=completed_report_fixture();let model=report_candidate(&core,&run,"club-051-adoption-model",false);
    let args=json!({"workspaceId":run["workspaceId"],"id":run["id"],"expectedRevision":run["revision"],"expectedUpdatedAt":run["updatedAt"],"modelRunId":model["id"],"artifactFingerprint":model["result"]["artifacts"][0]["fingerprint"],"confirmed":true});let saved=core.call("journal-club.report.save",args.clone()).unwrap()["run"].clone();assert_eq!(saved["reportPersistence"]["state"],"adoption-pending");
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_051_adoption BEFORE UPDATE ON model_runs WHEN json_array_length(json_extract(NEW.data,'$.artifactReviews'))>0 BEGIN SELECT RAISE(ABORT,'injected adoption registration failure'); END;").unwrap();
    let recover=json!({"workspaceId":run["workspaceId"],"id":run["id"],"expectedRevision":saved["revision"],"confirmed":true});assert!(core.call("journal-club.report.recover",recover.clone()).unwrap_err().contains("injected adoption"));
    assert_eq!(core.call("journal-club.run.get",json!({"workspaceId":run["workspaceId"],"id":run["id"]})).unwrap()["run"]["reviewedReport"],saved["reviewedReport"]);
    let count:i64=core.db.lock().unwrap().query_row("SELECT count(*) FROM model_runs",[],|row|row.get(0)).unwrap();drop(core);
    let core=Core::open(temp.path()).unwrap();core.db.lock().unwrap().execute_batch("DROP TRIGGER fail_051_adoption").unwrap();let recovered=core.call("journal-club.report.recover",recover.clone()).unwrap();assert_eq!(recovered["run"]["reportPersistence"]["state"],"adopted");assert_eq!(recovered["run"]["reportAdoptions"].as_array().unwrap().len(),1);assert_eq!(recovered["run"]["steps"],saved["steps"]);
    assert_eq!(core.call("journal-club.report.recover",recover).unwrap()["reused"],true);assert_eq!(core.db.lock().unwrap().query_row("SELECT count(*) FROM model_runs",[],|row|row.get::<_,i64>(0)).unwrap(),count);
    let second=report_candidate(&core,&recovered["run"],"club-051-human-review",false);let updated=core.call("journal-club.report.save",json!({"workspaceId":run["workspaceId"],"id":run["id"],"expectedRevision":recovered["run"]["revision"],"expectedUpdatedAt":recovered["run"]["updatedAt"],"modelRunId":second["id"],"artifactFingerprint":second["result"]["artifacts"][0]["fingerprint"],"confirmed":true})).unwrap();
    assert!(core.call("journal-club.report.recover",json!({"workspaceId":run["workspaceId"],"id":run["id"],"expectedRevision":saved["revision"],"confirmed":true})).unwrap_err().contains("版本已变化"));assert_eq!(updated["run"]["reviewedReport"]["sourceModelRunId"],second["id"]);
}

#[test]
fn journal_club_051_source_change_reprepares_direct_step_and_synthesis_preserving_success() {
    let (_temp,core,_failed)=partial_reading_run("club-051-source");let before=core.call("journal-club.run.get",json!({"workspaceId":crate::workspace_id(&core.root),"id":"club-051-source"})).unwrap()["run"].clone();
    let mut paper=core.paper("paper-second").unwrap();paper["abstract"]=json!("更新后的第二篇摘要，保留原失败与第一篇阅读。");core.db.lock().unwrap().execute("UPDATE papers SET metadata=?1 WHERE id='paper-second'",[paper.to_string()]).unwrap();
    let changed=core.call("journal-club.run.get",json!({"workspaceId":crate::workspace_id(&core.root),"id":"club-051-source"})).unwrap()["run"].clone();assert_eq!(changed["sourceChanges"][0]["paperId"],"paper-second");
    let prepared=core.call("journal-club.run.reprepare",json!({"workspaceId":crate::workspace_id(&core.root),"id":"club-051-source","expectedRevision":before["revision"],"confirmed":true})).unwrap();assert_eq!(prepared["repreparedStepIds"],json!(["p2-g1","synthesis"]));assert_eq!(prepared["run"]["steps"][0],before["steps"][0]);assert_eq!(prepared["run"]["steps"][1]["attempt"],2);assert_eq!(prepared["run"]["steps"][1]["attempts"][0]["state"],"failed");
    crate::journal_club::validate_records(&core.db.lock().unwrap()).unwrap();
}

#[test]
fn journal_club_051_recovery_budget_keeps_reservations_and_blocks_the_next_attempt() {
    let (_temp,core,prepared)=prepared_core();let run=core.call("journal-club.run.start",start_args(&core,prepared,"club-051-budget")).unwrap()["run"].clone();let step=text(&run["steps"][0],"id");let max=run["recoveryBudget"]["maxAttempts"].as_u64().unwrap();
    for attempt in 1..=max {
        let claim=core.call("journal-club.step.claim",step_args(&core,text(&run,"id"),step)).unwrap();begin_step(&core,&claim);
        core.call("model.runs.finish",json!({"workspaceId":run["workspaceId"],"id":claim["modelRunId"],"expectedRevision":1,"state":"failed","inferenceStarted":false,"error":{"category":"unknown","message":"isolated budget failure","retryable":true}})).unwrap();let failed=record_step(&core,&claim);
        assert_eq!(failed["run"]["recoveryBudget"]["reservedAttempts"],attempt);assert!(failed["run"]["recoveryBudget"]["preparedInputCharacters"].as_u64().unwrap()>0);assert!(failed["run"]["recoveryBudget"]["actualTokens"].is_null());
        let mut retry=step_args(&core,text(&run,"id"),step);retry["confirmed"]=json!(true);if attempt<max {core.call("journal-club.step.retry",retry).unwrap();}else {assert!(core.call("journal-club.step.retry",retry).unwrap_err().contains("预算"));}
    }
    assert_eq!(core.db.lock().unwrap().query_row("SELECT count(*) FROM model_runs",[],|row|row.get::<_,i64>(0)).unwrap(),max as i64);
}

#[test]
fn journal_club_051_reprepare_keeps_old_report_and_model_records_without_regeneration() {
    let (_temp,core,run)=completed_report_fixture();let mut paper=core.paper("paper-old").unwrap();paper["abstract"]=json!("已完成后来源变更，原汇报必须保留。");core.db.lock().unwrap().execute("UPDATE papers SET metadata=?1 WHERE id='paper-old'",[paper.to_string()]).unwrap();
    let count:i64=core.db.lock().unwrap().query_row("SELECT count(*) FROM model_runs",[],|row|row.get(0)).unwrap();let refreshed=core.call("journal-club.run.reprepare",json!({"workspaceId":run["workspaceId"],"id":run["id"],"expectedRevision":run["revision"],"confirmed":true})).unwrap();
    assert!(refreshed["run"]["report"].is_null());assert_eq!(refreshed["run"]["reportHistory"][0]["report"],run["report"]);assert_eq!(refreshed["modelCalls"],0);assert_eq!(core.db.lock().unwrap().query_row("SELECT count(*) FROM model_runs",[],|row|row.get::<_,i64>(0)).unwrap(),count);crate::journal_club::validate_records(&core.db.lock().unwrap()).unwrap();
}

#[test]
#[ignore = "Requires the actual frozen Stage C replay via RWB_C_FREEZE_REPLAY; never relabel a synthetic schema."]
fn journal_club_actual_stage_c_schema5_replay_preserves_every_business_row_and_file() {
    let source = std::path::PathBuf::from(
        std::env::var("RWB_C_FREEZE_REPLAY").expect("RWB_C_FREEZE_REPLAY required"),
    );
    let source_before = file_hashes(&source);
    let source_db_before = hash(&fs::read(source.join("workbench.sqlite")).unwrap());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("replay");
    copy_tree(&source, &root);
    let db = Connection::open(root.join("workbench.sqlite")).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        5
    );
    let before = rows(&db);
    drop(db);
    let before_files = file_hashes(&root);
    let manifest_path = root.join(".research-workbench.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let workspace_id = manifest["id"].clone();
    manifest["paths"] = crate::CorePaths::defaults(&root).describe();
    fs::write(manifest_path, manifest.to_string()).unwrap();
    for _ in 0..2 {
        let core = Core::open(&root).unwrap();
        assert_eq!(crate::workspace_id(&root), workspace_id);
        assert_eq!(
            core.call("status", json!({})).unwrap()["schemaVersion"],
            crate::SCHEMA_VERSION
        );
        let after = rows(&core.db.lock().unwrap());
        for (table, values) in &before {
            assert_eq!(
                after.get(table),
                Some(values),
                "Stage C table {table} changed"
            );
        }
        let (skills, projects, models) = {
            let db = core.db.lock().unwrap();
            let skills = db
                .prepare("SELECT skill_id,revision FROM skill_versions ORDER BY skill_id,revision")
                .unwrap()
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            let projects = db
                .prepare("SELECT id FROM projects ORDER BY id")
                .unwrap()
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            let models = db
                .prepare("SELECT id FROM model_runs ORDER BY id")
                .unwrap()
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            (skills, projects, models)
        };
        for (id, revision) in &skills {
            let read = core
                .call(
                    "skills.read",
                    json!({"workspaceId":workspace_id,"id":id,"revision":revision}),
                )
                .unwrap();
            assert_eq!(read["skill"]["revision"], *revision);
            assert!(!text(&read, "instructions").is_empty());
        }
        for id in &projects {
            let read = core.call("projects.get", json!({"id":id})).unwrap();
            assert_eq!(read["project"]["id"], id.as_str());
        }
        for id in &models {
            let read = core
                .call(
                    "model.runs.get",
                    json!({"workspaceId":workspace_id,"id":id}),
                )
                .unwrap();
            assert_eq!(read["run"]["id"], id.as_str());
            assert_eq!(read["run"]["active"], false);
        }
        let after_reads = rows(&core.db.lock().unwrap());
        for (table, values) in &before {
            assert_eq!(
                after_reads.get(table),
                Some(values),
                "Stage C readback changed {table}"
            );
        }
        println!("Schema 5 readback: {} retained Skill versions, {} projects, {} model runs readable with original workspace identity.",skills.len(),projects.len(),models.len());
        drop(core);
        for (path, sha) in &before_files {
            assert_eq!(
                file_hashes(&root).get(path),
                Some(sha),
                "Stage C file {path} changed"
            );
        }
    }
    assert_eq!(file_hashes(&source), source_before);
    assert_eq!(
        hash(&fs::read(source.join("workbench.sqlite")).unwrap()),
        source_db_before
    );
    println!("Actual Schema 5 replay: {} business tables and {} original files preserved across migration and two opens; source database SHA {} unchanged. FTS rebuild and note_projections.updated_at refresh are existing migration derivatives, independently excluded from byte comparison.",before.len(),before_files.len(),source_db_before);
}
