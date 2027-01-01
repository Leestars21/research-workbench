use super::*;
use crate::test_support::core;
use std::{
    io::{Read, Write},
    net::TcpListener,
};

fn candidates(count: usize, abstract_text: &str) -> Vec<Value> {
    (0..count).map(|index|json!({"id":format!("candidate-{index}"),"selectionLabel":format!("A{}",index+1),
        "title":format!("Synthetic candidate {index}"),"doi":format!("10.9999/{index}"),"authors":["Synthetic Author"],
        "abstract":abstract_text,"selected":true,"noveltyVerified":true,"screeningStatus":"included",
        "screeningReason":"Current complete inventory does not match this candidate","researchFit":{"purposes":["validation"]}})).collect()
}

#[test]
fn feedback_047_known_help_identity_failure_recovers_without_loosening_missing_model_checks() {
    let (_directory, core) = core();
    let mut run = core.call("research.roles.run.start",json!({"roleId":bundled_roles()[0]["id"]})).unwrap();
    run["state"]=json!("partial"); run["next"]=json!("done");
    run["review"]=json!({"status":"failed","category":"config","message":"业务工具范围、任务身份或调用预算无效。任务尚未发送。"});
    run["items"]=json!(candidates(4,"Retained original candidate abstract."));
    run["generationRequest"]=json!({"generationPrepared":true,"preparedWorkspaceId":crate::workspace_id(&core.root),"route":{"kind":"agent","agentKind":"codex"},"origin":{"module":"research"},"businessTools":{"formatVersion":1,"workspaceId":crate::workspace_id(&core.root),"origin":{"module":"research"},"toolIds":["business.help.read"],"maxCalls":6,"allowNetwork":false}});
    let original = run.clone();
    for (key,value) in [("allowNetwork",json!(true)),("maxCalls",json!(7)),("workspaceId",json!("other-workspace"))] {
        run["generationRequest"]["businessTools"][key]=value;
        core.save_role_run(&run).unwrap();
        assert!(core.call("research.roles.run.review.retry",retry_args(&run)).unwrap_err().contains("持久化模型运行身份"));
        run=original.clone();
    }
    core.save_role_run(&run).unwrap();
    let recovered=core.call("research.roles.run.review.retry",retry_args(&run)).unwrap();
    assert_eq!(recovered["items"],original["items"]);
    assert_eq!(recovered["sources"],original["sources"]);
    assert_eq!(recovered["generationRequest"],original["generationRequest"]);
    assert_eq!(recovered["reviewHistory"][0],original["review"]);
    assert_eq!(recovered["next"],"review");
}

#[test]
fn recovered_review_report_labels_old_analysis_warning_without_removing_current_gaps() {
    let mut run = json!({"state":"partial","configSnapshot":{"name":"Synthetic role","maxReadingTasks":0},
        "review":{"status":"completed"},"items":[],"reads":[],
        "warnings":["模型候选分析未完成，已有检索与筛选结果保留","当前全文仍未取得"]});
    let original = run.clone();
    let recovered = run::report(&run);
    assert!(recovered.contains("历史候选分析记录：此前分析未完成；本次分析已返回，原失败记录保留"));
    assert!(recovered.contains("- 当前全文仍未取得"));
    assert!(!recovered.contains("- 模型候选分析未完成，已有检索与筛选结果保留"));
    assert_eq!(run, original);
    run["review"]["status"] = json!("failed");
    assert!(run::report(&run).contains("- 模型候选分析未完成，已有检索与筛选结果保留"));
}

