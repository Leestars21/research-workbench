use super::*;

fn single(f: &Fixture, outcome: Value, route: &str) -> Value {
    f.core
        .call("paper.detail", json!({"paperId":f.paper["id"]}))
        .unwrap();
    let start = f.core.call("summaries.run.start",json!({"paperId":f.paper["id"],"attachmentKey":A,"regenerate":true,"route":{"kind":route}})).unwrap();
    f.core.call("summaries.run.record",json!({"runId":start["next"]["runId"],"stepId":start["next"]["stepId"],"outcome":outcome})).unwrap()
}

#[test]
fn summary_step_observations_keep_the_original_model_and_answer_for_all_terminal_states() {
    for status in ["done", "failed", "cancelled"] {
        let f = fixture();
        let activity = json!({"startedAt":10,"updatedAt":11,"finishedAt":12,"phase":"processing","milestones":[],"status":if status=="done"{"completed"}else{status},"operationId":"actual-operation","events":[{"sequence":1,"at":11,"kind":"error","label":"access_token=private-token"}],"eventCount":1});
        let saved = single(&f, json!({"status":status,"text":"Original saved answer","category":"service","message":"Original failure","modelRunId":"original-model-run","activity":activity}), "agent");
        let run = &saved["run"];
        assert_eq!(run["steps"][0]["modelRunId"], "original-model-run");
        assert_eq!(run["steps"][0]["activity"]["operationId"], "actual-operation");
        assert!(!run["steps"][0]["activity"].to_string().contains("private-token"));
        assert_eq!(run["steps"][0]["text"], "Original saved answer");
        let reread = f.core.call("summaries.run.get", json!({"runId":run["id"]})).unwrap();
        assert_eq!(reread["run"]["steps"][0]["activity"], run["steps"][0]["activity"]);
        if status == "done" {
            assert_eq!(run["steps"][0]["text"], "Original saved answer");
            assert_eq!(saved["summary"]["steps"][0]["modelRunId"], "original-model-run");
            assert_eq!(saved["summary"]["steps"][0]["activity"], run["steps"][0]["activity"]);
        }
    }
}

#[test]
fn detailed_reading_keeps_the_end_of_a_document_above_the_old_global_limit() {
    let f = fixture();
    f.core
        .call("paper.detail", json!({"paperId":f.paper["id"]}))
        .unwrap();
    let method = format!(
        "{}\n\nLATE_METHOD_FORMULA $$y = x^2$$ and its final definition.",
        "Calibration background and ordinary technical detail. ".repeat(4500)
    );
    assert!(method.chars().count() > 200_000);
    let blocks = json!([
        {"type":"text","text":"1. Introduction","text_level":2,"page_idx":0},
        {"type":"text","text":"The paper studies calibration.","page_idx":0},
        {"type":"text","text":"2. Methodology","text_level":2,"page_idx":1},
        {"type":"text","text":method,"page_idx":1},
        {"type":"text","text":"3. Results","text_level":2,"page_idx":2},
        {"type":"text","text":"FINAL_RESULTS_MARKER: RMSE is 0.1 MPa.","page_idx":2}
    ]);
    fs::write(
        f.caches.join("101").join("content_list.json"),
        blocks.to_string(),
    )
    .unwrap();
    fs::write(f.caches.join("101").join("full.md"), "# rewritten").unwrap();
    f.core.mineru_invalidate();
    let args = json!({"papers":[{"paperId":f.paper["id"],"attachmentKey":A}],"templateId":"builtin-detailed","regenerate":true,"maxCharacters":12000});
    let prepared = f.core.call("summaries.prepare", args).unwrap();
    let plan = prepared["items"][0]["readingPlan"].clone();
    assert!(plan["calls"].as_u64().unwrap() > 4, "{prepared}");
    assert_eq!(plan["complete"], true);
    let started = f.core.call("summaries.run.start",json!({"paperId":f.paper["id"],"attachmentKey":A,"templateId":"builtin-detailed","regenerate":true,"maxCharacters":12000,"expectedPlanFingerprint":plan["fingerprint"]})).unwrap();
    assert_eq!(started["run"]["stepsTotal"], plan["calls"]);
    let seen = std::cell::RefCell::new((false, false, false));
    let final_note = "## 1. 论文基本信息\n\n题录。\n\n## 2. 整体概括\n\n摘要。\n\n## 3. 方法部分\n\n方法。\n\n## 4. 数据集与实验设置\n\n实验。\n\n## 5. 实验结果与分析\n\n结果。\n\n## 6. 论文局限性\n\n局限。\n\n## 7. 对我的启发\n\n启发。\n\n## 8. 关键术语表\n\n术语。\n\n## 9. 一句话总结\n\n总结。";
    let ended = drive(&f.core, &started, |request| {
        if request["kind"] == "merge" {
            let prompt = text(request, "prompt");
            assert!(prompt.contains("## 9. 一句话总结") && prompt.contains("当前材料未提供"));
            seen.borrow_mut().2 = true;
            done(final_note)
        } else {
            assert!(request["context"]["characters"].as_u64().unwrap() <= 12000);
            for item in request["context"]["items"].as_array().unwrap() {
                let quote = text(item, "quote");
                if quote.contains("LATE_METHOD_FORMULA") {
                    seen.borrow_mut().0 = true;
                }
                if quote.contains("FINAL_RESULTS_MARKER") {
                    seen.borrow_mut().1 = true;
                }
            }
            done("本范围讲解已保存。")
        }
    });
    assert_eq!(*seen.borrow(), (true, true, true));
    assert_eq!(
        ended["summary"]["content"], final_note,
        "internal chapter outputs are not concatenated into the final note"
    );
    assert_eq!(ended["summary"]["coverage"]["truncated"], false);
    assert!(text(&ended["summary"], "coverageText").contains("正文片段"));
    assert!(f.core.call("summaries.run.start",json!({"paperId":f.paper["id"],"attachmentKey":A,"templateId":"builtin-detailed","regenerate":true,"maxCharacters":12000,"expectedPlanFingerprint":"old-plan"})).unwrap_err().contains("处理计划已变化"));
}

