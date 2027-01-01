use super::*;
use crate::test_support::core;

fn example() -> Value {
    let data: Value = serde_json::from_str(include_str!("synthetic_replay.json")).unwrap();
    data["fixtures"][0]["paper"].clone()
}
fn complete_run() -> Value {
    json!({"currentYear":2026,"currentDate":"2026-11-29","librarySnapshot":{"complete":true,"libraryVersion":1,"items":[]},"decisionSnapshot":{"complete":true,"items":[]},"diarySnapshot":{"available":true,"records":[]},"journalRecords":[]})
}

#[test]
fn exact_dates_use_saved_day_and_future_metadata_is_held_for_review() {
    let role = bundled_roles()[0].clone();
    let run = complete_run();
    let mut paper = example();
    paper["year"] = json!(2021);
    paper["publicationDate"] = json!("2021-01-01");
    assert_eq!(
        scoring::screen(&paper, &role, &run)["screeningStatus"],
        "excluded"
    );
    paper["year"] = json!(2026);
    paper["publicationDate"] = json!("2026-12-01");
    let future = scoring::screen(&paper, &role, &run);
    assert_eq!(future["screeningStatus"], "manual-review");
    assert!(future["relevanceScore"].as_f64().unwrap() > 7.0);
    paper["publicationDate"] = json!("2026-11-29");
    assert_eq!(
        scoring::screen(&paper, &role, &run)["screeningStatus"],
        "included"
    );
}

#[test]
fn duplicate_journal_names_do_not_select_an_arbitrary_if() {
    let mut paper = example();
    paper["venue"] = json!("Same Journal");
    let records = json!([{"id":"journal-one","name":"Same Journal","issn":"1111-1111"},{"id":"journal-two","name":"Same Journal","issn":"2222-2222"}]);
    assert!(scoring::journal_record(&paper, &records).is_none());
    paper["issn"] = json!(["2222-2222"]);
    assert_eq!(
        scoring::journal_record(&paper, &records).unwrap()["id"],
        "journal-two"
    );
    paper["journalRecordId"] = json!("journal-one");
    assert_eq!(
        scoring::journal_record(&paper, &records).unwrap()["id"],
        "journal-one"
    );
}

#[test]
fn failed_reading_attempts_consume_budget_and_report_partial() {
    let (_directory, core) = core();
    let started = core
        .call("research.roles.run.start", json!({"roleId":"research-main"}))
        .unwrap();
    let args = json!({"runId":started["runId"]});
    let mut run = started;
    run["quota"] = json!({"selected":2,"targetsMet":true,"missing":[]});
    run["sources"] = json!([{"status":"ok"}]);
    run["librarySnapshot"] = json!({"complete":true});
    run["review"] = json!({"status":"completed","text":"合成候选分析"});
    run["reads"] = json!([{"paperId":"first","status":"failed","message":"模型连接失败"},{"paperId":"second","status":"interrupted","message":"结果未确认"}]);
    run["next"] = json!("read");
    core.save_role_run(&run).unwrap();
    assert_eq!(
        core.call("research.roles.run.read.prepare", args.clone())
            .unwrap()["status"],
        "reading-budget-complete"
    );
    let finished = core.call("research.roles.run.finish", args).unwrap();
    assert_eq!(finished["state"], "partial");
    assert_eq!(finished["steps"][4]["status"], "pending");
}

#[test]
fn pure_search_user_follow_up_binds_generation_once() {
    let (_directory, core) = core();
    let started = core
        .call("research.roles.run.start", json!({"roleId":"research-main"}))
        .unwrap();
    let args = json!({"runId":started["runId"],"generationRequest":{"route":{"kind":"agent","agentKind":"claude-code","adapter":"claude-cli"},"generationPrepared":true,"model":"model-selected","reasoningEffort":"high"}});
    let bound = core
        .call("research.roles.run.bind-generation", args.clone())
        .unwrap();
    assert_eq!(bound["route"]["agentKind"], "claude-code");
    assert_eq!(bound["generationRequest"]["model"], "model-selected");
    assert_eq!(bound["configFingerprint"], started["configFingerprint"]);
    assert!(core
        .call("research.roles.run.bind-generation", args)
        .is_err());
}