#[test]
fn bounded_review_keeps_all_candidate_identities_and_rules_without_history_or_inventory_text() {
    let mut run = json!({"runId":"original-run","roleName":"Synthetic role","configFingerprint":"original-config",
        "configSnapshot":{"instructions":"KEEP_COMPLETE_RULE","boundaries":["KEEP_COMPLETE_BOUNDARY"]},
        "librarySnapshot":{"complete":true,"inventoryVerified":true,"libraryVersion":4319,
            "items":(0..689).map(|_|json!({"title":"NEVER_SEND_INVENTORY"})).collect::<Vec<_>>()},
        "configurationSnapshot":{"fingerprint":"original-inputs","inputFiles":[
            {"kind":"history","status":"read","label":"history","sha256":"history-hash","text":"NEVER_SEND_HISTORY".repeat(20000)},
            {"kind":"readable-index","status":"read","label":"index","sha256":"index-hash","text":"NEVER_SEND_INDEX".repeat(10000)},
            {"kind":"rules","status":"read","label":"rules","sha256":"rules-hash","text":"科研资料\n\"\\\u{0}".repeat(20000)}]}});
    let papers = candidates(15, &"摘要汉字🙂\n\"\\\u{0}".repeat(20000));
    run["items"] = json!(papers);
    let original = run.clone();
    let (prompt, coverage) = review::prompt(&run, &papers).unwrap();
    assert!(prompt.len() <= 120 * 1024);
    assert_eq!(coverage["promptBytes"], prompt.len());
    assert_eq!(coverage["agentLimitBytes"], 128 * 1024);
    assert_eq!(coverage["inventoryItemsSent"], 0);
    assert!(prompt.contains("KEEP_COMPLETE_RULE") && prompt.contains("KEEP_COMPLETE_BOUNDARY"));
    assert!(
        !prompt.contains("NEVER_SEND_INVENTORY")
            && !prompt.contains("NEVER_SEND_HISTORY")
            && !prompt.contains("NEVER_SEND_INDEX")
    );
    let packet: Value = serde_json::from_str(&prompt[prompt.find('{').unwrap()..]).unwrap();
    assert_eq!(packet["候选"].as_array().unwrap().len(), 15);
    for (index, paper) in papers.iter().enumerate() {
        assert_eq!(packet["候选"][index]["候选ID"], paper["id"]);
        assert_eq!(packet["候选"][index]["题名"], paper["title"]);
        assert_eq!(packet["候选"][index]["DOI"], paper["doi"]);
        assert_eq!(packet["候选"][index]["允许新增推荐"], true);
        assert_eq!(packet["候选"][index]["摘要覆盖"]["truncated"], true);
        assert!(text(&packet["候选"][index], "摘要").len() > 100);
    }
    assert_eq!(coverage["inputFiles"][0]["sentBytes"], 0);
    assert_eq!(coverage["inputFiles"][2]["truncated"], true);
    assert_eq!(run, original);
}

#[test]
fn ordinary_abstracts_are_complete_and_oversized_mandatory_rules_fail_before_sending() {
    let mut run = json!({"configSnapshot":{"instructions":"complete rule"},"configurationSnapshot":{"inputFiles":[]}});
    let papers = candidates(2, "Actual supplied abstract with 中文 and a quotation \".");
    let (prompt, coverage) = review::prompt(&run, &papers).unwrap();
    assert!(prompt.contains("Actual supplied abstract"));
    assert!(coverage["abstracts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["truncated"] == false));
    run["configSnapshot"]["instructions"] = json!("Complete mandatory rule".repeat(10000));
    assert!(review::prompt(&run, &papers)
        .unwrap_err()
        .contains("完整生效角色规则"));
}

#[test]
fn future_review_sends_exact_dates_and_bounded_query_outcomes_with_original_identity_instructions()
{
    let mut papers = candidates(2, "Supplied abstract");
    papers[0]["publicationDate"] = json!("2025-12-26");
    let mut sources = vec![
        json!({"source":"OpenAlex","query":"exact successful query","status":"ok","count":0,"checkedAt":"2026-12-09T05:00:00Z"}),
        json!({"source":"Crossref","query":"exact failed query","status":"failed","count":null,"error":"Network unavailable"}),
    ];
    sources.extend((0..198).map(|index| json!({"source":"OpenAlex","query":format!("{index}{}","汉字\n\"\\\u{0}".repeat(300)),"status":"ok","count":3})));
    let run = json!({"configSnapshot":{"instructions":"Complete rule"},"sources":sources,
        "configurationSnapshot":{"inputFiles":[]},"items":papers,"completedSources":200});
    let before = run.clone();
    let (prompt, coverage) = review::prompt(&run, &papers).unwrap();
    assert!(prompt.len() <= 120 * 1024);
    assert_eq!(coverage["budgetBytes"], 120 * 1024);
    assert!(prompt.contains("逐字保留候选原题名、候选ID和所给DOI"));
    let packet: Value = serde_json::from_str(&prompt[prompt.find('{').unwrap()..]).unwrap();
    assert_eq!(packet["候选"][0]["发表日期"], "2025-12-26");
    assert!(packet["候选"][1]["发表日期"].is_null());
    let log = &packet["来源查询覆盖"];
    assert_eq!(log["总记录"], 200);
    assert_eq!(log["失败记录"], 1);
    assert_eq!(log["成功零结果"], 1);
    assert!(log["省略记录"].as_u64().unwrap() > 0);
    assert!(log["记录"].to_string().len() <= 16 * 1024);
    assert_eq!(log["记录"][0]["query"], "exact successful query");
    assert_eq!(log["记录"][0]["status"], "ok");
    assert_eq!(log["记录"][0]["count"], 0);
    assert_eq!(log["记录"][1]["query"], "exact failed query");
    assert_eq!(log["记录"][1]["status"], "failed");
    assert!(log["记录"][1]["count"].is_null());
    assert_eq!(log["记录"][2]["queryTruncated"], true);
    assert_eq!(run, before);
}

fn inventory() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            let Ok(mut stream) = connection else { continue };
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let body = "[]";
            let response=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTotal-Results: 0\r\nLast-Modified-Version: 23\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
            let _ = stream.write_all(response.as_bytes());
        }
    });
    address
}