#[test]
fn conversation_identity_is_retained_with_unknown_confirmation_and_never_invented_for_api() {
    let f = fixture();
    let identity = json!({"adapter":"app-server","threadId":"thread-synthetic-123","retention":"retained","cwd":"C:/synthetic/research","privateCredential":"synthetic-field-not-for-storage"});
    let mut outcome = done("清楚的中文阅读摘要。");
    outcome["conversation"] = identity.clone();
    let ended = single(&f, outcome, "agent");
    assert_eq!(
        ended["run"]["conversation"]["threadId"],
        "thread-synthetic-123"
    );
    assert!(ended["run"]["conversation"]["confirmedRetention"].is_null());
    assert_eq!(
        ended["summary"]["steps"][0]["conversation"],
        ended["run"]["conversation"]
    );
    assert!(!ended
        .to_string()
        .contains("synthetic-field-not-for-storage"));
    let mut api = done("直接 API 阅读摘要。");
    api["route"] = json!("provider");
    api["conversation"] = identity;
    let api = single(&f, api, "provider");
    assert!(api["summary"]["conversation"].is_null());
}

#[test]
fn completed_summary_import_is_atomic_idempotent_and_keeps_human_notes() {
    let f = fixture();
    let mut outcome = done("已完成的总结回答。\n\n$$\ny=x^2\n$$");
    outcome["conversation"] = json!({"adapter":"app-server","threadId":"thread-synthetic-retained","retention":"retained","confirmedRetention":"retained"});
    outcome["requestPrompt"] = json!("adapter-reported complete request prompt");
    outcome["generation"] = json!({"requested":{"model":"chosen-model"},"sent":{"model":"chosen-model"},"confirmed":{"model":null},"configurationSource":"synthetic-test"});
    let ended = single(&f, outcome, "agent");
    let run_id = ended["run"]["id"].clone();
    let notification = || {
        let activity = f.core.call("summaries.activity", json!({})).unwrap();
        activity["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == run_id)
            .unwrap()["notificationVersion"]
            .clone()
    };
    let before_open = notification();
    assert!(before_open.as_str().is_some());
    let opened = f
        .core
        .call("summaries.conversation.open", json!({"runId":run_id}))
        .unwrap();
    assert_eq!(opened["reused"], false);
    assert_eq!(
        notification(),
        before_open,
        "linking the reading session must not create a new unread result version"
    );
    let session_id = opened["sessionId"].clone();
    let saved = f
        .core
        .call("reading.get", json!({"sessionId":session_id}))
        .unwrap();
    assert_eq!(
        saved["session"]["providerThreadId"],
        "thread-synthetic-retained"
    );
    assert_eq!(saved["messages"].as_array().unwrap().len(), 2);
    assert_eq!(saved["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(saved["attempts"][0]["origin"]["newModelCalls"], 0);
    assert_eq!(
        saved["attempts"][0]["requestPrompt"],
        "adapter-reported complete request prompt"
    );
    assert!(saved["attempts"][0]["generation"]["confirmed"]["model"].is_null());
    assert!(saved["attempts"][0]["context"]["items"]
        .as_array()
        .is_some_and(|items| !items.is_empty()));
    f.core.call("reading.note.update",json!({"sessionId":session_id,"expectedRevision":saved["note"]["revision"],"humanContent":"我的人工补充保持完整。"})).unwrap();
    let again = f
        .core
        .call("summaries.conversation.open", json!({"runId":run_id}))
        .unwrap();
    assert_eq!(again["reused"], true);
    assert_eq!(again["sessionId"], session_id);
    assert_eq!(notification(), before_open);
    let saved = f
        .core
        .call("reading.get", json!({"sessionId":session_id}))
        .unwrap();
    assert_eq!(saved["messages"].as_array().unwrap().len(), 2);
    assert_eq!(saved["note"]["humanContent"], "我的人工补充保持完整。");
    assert_eq!(
        f.core
            .call("summaries.get", json!({"id":ended["summary"]["id"]}))
            .unwrap()["content"],
        ended["summary"]["content"]
    );
}

#[test]
fn recent_activity_keeps_finished_tasks_and_does_not_claim_legacy_running_is_active() {
    let f = fixture();
    let ended = single(&f, done("已完成的历史回答。"), "agent");
    let mut legacy = f.core.summary_run(text(&ended["run"], "id")).unwrap();
    legacy["id"] = json!("summary-run-legacy-synthetic");
    legacy["status"] = json!("running");
    legacy["steps"][0]["status"] = json!("running");
    legacy.as_object_mut().unwrap().remove("ownerPid");
    legacy
        .as_object_mut()
        .unwrap()
        .remove("ownerProcessStartedAt");
    legacy.as_object_mut().unwrap().remove("finishedAt");
    legacy["steps"][0]
        .as_object_mut()
        .unwrap()
        .remove("finishedAt");
    f.core.summary_run_store(&mut legacy).unwrap();
    let activity = f
        .core
        .call("summaries.activity", json!({"limit":20}))
        .unwrap();
    let rows = activity["items"].as_array().unwrap();
    assert!(rows
        .iter()
        .any(|row| row["id"] == ended["run"]["id"] && row["status"] == "done"));
    let old = rows
        .iter()
        .find(|row| row["id"] == "summary-run-legacy-synthetic")
        .unwrap();
    assert_eq!(old["storedStatus"], "running");
    assert_eq!(old["status"], "interrupted");
    assert_eq!(old["activityState"], "unknown");
    let old_version = old["notificationVersion"].clone();
    legacy["readingSessionId"] = json!("reading-legacy-linked");
    f.core.summary_run_store(&mut legacy).unwrap();
    let updated = f.core.call("summaries.activity", json!({})).unwrap();
    assert_eq!(
        updated["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == "summary-run-legacy-synthetic")
            .unwrap()["notificationVersion"],
        old_version,
        "old runs without finished timestamps use createdAt, not ordinary updatedAt"
    );
    assert_eq!(
        f.core.summary_run("summary-run-legacy-synthetic").unwrap()["status"],
        "running",
        "activity only reports evidence, it does not cancel another instance"
    );
}

#[test]
fn equation_queries_read_late_formulas_neighbours_and_requested_chapters() {
    let f = fixture();
    f.core
        .call("paper.detail", json!({"paperId":f.paper["id"]}))
        .unwrap();
    let mut blocks = vec![
        json!({"type":"text","text":"1. Introduction","text_level":2,"page_idx":0}),
        json!({"type":"text","text":"Opening text without any equation.","page_idx":0}),
    ];
    for chapter in [2, 3] {
        blocks.push(json!({"type":"text","text":format!("{chapter}. Methodology"),"text_level":2,"page_idx":chapter-1}));
        for number in if chapter == 2 { 1..=12 } else { 13..=27 } {
            blocks.push(json!({"type":"text","text":format!("DEFINITION_{number} defines the physical meaning of the variable and output."),"page_idx":chapter-1}));
            blocks.push(json!({"type":"equation","text":format!("$$y_{{{number}}}=x^2\\tag{{{number}}}$$"),"page_idx":chapter-1}));
            blocks.push(json!({"type":"text","text":format!("INTERPRETATION_{number} connects the expression to the experiment."),"page_idx":chapter-1}));
        }
    }
    fs::write(
        f.caches.join("101").join("content_list.json"),
        serde_json::to_string(&blocks).unwrap(),
    )
    .unwrap();
    fs::write(f.caches.join("101").join("full.md"), "# rewritten").unwrap();
    f.core.mineru_invalidate();
    let call = |question: &str, extra: Value| {
        let mut args = json!({"question":question,"scope":{"kind":"attachment","paperId":f.paper["id"],"attachmentKey":A},"maxCharacters":120000});
        for (key, value) in extra.as_object().unwrap() {
            args[key] = value.clone();
        }
        f.core.call("context.build", args).unwrap()
    };
    let all = call("请详细介绍每一个公式", json!({}));
    assert_eq!(all["retrieval"]["intent"], "equations");
    assert_eq!(all["sources"][0]["equationCandidates"]["detected"], 27);
    assert_eq!(all["sources"][0]["equationCandidates"]["included"], 27);
    assert!(all["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| text(item, "quote").contains("DEFINITION_27")));
    let third = call("请介绍第三章每一个公式", json!({}));
    assert_eq!(third["retrieval"]["equationScope"]["sectionPrefix"], "3");
    assert_eq!(third["sources"][0]["equationCandidates"]["detected"], 15);
    assert!(third["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["retrievalRole"] == "equation")
        .all(|item| text(item, "section").starts_with("3.")));
    let numbered = call(
        "请解释注意力计算",
        json!({"retrievalIntent":"equations","equationScope":{"sectionPrefix":"3","numbers":[17,27]}}),
    );
    assert_eq!(numbered["sources"][0]["equationCandidates"]["included"], 2);
    let constrained = call("请详细介绍每一个公式", json!({"perPaper":2}));
    assert_eq!(
        constrained["sources"][0]["equationCandidates"]["included"],
        2
    );
    assert_eq!(
        constrained["sources"][0]["equationCandidates"]["omitted"],
        25
    );
    assert!(constrained["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning["code"] == "equation-coverage-partial"));
    let missing = call("请介绍第九章每一个公式", json!({}));
    assert!(missing["items"].as_array().unwrap().is_empty());
    assert!(missing["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning["code"] == "equations-not-found"));
}

#[test]
fn malformed_nine_section_output_retries_only_integration_and_keeps_the_raw_answer() {
    let f = fixture();
    f.core
        .call("paper.detail", json!({"paperId":f.paper["id"]}))
        .unwrap();
    let started = f.core.call("summaries.run.start",json!({"paperId":f.paper["id"],"attachmentKey":A,"templateId":"builtin-detailed","regenerate":true})).unwrap();
    let failed = drive(&f.core, &started, |request| {
        if request["kind"] == "merge" {
            done("## 方法部分\n\n只写了一个部分。")
        } else {
            done("已经读完并保留的原文阶段。")
        }
    });
    assert!(failed["summary"].is_null());
    assert_eq!(failed["run"]["status"], "failed");
    let merge = failed["run"]["steps"].as_array().unwrap().last().unwrap();
    assert_eq!(merge["error"]["category"], "output-format");
    assert!(text(&merge["rejectedOutputs"][0], "text").contains("只写了一个部分"));
    let retried = f
        .core
        .call("summaries.run.retry", json!({"runId":failed["run"]["id"]}))
        .unwrap();
    assert_eq!(retried["retriedSteps"], 1);
    assert_eq!(retried["next"]["kind"], "merge");
    assert!(retried["run"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["kind"] == "stage")
        .all(|step| step["status"] == "done"));
    let note = "## 1. 论文基本信息\n\n题录。\n\n## 2. 整体概括\n\n研究。\n\n## 3. 方法部分\n\n$$\ny=x^2\n$$\n\n## 4. 数据集与实验设置\n\n当前材料未提供。\n\n## 5. 实验结果与分析\n\n结果。\n\n## 6. 论文局限性\n\n局限。\n\n## 7. 对我的启发\n\n启发。\n\n## 8. 关键术语表\n\n术语。\n\n## 9. 一句话总结\n\n价值。";
    let completed = drive(&f.core, &retried, |_| done(note));
    assert_eq!(completed["summary"]["content"], note);
    let saved = f.core.summary_run(text(&completed["run"], "id")).unwrap();
    assert_eq!(
        saved["steps"].as_array().unwrap().last().unwrap()["rejectedOutputs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn importing_steps_from_different_provider_threads_requires_history_replay() {
    let f = fixture();
    f.core
        .call("paper.detail", json!({"paperId":f.paper["id"]}))
        .unwrap();
    let template = f.core.call("summaries.templates.save",json!({"template":{"name":"我的两步阅读","mode":"staged","steps":[{"id":"first","title":"第一步","prompt":"{{title}}\n{{evidence}}"},{"id":"second","title":"第二步","prompt":"{{title}}\n{{evidence}}"}]}})).unwrap();
    let started = f.core.call("summaries.run.start",json!({"paperId":f.paper["id"],"attachmentKey":A,"templateId":template["id"],"regenerate":true})).unwrap();
    let ended = drive(&f.core, &started, |request| {
        let mut outcome = done("已完成的实际步骤。");
        outcome["conversation"] = json!({"adapter":"app-server","threadId":if request["index"]==0{"thread-first-real-id"}else{"thread-second-real-id"},"retention":"retained","confirmedRetention":"retained"});
        outcome
    });
    let opened = f
        .core
        .call(
            "summaries.conversation.open",
            json!({"runId":ended["run"]["id"]}),
        )
        .unwrap();
    assert_eq!(
        opened["session"]["providerThreadId"],
        "thread-second-real-id"
    );
    assert_eq!(
        opened["session"]["historyReplayRequired"], true,
        "a real last thread does not imply it has the earlier thread's history"
    );
    assert_eq!(
        opened["session"]["summaryImport"]["completeProviderHistory"],
        false
    );
    assert_eq!(
        opened["session"]["sources"][0]["sourceSnapshot"],
        started["next"]["context"]["sources"][0]["sourceSnapshot"]
    );
    assert!(opened["session"]["sources"][0]["sourceSnapshot"].is_object());
}

#[test]
fn an_explicit_retry_in_the_same_instance_keeps_finished_reading_steps() {
    let f = fixture();
    f.core
        .call("paper.detail", json!({"paperId":f.paper["id"]}))
        .unwrap();
    let template = f.core.call("summaries.templates.save",json!({"template":{"name":"可暂停的两步阅读","mode":"staged","steps":[{"id":"finished","title":"已完成部分","prompt":"{{title}}\n{{evidence}}"},{"id":"waiting","title":"待继续部分","prompt":"{{title}}\n{{evidence}}"}]}})).unwrap();
    let start = f.core.call("summaries.run.start",json!({"paperId":f.paper["id"],"attachmentKey":A,"templateId":template["id"],"regenerate":true})).unwrap();
    let first = f.core.call("summaries.run.record",json!({"runId":start["next"]["runId"],"stepId":start["next"]["stepId"],"outcome":done("已经保存的第一步回答。") } )).unwrap();
    assert_eq!(first["next"]["stepId"], "waiting");
    let notification = || {
        f.core.call("summaries.activity", json!({})).unwrap()["items"][0]["notificationVersion"]
            .clone()
    };
    let before_retry = notification();
    // The shell can pause after handing out the next request. Owner-process liveness
    // alone must not prohibit the same shell's explicit resume action.
    let resumed = f
        .core
        .call("summaries.run.retry", json!({"runId":first["run"]["id"]}))
        .unwrap();
    assert_eq!(resumed["next"]["stepId"], "waiting");
    assert_eq!(resumed["next"]["attempt"], 2);
    assert_ne!(
        notification(),
        before_retry,
        "a real retry attempt advances the result notification version"
    );
    assert_eq!(resumed["run"]["steps"][0]["status"], "done");
    assert_eq!(resumed["run"]["steps"][0]["text"], "已经保存的第一步回答。");
}