#[test]
fn unknown_old_model_results_are_preserved_on_resume_without_resending() {
    let (_directory, core) = core();
    let mut started = core
        .call("research.roles.run.start", json!({"roleId":"research-main"}))
        .unwrap();
    let args = json!({"runId":started["runId"]});
    started["ownerPid"] = json!(u32::MAX);
    started["state"] = json!("waiting");
    started["review"] =
        json!({"status":"generating","conversation":{"threadId":"synthetic-unconfirmed-thread"}});
    started["reads"] = json!([{"paperId":"old","status":"generating","text":"合成的部分内容"}]);
    core.save_role_run(&started).unwrap();
    let resumed = core.call("research.roles.run.resume", args).unwrap();
    assert_eq!(resumed["review"]["status"], "interrupted");
    assert_eq!(
        resumed["review"]["conversation"]["threadId"],
        "synthetic-unconfirmed-thread"
    );
    assert_eq!(resumed["reads"][0]["status"], "interrupted");
    assert_eq!(resumed["reads"][0]["text"], "合成的部分内容");
    assert_eq!(resumed["next"], "read");
}

#[test]
fn partial_pdf_pages_are_not_called_complete_even_when_indexed_text_fits() {
    let (directory, core) = core();
    let pdf = directory.path().join("synthetic-partial.pdf");
    fs::write(
        &pdf,
        b"%PDF-1.4\n% synthetic page-coverage test identity only\n",
    )
    .unwrap();
    let loaded = core.call("reader.load", json!({"path":pdf})).unwrap();
    let source = loaded["paperId"].clone();
    core.call("fulltext.index.pages",json!({"paperId":source,"attachmentKey":"local","sha256":loaded["sha256"],"pageCount":4,"pages":[{"page":1,"text":"Only the first synthetic page is available. The equation $y=f(x)$ defines the observation model."}]})).unwrap();
    let mut run = core
        .call("research.roles.run.start", json!({"roleId":"research-main"}))
        .unwrap();
    let mut candidate = example();
    candidate["selected"] = json!(true);
    candidate["noveltyVerified"] = json!(true);
    run["items"] = json!([candidate]);
    run["next"] = json!("read");
    run["quota"] = json!({"selected":1,"targetsMet":true,"missing":[]});
    run["sources"] = json!([{"status":"ok"}]);
    run["librarySnapshot"] = json!({"complete":true,"inventoryVerified":true,"libraryVersion":1});
    run["review"] = json!({"status":"generating"});
    core.save_role_run(&run).unwrap();
    let title = text(&run["items"][0], "title");
    let review=format!("# 调研报告\n隔离合成报告\n# 候选文献清单\n{title}\n# 汇报推荐\n{title}\n# 主讲框架\n{title}：核对实际全文与验证边界。");
    core.call(
        "research.roles.run.review.finish",
        json!({"runId":run["runId"],"status":"completed","text":review}),
    )
    .unwrap();
    core.call("research.roles.run.link",json!({"runId":run["runId"],"paperId":"core","sourcePaperId":source,"attachmentKey":"local","identityConfirmed":true})).unwrap();
    let prepared = core
        .call(
            "research.roles.run.read.prepare",
            json!({"runId":run["runId"],"paperId":"core"}),
        )
        .unwrap();
    assert_eq!(prepared["record"]["truncated"], true);
    assert_eq!(prepared["record"]["pageCoverage"]["indexedPages"], 1);
    assert_eq!(prepared["record"]["pageCoverage"]["pageCount"], 4);
    assert!(prepared["prompt"]
        .as_str()
        .unwrap()
        .contains("只覆盖1／4页"));
    core.call("research.roles.run.read.finish",json!({"runId":run["runId"],"paperId":"core","status":"completed","text":"仅解释收到的第一页。"})).unwrap();
    assert_eq!(
        core.call("research.roles.run.finish", json!({"runId":run["runId"]}))
            .unwrap()["state"],
        "partial"
    );
}

fn synthetic_pdf(core: &Core, directory: &Path, name: &str, pages: Value) -> Value {
    let path = directory.join(name);
    fs::write(
        &path,
        format!("%PDF-1.4\n% synthetic role fixture {name}\n"),
    )
    .unwrap();
    let loaded = core.call("reader.load", json!({"path":path})).unwrap();
    core.call(
        "fulltext.index.pages",
        json!({
            "paperId":loaded["paperId"],"attachmentKey":"local","sha256":loaded["sha256"],
            "pageCount":pages.as_array().unwrap().len(),"pages":pages
        }),
    )
    .unwrap();
    loaded
}