fn retry_args(run: &Value) -> Value {
    json!({"runId":run["runId"],"confirmed":true,"expectedUpdatedAt":run["updatedAt"],
        "expectedConfigFingerprint":run["configFingerprint"],"expectedConfigurationFingerprint":run["configurationSnapshot"]["fingerprint"]})
}

#[test]
fn explicit_retry_preserves_original_search_model_and_seven_output_files_across_new_snapshot_and_reopen(
) {
    let (directory, core) = core();
    core.put_setting("zoteroUrl", &json!(inventory())).unwrap();
    let mut run=core.call("research.roles.run.start",json!({"roleId":bundled_roles()[0]["id"],
        "generationRequest":{"route":{"kind":"agent","agentKind":"codex"},"model":"saved-model","reasoningEffort":"max","generationPrepared":true}})).unwrap();
    run["state"] = json!("waiting");
    run["next"] = json!("read");
    run["librarySnapshot"] =
        json!({"complete":true,"inventoryVerified":true,"libraryVersion":23,"items":[]});
    run["items"] = json!(candidates(1, "Synthetic supplied abstract"));
    run["sources"] = json!((0..22)
        .map(|index| json!({"status":"ok","query":format!("original-query-{index}")}))
        .collect::<Vec<_>>());
    run["completedSources"] = json!(22);
    core.call(
        "model.runs.begin",
        json!({"id":"legacy-original-model","workspaceId":crate::workspace_id(&core.root),
        "origin":{"module":"research"},"purpose":"Synthetic legacy model, no inference",
        "request":{"prompt":"Synthetic request","route":{"kind":"agent","agentKind":"codex"}}}),
    )
    .unwrap();
    core.call("model.runs.finish",json!({"id":"legacy-original-model","workspaceId":crate::workspace_id(&core.root),
        "expectedRevision":1,"state":"failed","inferenceStarted":false,"error":{"category":"validation","message":"original 128KB failure"}})).unwrap();
    run["review"] = json!({"status":"failed","message":"original 128KB failure","finishedAt":"original-time","activity":{"modelRunId":"legacy-original-model","events":[{"kind":"failed"}]},"generation":{"sent":{"model":"saved-model"}}});
    core.save_role_run(&run).unwrap();
    let original = core
        .call("research.roles.run.finish", json!({"runId":run["runId"]}))
        .unwrap();
    assert_eq!(original["state"], "partial");
    assert_eq!(original["outputs"].as_array().unwrap().len(), 7);
    let original_bytes = original["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|output| {
            (
                text(output, "path").to_string(),
                fs::read(text(output, "path")).unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let retry = core
        .call("research.roles.run.review.retry", retry_args(&original))
        .unwrap();
    for key in [
        "runId",
        "sources",
        "completedSources",
        "items",
        "reads",
        "configSnapshot",
        "configFingerprint",
        "configurationSnapshot",
        "generationRequest",
        "generation",
        "route",
        "outputs",
        "outputDirectory",
    ] {
        assert_eq!(
            retry[key], original[key],
            "original {key} must remain intact"
        );
    }
    assert_eq!(retry["reviewHistory"][0], original["review"]);
    assert_eq!(retry["state"], "waiting");
    assert_eq!(retry["next"], "review");
    assert_eq!(retry["analysisOnly"], true);
    assert!(core
        .call("research.roles.run.review.retry", retry_args(&original))
        .is_err());
    let prepared = core
        .call(
            "research.roles.run.review.prepare",
            json!({"runId":retry["runId"]}),
        )
        .unwrap();
    assert_eq!(prepared["candidateCount"], 1);
    let checked = core
        .call("research.roles.run.status", json!({"runId":retry["runId"]}))
        .unwrap();
    assert_eq!(checked["generationRequest"]["model"], "saved-model");
    assert!(text(&prepared, "prompt").len() <= 128 * 1024);
    core.call(
        "research.roles.run.review.finish",
        json!({"runId":retry["runId"],"status":"failed","message":"second synthetic failure"}),
    )
    .unwrap();
    let before_reads=core.call("research.roles.run.status",json!({"runId":retry["runId"]})).unwrap()["reads"].clone();
    let reading=core.call("research.roles.run.read.prepare",json!({"runId":retry["runId"]})).unwrap();
    assert_eq!(reading["status"],"no-pending-reading");
    assert_eq!(core.call("research.roles.run.status",json!({"runId":retry["runId"]})).unwrap()["reads"],before_reads);
    let finished = core
        .call("research.roles.run.finish", json!({"runId":retry["runId"]}))
        .unwrap();
    assert_ne!(finished["outputDirectory"], original["outputDirectory"]);
    assert_eq!(finished["outputHistory"][0]["outputs"], original["outputs"]);
    assert_eq!(finished["outputs"].as_array().unwrap().len(), 7);
    for (path, bytes) in original_bytes {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert_eq!(finished["completedSources"], 22);
    drop(core);
    let reopened = Core::open(directory.path()).unwrap();
    let saved = reopened
        .call("research.roles.run.status", json!({"runId":retry["runId"]}))
        .unwrap();
    assert_eq!(saved["reviewHistory"][0], original["review"]);
    assert_eq!(saved["outputHistory"], finished["outputHistory"]);
    assert!(saved["review"]["activity"].is_null());
    let retried_after_protocol_failure = reopened
        .call("research.roles.run.review.retry", retry_args(&saved))
        .unwrap();
    assert_eq!(retried_after_protocol_failure["reviewHistory"][0], original["review"]);
    assert_eq!(retried_after_protocol_failure["reviewHistory"][1], saved["review"]);
    for key in ["sources", "completedSources", "items", "generationRequest", "outputHistory", "outputs"] {
        assert_eq!(retried_after_protocol_failure[key], saved[key]);
    }
}

#[test]
fn retry_checks_every_historical_model_identity_before_recovering_a_pre_model_failure() {
    let (_directory, core) = core();
    let mut run = core.call("research.roles.run.start", json!({"roleId":bundled_roles()[0]["id"]})).unwrap();
    run["state"] = json!("partial");
    run["next"] = json!("done");
    run["review"] = json!({"status":"failed","message":"protocol failure before a new ModelRun"});
    run["reviewHistory"] = json!([{"status":"failed","activity":{"modelRunId":"historical-model"}}]);
    core.save_role_run(&run).unwrap();
    assert!(core.call("research.roles.run.review.retry", retry_args(&run)).unwrap_err().contains("持久化模型运行身份"));
    core.call("model.runs.begin", json!({"id":"historical-model","workspaceId":crate::workspace_id(&core.root),
        "origin":{"module":"research"},"purpose":"Synthetic historical model, no inference",
        "request":{"prompt":"Synthetic request","route":{"kind":"agent","agentKind":"codex"}}})).unwrap();
    assert!(core.call("research.roles.run.review.retry", retry_args(&run)).unwrap_err().contains("终态未确认"));
    core.call("model.runs.finish", json!({"id":"historical-model","workspaceId":crate::workspace_id(&core.root),
        "expectedRevision":1,"state":"failed","inferenceStarted":false,"error":{"category":"validation","message":"original failure"}})).unwrap();
    run["reviewHistory"].as_array_mut().unwrap().push(json!({"status":"failed","activity":{"modelRunId":"missing-second-model"}}));
    core.save_role_run(&run).unwrap();
    assert!(core.call("research.roles.run.review.retry", retry_args(&run)).unwrap_err().contains("持久化模型运行身份"));
    run["reviewHistory"].as_array_mut().unwrap().pop();
    for (model_id, module, object_id) in [("different-object-model", "research", "another-run"), ("different-module-model", "notes", "")] {
        core.call("model.runs.begin", json!({"id":model_id,"workspaceId":crate::workspace_id(&core.root),
            "origin":{"module":module,"objectId":if object_id.is_empty(){Value::Null}else{json!(object_id)}},
            "purpose":"Synthetic unrelated model, no inference","request":{"prompt":"Synthetic request","route":{"kind":"agent","agentKind":"codex"}}})).unwrap();
        run["reviewHistory"].as_array_mut().unwrap().push(json!({"status":"failed","activity":{"modelRunId":model_id}}));
        core.save_role_run(&run).unwrap();
        assert!(core.call("research.roles.run.review.retry", retry_args(&run)).unwrap_err().contains("持久化模型运行身份"));
        run["reviewHistory"].as_array_mut().unwrap().pop();
    }
    core.save_role_run(&run).unwrap();
    let recovered = core.call("research.roles.run.review.retry", retry_args(&run)).unwrap();
    assert_eq!(recovered["reviewHistory"][0], run["reviewHistory"][0]);
    assert_eq!(recovered["reviewHistory"][1], run["review"]);
    assert_eq!(recovered["next"], "review");
}

#[test]
fn retry_rejects_success_active_model_stale_configuration_and_missing_confirmation() {
    let (_directory, core) = core();
    let mut run = core
        .call("research.roles.run.start", json!({"roleId":bundled_roles()[0]["id"]}))
        .unwrap();
    run["state"] = json!("partial");
    run["next"] = json!("done");
    run["review"] = json!({"status":"failed","message":"original failure"});
    core.save_role_run(&run).unwrap();
    let mut missing = retry_args(&run);
    missing["confirmed"] = json!(false);
    assert!(core
        .call("research.roles.run.review.retry", missing)
        .is_err());
    assert!(core
        .call("research.roles.run.review.retry", retry_args(&run))
        .unwrap_err()
        .contains("持久化模型运行身份"));
    core.call(
        "model.runs.begin",
        json!({"id":"known-original-model","workspaceId":crate::workspace_id(&core.root),
        "origin":{"module":"research","objectId":run["runId"]},"purpose":"Synthetic model identity",
        "request":{"prompt":"Synthetic request","route":{"kind":"agent","agentKind":"codex"}}}),
    )
    .unwrap();
    core.call("model.runs.finish",json!({"id":"known-original-model","workspaceId":crate::workspace_id(&core.root),
        "expectedRevision":1,"state":"failed","inferenceStarted":false,"error":{"category":"validation","message":"failure"}})).unwrap();
    let mut stale = retry_args(&run);
    stale["expectedConfigFingerprint"] = json!("changed");
    assert!(core.call("research.roles.run.review.retry", stale).is_err());
    for state in ["running", "completed", "cancelled"] {
        run["state"] = json!(state);
        core.save_role_run(&run).unwrap();
        assert!(core
            .call("research.roles.run.review.retry", retry_args(&run))
            .is_err());
    }
    // Use a separate record because cancellation is intentionally persistent.
    let mut active = core
        .call("research.roles.run.start", json!({"roleId":bundled_roles()[0]["id"]}))
        .unwrap();
    active["state"] = json!("partial");
    active["next"] = json!("done");
    active["review"] = json!({"status":"generating"});
    core.save_role_run(&active).unwrap();
    assert!(core
        .call("research.roles.run.review.retry", retry_args(&active))
        .is_err());
    active["review"] = json!({"status":"failed"});
    active["reads"] = json!([{"status":"generating"}]);
    core.save_role_run(&active).unwrap();
    assert!(core
        .call("research.roles.run.review.retry", retry_args(&active))
        .is_err());
    let saved = core
        .call(
            "research.roles.run.status",
            json!({"runId":active["runId"]}),
        )
        .unwrap();
    assert!(!saved["reviewHistory"].is_array());

    let mut model_guard = core
        .call("research.roles.run.start", json!({"roleId":bundled_roles()[0]["id"]}))
        .unwrap();
    model_guard["state"] = json!("partial");
    model_guard["next"] = json!("done");
    model_guard["review"] = json!({"status":"failed"});
    core.save_role_run(&model_guard).unwrap();
    core.call("model.runs.begin",json!({"id":"original-model-still-active","workspaceId":crate::workspace_id(&core.root),
        "origin":{"module":"research"},"purpose":"Synthetic active legacy model guard",
        "request":{"prompt":"Synthetic request, no inference","route":{"kind":"agent","agentKind":"codex"}}})).unwrap();
    model_guard["review"]["activity"] = json!({"modelRunId":"original-model-still-active"});
    core.save_role_run(&model_guard).unwrap();
    assert!(core
        .call("research.roles.run.review.retry", retry_args(&model_guard))
        .unwrap_err()
        .contains("终态未确认"));
}