fn linked_reading_run(core: &Core, source: &Value) -> Value {
    let (zotero, _) = super::tests::empty_live_zotero();
    core.put_setting("zoteroUrl", &json!(zotero)).unwrap();
    let mut run = core
        .call("research.roles.run.start", json!({"roleId":"research-main"}))
        .unwrap();
    let mut candidate = example();
    candidate["selected"] = json!(true);
    candidate["noveltyVerified"] = json!(true);
    let title = text(&candidate, "title").to_string();
    run["items"] = json!([candidate]);
    run["next"] = json!("read");
    run["quota"] = json!({"selected":1,"targetsMet":true,"missing":[]});
    run["sources"] = json!([{"status":"ok"}]);
    run["librarySnapshot"] = json!({"complete":true,"inventoryVerified":true,"libraryVersion":17});
    run["review"] = json!({"status":"generating"});
    core.save_role_run(&run).unwrap();
    let review=format!("# 调研报告\n隔离合成报告\n# 候选文献清单\n{title}\n# 汇报推荐\n{title}\n# 主讲框架\n{title}：核对实际全文及验证边界。");
    core.call(
        "research.roles.run.review.finish",
        json!({"runId":run["runId"],"status":"completed","text":review}),
    )
    .unwrap();
    core.call("research.roles.run.link",json!({"runId":run["runId"],"paperId":"core","sourcePaperId":source["paperId"],"attachmentKey":"local","identityConfirmed":true})).unwrap()["run"].clone()
}

#[test]
fn independent_note_write_failure_keeps_the_reply_and_marks_the_task_partial() {
    let (directory, core) = core();
    let source = synthetic_pdf(
        &core,
        directory.path(),
        "write-fault.pdf",
        json!([
            {"page":1,"text":"Synthetic complete observation model. The equation $y=f(x)$ is explained here."}
        ]),
    );
    let run = linked_reading_run(&core, &source);
    let args = json!({"runId":run["runId"],"paperId":"core"});
    core.call("research.roles.run.read.prepare", args.clone())
        .unwrap();
    core.db.lock().unwrap().execute_batch(
        "CREATE TRIGGER reject_role_note BEFORE INSERT ON notes BEGIN SELECT RAISE(FAIL, 'synthetic note write failure'); END;"
    ).unwrap();
    let reply = core.call("research.roles.run.read.finish", json!({
        "runId":run["runId"],"paperId":"core","status":"completed","text":"# 合成完整阅读笔记\n\n实际返回正文保留。"
    })).unwrap();
    assert_eq!(reply["reads"][0]["status"], "completed");
    assert!(reply["reads"][0]["noteSaveError"].is_string());
    assert!(reply["reads"][0]["noteId"].is_null());
    let finished = core.call("research.roles.run.finish", args).unwrap();
    assert_eq!(finished["state"], "partial");
    assert_eq!(finished["steps"][4]["status"], "pending");
    assert!(finished["report"]
        .as_str()
        .unwrap()
        .contains("实际返回正文保留"));
    assert_eq!(
        core.call("notes.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn a_truncated_output_cannot_create_a_full_reading_note_even_if_the_caller_says_completed() {
    let (directory, core) = core();
    let source = synthetic_pdf(
        &core,
        directory.path(),
        "output-partial.pdf",
        json!([
            {"page":1,"text":"Synthetic full text input with a complete equation and definition."}
        ]),
    );
    let run = linked_reading_run(&core, &source);
    let args = json!({"runId":run["runId"],"paperId":"core"});
    core.call("research.roles.run.read.prepare", args.clone())
        .unwrap();
    let reply = core.call("research.roles.run.read.finish", json!({
        "runId":run["runId"],"paperId":"core","status":"completed","outputTruncated":true,"text":"这是返回了一半的解释。"
    })).unwrap();
    assert_eq!(reply["reads"][0]["status"], "failed");
    assert!(reply["reads"][0]["noteId"].is_null());
    let finished = core.call("research.roles.run.finish", args).unwrap();
    assert_eq!(finished["state"], "partial");
    assert!(finished["report"]
        .as_str()
        .unwrap()
        .contains("这是返回了一半的解释"));
    assert_eq!(
        core.call("notes.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn all_indexed_pages_with_a_textless_page_still_keep_unconfirmed_content_coverage() {
    let (directory, core) = core();
    let source = synthetic_pdf(
        &core,
        directory.path(),
        "textless-page.pdf",
        json!([
            {"page":1,"text":"Synthetic readable first page with the method explanation."},
            {"page":2,"text":""}
        ]),
    );
    let run = linked_reading_run(&core, &source);
    let args = json!({"runId":run["runId"],"paperId":"core"});
    let prepared = core
        .call("research.roles.run.read.prepare", args.clone())
        .unwrap();
    assert_eq!(prepared["record"]["pageCoverage"]["indexedPages"], 2);
    assert_eq!(prepared["record"]["pageCoverage"]["textlessPages"], 1);
    assert_eq!(prepared["record"]["truncated"], true);
    assert!(prepared["prompt"]
        .as_str()
        .unwrap()
        .contains("有1页未提取到文字"));
    let reply = core.call("research.roles.run.read.finish", json!({
        "runId":run["runId"],"paperId":"core","status":"completed","text":"仅解释实际可提取的第一页文字。"
    })).unwrap();
    assert!(reply["reads"][0]["noteId"].is_null());
    assert_eq!(
        core.call("research.roles.run.finish", args).unwrap()["state"],
        "partial"
    );
}

#[test]
fn relinking_a_different_full_text_preserves_the_old_note_and_requires_new_reading() {
    let (directory, core) = core();
    let first = synthetic_pdf(
        &core,
        directory.path(),
        "first-version.pdf",
        json!([
            {"page":1,"text":"The first synthetic source contains FIRST_SOURCE_ONLY and an observation model."}
        ]),
    );
    let run = linked_reading_run(&core, &first);
    let args = json!({"runId":run["runId"],"paperId":"core"});
    core.call("research.roles.run.read.prepare", args.clone())
        .unwrap();
    let initial = core.call("research.roles.run.read.finish", json!({
        "runId":run["runId"],"paperId":"core","status":"completed","text":"第一份全文的实际阅读笔记。"
    })).unwrap();
    let old_note = initial["reads"][0]["noteId"].as_str().unwrap().to_string();
    assert_eq!(
        core.call("research.roles.run.finish", args.clone())
            .unwrap()["state"],
        "completed"
    );
    let same = core.call("research.roles.run.link", json!({
        "runId":run["runId"],"paperId":"core","sourcePaperId":first["paperId"],"attachmentKey":"local","identityConfirmed":true
    })).unwrap();
    assert_eq!(same["run"]["reads"].as_array().unwrap().len(), 1);
    let second = synthetic_pdf(
        &core,
        directory.path(),
        "second-version.pdf",
        json!([
            {"page":1,"text":"The new synthetic source contains SECOND_SOURCE_ONLY and revised symbol definitions."}
        ]),
    );
    let linked = core.call("research.roles.run.link", json!({
        "runId":run["runId"],"paperId":"core","sourcePaperId":second["paperId"],"attachmentKey":"local","identityConfirmed":true
    })).unwrap()["run"].clone();
    assert_eq!(linked["state"], "partial");
    assert_eq!(linked["reads"][0]["noteId"], old_note);
    assert_eq!(linked["reads"][1]["status"], "awaiting-full-text");
    assert!(linked["report"]
        .as_str()
        .unwrap()
        .contains("此版本尚未阅读"));
    let prepared = core
        .call("research.roles.run.read.prepare", args.clone())
        .unwrap();
    assert_eq!(prepared["status"], "generating");
    assert!(prepared["context"]["items"]
        .to_string()
        .contains("SECOND_SOURCE_ONLY"));
    assert!(!prepared["context"]["items"]
        .to_string()
        .contains("FIRST_SOURCE_ONLY"));
    let reply = core.call("research.roles.run.read.finish", json!({
        "runId":run["runId"],"paperId":"core","status":"completed","text":"第二份全文的实际阅读笔记。"
    })).unwrap();
    assert_eq!(reply["reads"][2]["sourcePaperId"], second["paperId"]);
    assert!(reply["reads"][2]["noteId"].is_string());
    assert_eq!(
        core.call("notes.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        core.call("research.roles.run.finish", args).unwrap()["state"],
        "completed"
    );
}

#[test]
fn follow_up_binding_clears_other_backend_generation_defaults() {
    let (_directory, core) = core();
    let start = || {
        core.call("research.roles.run.start", json!({
        "roleId":"research-main","overrides":{"generation":{"model":"legacy-codex-only","reasoningEffort":"max"}},
        "generation":{"model":"old-choice","reasoningEffort":"max"}
    })).unwrap()
    };
    let api_run = start();
    let api = core.call("research.roles.run.bind-generation", json!({
        "runId":api_run["runId"],"generationRequest":{"route":{"kind":"provider","providerId":"synthetic-api","model":"api-model"},"model":"api-model","generationPrepared":true}
    })).unwrap();
    assert!(api["roleGeneration"].is_null());
    assert_eq!(api["generation"]["model"], "api-model");
    assert!(api["generation"]["reasoningEffort"].is_null());
    let claude_run = start();
    let claude = core.call("research.roles.run.bind-generation", json!({
        "runId":claude_run["runId"],"generationRequest":{"route":{"kind":"agent","agentKind":"claude-code","adapter":"claude-cli"},"generationPrepared":true}
    })).unwrap();
    assert!(claude["roleGeneration"].is_null());
    assert!(claude["generation"]["model"].is_null());
}
