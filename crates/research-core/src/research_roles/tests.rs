use super::*;
use crate::test_support::{core, serve};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
};

fn synthetic_configured_roles() -> Vec<Value> {
    let profile = serde_json::from_str(include_str!(
        "synthetic-profile.json"
    ))
    .unwrap();
    let groups = serde_json::from_str(include_str!(
        "synthetic-query-groups.json"
    ))
    .unwrap();
    let journals = serde_json::from_str(include_str!(
        "synthetic-journal-rules.json"
    ))
    .unwrap();
    let extension = serde_json::from_str(include_str!(
        "synthetic-extension.json"
    ))
    .unwrap();
    roles_from_source(
        &profile,
        &groups,
        &journals,
        &extension,
        &json!({"kind":"bundled-policy","updatedOn":profile["updated_on"],"liveLibrary":false}),
    )
}

fn synthetic() -> Value {
    serde_json::from_str(include_str!("synthetic_replay.json")).unwrap()
}
fn complete_run() -> Value {
    json!({"currentYear":2026,"librarySnapshot":{"complete":true,"libraryVersion":1,"items":[]},"decisionSnapshot":{"complete":true,"items":[]},"diarySnapshot":{"available":true,"records":[]},"journalRecords":[]})
}
fn example(name: &str) -> Value {
    synthetic()["fixtures"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == name)
        .unwrap()["paper"]
        .clone()
}

#[test]
fn synthetic_roles_keep_independent_quota_weights_and_advisory_if_defaults() {
    let roles = synthetic_configured_roles();
    assert_eq!(roles.len(), 2);
    for role in &roles {
        validate_role(role).unwrap();
        assert_eq!(role["impactFactorPolicy"]["mode"], "advisory");
        assert!(role["impactFactorPolicy"]["minimum"].is_null());
        assert_eq!(role["sourceSchedule"]["status"], "PAUSED");
    }
    assert_eq!(
        roles[0]["weights"],
        json!({"keyword":0.2,"reading_value":0.2,"research_fit":0.6})
    );
    assert_eq!(roles[0]["minimumTargets"]["A"], 2);
    assert_eq!(roles[0]["maximumTotalDisplay"], 6);
    assert_eq!(roles[0]["maxReadingTasks"], 2);
    assert_eq!(roles[1]["minimumTargets"], json!({"XA":1,"XB":1,"XC":0}));
    assert_eq!(roles[1]["maximumDisplay"], json!({"XA":2,"XB":1,"XC":1}));
    assert_eq!(roles[1]["maximumTotalDisplay"], 3);
}

#[test]
fn new_bundled_roles_have_no_developer_directory_defaults() {
    for role in bundled_roles() {
        assert_eq!(role["sourceWorkspace"], "");
        assert_eq!(role["diaryPath"], "");
        assert_eq!(role["localResources"], json!([]));
        assert!(!role.to_string().contains("D:/"));
    }
}

#[test]
fn bundled_profile_excludes_machine_paths_and_unused_personal_metadata() {
    let profile: Value = crate::release_defaults::bundled().unwrap().profile;
    for key in ["source", "progress_from_user", "failure_criteria", "uncertainty_focus"] {
        assert!(profile.get(key).is_none(), "unused profile field {key}");
    }
    assert_eq!(profile["reading"]["diary_path"], "");
    assert!(profile["reading"].get("method_card_template").is_none());

    fn check_paths(value: &Value) {
        match value {
            Value::String(text) => {
                let bytes = text.as_bytes();
                let drive_path = bytes.len() >= 3
                    && bytes[0].is_ascii_alphabetic()
                    && bytes[1] == b':'
                    && matches!(bytes[2], b'/' | b'\\');
                assert!(!drive_path, "bundled profile contains a Windows drive path");
                assert!(!text.starts_with('/'), "bundled profile contains an absolute Unix path");
                assert!(!text.starts_with("\\\\"), "bundled profile contains a UNC path");
            }
            Value::Array(values) => values.iter().for_each(check_paths),
            Value::Object(values) => values.values().for_each(check_paths),
            _ => {}
        }
    }
    check_paths(&profile);
}

#[test]
fn synthetic_import_profile_preserves_effective_roles_without_personal_paths() {
    let profile: Value = serde_json::from_str(include_str!(
        "synthetic-import-profile.json"
    ))
    .unwrap();
    let groups = serde_json::from_str(include_str!(
        "synthetic-query-groups.json"
    ))
    .unwrap();
    let journals = serde_json::from_str(include_str!(
        "synthetic-journal-rules.json"
    ))
    .unwrap();
    let extension = serde_json::from_str(include_str!(
        "synthetic-extension.json"
    ))
    .unwrap();
    let previous = roles_from_source(
        &profile,
        &groups,
        &journals,
        &extension,
        &json!({"kind":"bundled-policy","updatedOn":profile["updated_on"],"liveLibrary":false}),
    );
    assert_eq!(synthetic_configured_roles(), previous);
}

#[test]
fn explicit_source_import_uses_that_sources_resources_and_preserves_source_files() {
    let (directory, core) = core();
    let source = directory.path().join("source-policy");
    std::fs::create_dir_all(source.join("data/config")).unwrap();
    let resources = source.join("data/runtime/exports/AI可读文献库");
    std::fs::create_dir_all(&resources).unwrap();
    let files = [
        (SOURCE_FILES[0], include_str!("synthetic-import-profile.json")),
        (SOURCE_FILES[1], include_str!("synthetic-query-groups.json")),
        (SOURCE_FILES[2], include_str!("synthetic-journal-rules.json")),
        (SOURCE_FILES[3], include_str!("synthetic-extension.json")),
    ];
    for (name, contents) in files { std::fs::write(source.join("data/config").join(name), contents).unwrap(); }
    let imported = core.call("research.roles.import", json!({"path":source})).unwrap();
    let imported_root = std::path::PathBuf::from(imported["origin"]["path"].as_str().unwrap());
    for role in imported["items"].as_array().unwrap() {
        assert_eq!(role["sourceWorkspace"], imported["origin"]["path"]);
        assert_eq!(role["localResources"], json!([imported_root.join("data/runtime/exports/AI可读文献库")]));
        assert_eq!(role["diaryPath"], "fixture-relative-diary.md");
    }
    assert!(core.call("directories.execution.check", json!({"path":source})).is_err());
    for (name, contents) in files { assert_eq!(std::fs::read_to_string(source.join("data/config").join(name)).unwrap(), contents); }
}

#[test]
fn opening_saved_roles_keeps_user_paths_and_unknown_legacy_fields() {
    let (directory, core) = core();
    let mut role = bundled_roles()[0].clone();
    role["sourceWorkspace"] = json!("D:/legacy/source");
    role["diaryPath"] = json!("D:/legacy/diary.md");
    role["localResources"] = json!(["D:/legacy/resources"]);
    role["legacyField"] = json!({"original":"preserved"});
    core.put_setting(ROLE_SETTING, &json!({"items":[role]})).unwrap();
    drop(core);
    let reopened = Core::open(directory.path()).unwrap();
    let mut public = reopened.call("research.roles.list", json!({})).unwrap()["items"][0].clone();
    assert_eq!(public["configFingerprint"], crate::config_targets::config_fingerprint(&role));
    public.as_object_mut().unwrap().remove("configFingerprint");
    assert_eq!(public, role);
    assert_eq!(reopened.get_setting(ROLE_SETTING).unwrap().unwrap()["items"][0], role);
}

#[test]
fn configured_scores_match_fifteen_independent_synthetic_expectations() {
    let roles = synthetic_configured_roles();
    let run = complete_run();
    assert_eq!(synthetic()["fixtures"].as_array().unwrap().len(), 15);
    for fixture in synthetic()["fixtures"].as_array().unwrap() {
        let paper = &fixture["paper"];
        let expected = &fixture["expected"];
        let main = scoring::screen(paper, &roles[0], &run);
        for (actual, key) in [
            (&main["keywordScore"], "keywordScore"),
            (&main["readingValueScore"], "readingValueScore"),
            (&main["researchFit"]["score"], "researchFitScore"),
            (&main["relevanceScore"], "score"),
        ] {
            assert_eq!(
                actual.as_f64(),
                expected[key].as_f64(),
                "{} field {key}",
                fixture["name"]
            );
        }
        assert_eq!(
            main["researchFit"]["scope"], expected["researchFitScope"],
            "{} scope",
            fixture["name"]
        );
        assert_eq!(
            main["roleGrade"], expected["class"],
            "{} grade",
            fixture["name"]
        );
        assert_eq!(
            main["researchFit"]["primaryStageFit"],
            expected["primaryStageFit"]
        );
        let extension = scoring::screen(paper, &roles[1], &run);
        assert_eq!(
            extension["relevanceScore"].as_f64().expect("numeric extension score"),
            expected["extensionScore"].as_f64().expect("numeric expected extension score"),
            "{} extension score",
            fixture["name"]
        );
        assert_eq!(
            extension["roleGrade"], expected["extensionGrade"],
            "{} extension grade",
            fixture["name"]
        );
    }
}

#[test]
fn explicit_save_versions_does_not_rewrite_a_running_snapshot() {
    let (_directory, core) = core();
    let role = bundled_roles()[0].clone();
    let run=core.call("research.roles.run.start",json!({"roleId":role["id"],"route":{"kind":"agent","agentKind":"codex"},"generation":{"model":null,"reasoningEffort":null}})).unwrap();
    let mut changed = role.clone();
    changed["question"] = json!("An edited research question");
    changed["maximumTotalDisplay"] = json!(4);
    let saved = core
        .call(
            "research.roles.save",
            json!({"role":changed,"expectedVersion":1}),
        )
        .unwrap();
    assert_eq!(saved["role"]["configVersion"], 2);
    assert!(core
        .call(
            "research.roles.save",
            json!({"role":role,"expectedVersion":1})
        )
        .is_err());
    let old = core
        .call("research.roles.run.status", json!({"runId":run["runId"]}))
        .unwrap();
    assert_eq!(old["configSnapshot"]["maximumTotalDisplay"], 6);
    assert_eq!(old["configVersion"], 1);
    assert!(old["generation"]["model"].is_null());
}

#[test]
fn temporary_override_does_not_change_role_and_agent_defaults_are_separate() {
    let (_dir, core) = core();
    let mut role = bundled_roles()[0].clone();
    role["generationByAgent"] = json!({"codex":{"model":"codex-test","reasoningEffort":"high"},"claude-code":{"model":null,"reasoningEffort":null}});
    core.call(
        "research.roles.save",
        json!({"role":role,"expectedVersion":1}),
    )
    .unwrap();
    let run=core.call("research.roles.run.start",json!({"roleId":"research-main","route":{"kind":"agent","agentKind":"claude-code","adapter":"claude-cli"},"overrides":{"maximumTotalDisplay":3}})).unwrap();
    assert_eq!(run["configSnapshot"]["maximumTotalDisplay"], 3);
    assert!(run["roleGeneration"]["model"].is_null());
    assert_eq!(
        core.call("research.roles.list", json!({})).unwrap()["items"][0]["maximumTotalDisplay"],
        6
    );
}

#[test]
fn jif_threshold_uses_real_numeric_record_with_year_and_source_and_never_unknown_zero() {
    let mut role = bundled_roles()[0].clone();
    let paper = example("core");
    let mut run = complete_run();
    role["impactFactorPolicy"] = json!({"mode":"strict","minimum":4.2,"unknownAction":"exclude"});
    let missing = scoring::screen(&paper, &role, &run);
    assert!(missing["ifDecision"]["value"].is_null());
    assert_eq!(missing["screeningStatus"], "excluded");
    run["journalRecords"] = json!([{"name":"Synthetic Evidence Journal","impactFactor":{"value":4.3,"year":2025,"sourceUrl":"https://example.test/jif","userEntered":true}}]);
    assert_eq!(
        scoring::screen(&paper, &role, &run)["ifDecision"]["eligible"],
        true
    );
    run["journalRecords"][0]["impactFactor"]["value"] = json!(4.1);
    assert_eq!(
        scoring::screen(&paper, &role, &run)["ifDecision"]["eligible"],
        false
    );
    role["impactFactorPolicy"]["unknownAction"] = json!("keep");
    run["journalRecords"] = json!([]);
    assert_eq!(
        scoring::screen(&paper, &role, &run)["ifDecision"]["eligible"],
        true
    );
    let mut preprint = paper;
    preprint["documentType"] = json!("preprint");
    let not_applicable = scoring::screen(&preprint, &role, &run);
    assert_eq!(
        not_applicable["ifDecision"]["verificationStatus"],
        "not-applicable"
    );
    assert!(not_applicable["ifDecision"]["value"].is_null());
}

#[test]
fn current_inventory_diary_and_explicit_skip_are_checked_without_becoming_full_read_proof() {
    let role = bundled_roles()[0].clone();
    let paper = example("core");
    let mut run = complete_run();
    run["librarySnapshot"]["items"] = json!([paper]);
    let screened = scoring::screen(&paper, &role, &run);
    assert_eq!(screened["inLibrary"], true);
    assert_eq!(screened["screeningStatus"], "excluded");
    run["librarySnapshot"]["items"] = json!([]);
    run["decisionSnapshot"]["items"] = json!([{"doi":paper["doi"],"label":"skip"}]);
    assert_eq!(
        scoring::screen(&paper, &role, &run)["userSkipMatched"],
        true
    );
    run["decisionSnapshot"]["items"] = json!([]);
    run["diarySnapshot"]["records"] = json!([{"title":paper["title"],"entry":"paper7"}]);
    let recorded = scoring::screen(&paper, &role, &run);
    assert_eq!(recorded["screeningStatus"], "excluded");
    assert_eq!(recorded["fullTextRead"], false);
    run["diarySnapshot"]["records"] = json!([]);
    run["librarySnapshot"]["complete"] = json!(false);
    assert_eq!(
        scoring::screen(&paper, &role, &run)["screeningStatus"],
        "identity-pending"
    );
}

#[test]
fn weak_and_future_candidates_cannot_fill_new_core_a_and_tracks_do_not_pad_each_other() {
    let roles = synthetic_configured_roles();
    let run = complete_run();
    let mut papers = vec![
        scoring::screen(&example("core"), &roles[0], &run),
        scoring::screen(&example("future"), &roles[0], &run),
        scoring::screen(&example("statistics"), &roles[0], &run),
    ];
    let quota = scoring::select(&mut papers, &roles[0]);
    assert_eq!(quota["counts"]["A"], 1);
    assert_eq!(quota["targetsMet"], false);
    assert_eq!(quota["missing"][0]["missing"], 1);
    let mut ext = vec![scoring::screen(&example("extension-core"), &roles[1], &run)];
    let quota = scoring::select(&mut ext, &roles[1]);
    assert_eq!(quota["counts"]["XA"], 1);
    assert_eq!(quota["targetsMet"], false);
    assert_eq!(quota["missing"][0]["grade"], "XB");
}

#[test]
fn diary_parser_keeps_original_title_rules_and_source_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("paper.md");
    let bytes=b"# paper7\n\n## Bayesian calibration of composite strength parameters\nDOI: 10.9999/Synthetic-Core.\n\n# paper8\n\n---\n\nA sentence that ends with a period.\n";
    fs::write(&path, bytes).unwrap();
    let diary = run::diary_snapshot(path.to_str().unwrap());
    assert_eq!(diary["available"], true);
    assert_eq!(diary["records"].as_array().unwrap().len(), 1);
    assert_eq!(diary["records"][0]["doi"], "10.9999/synthetic-core");
    assert_eq!(diary["unresolvedEntries"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn dual_configuration_import_reads_four_files_and_preserves_original_data() {
    let (_workspace, core) = core();
    let source = tempfile::tempdir().unwrap();
    fs::create_dir_all(source.path().join("data/config")).unwrap();
    let raw = [
        include_str!("synthetic-import-profile.json"),
        include_str!("synthetic-query-groups.json"),
        include_str!("synthetic-journal-rules.json"),
        include_str!("synthetic-extension.json"),
    ];
    for (name, contents) in SOURCE_FILES.iter().zip(raw.iter()) {
        fs::write(source.path().join("data/config").join(name), contents).unwrap();
    }
    let imported = core
        .call("research.roles.import", json!({"path":source.path()}))
        .unwrap();
    assert_eq!(imported["items"].as_array().unwrap().len(), 2);
    assert_eq!(imported["sourceWorkspaceModified"], false);
    assert_eq!(imported["schedulesChanged"], false);
    for (name, contents) in SOURCE_FILES.iter().zip(raw.iter()) {
        assert_eq!(
            fs::read_to_string(source.path().join("data/config").join(name)).unwrap(),
            *contents
        );
    }
    assert!(
        core.call("research.roles.import", json!({"path":source.path()}))
            .is_err(),
        "must not silently replace saved custom defaults"
    );
}

#[test]
fn cancelling_a_role_run_prevents_more_queries_and_id_reuse() {
    let (_directory, core) = core();
    let started = core
        .call(
            "research.roles.run.start",
            json!({"roleId":"research-main","runId":"role-cancel-fixture"}),
        )
        .unwrap();
    core.call(
        "research.roles.run.cancel",
        json!({"runId":started["runId"]}),
    )
    .unwrap();
    assert!(core
        .call("research.roles.run.step", json!({"runId":started["runId"]}))
        .is_err());
    assert!(core
        .call(
            "research.roles.run.start",
            json!({"roleId":"research-main","runId":"role-cancel-fixture"})
        )
        .is_err());
    assert_eq!(
        core.call(
            "research.roles.run.status",
            json!({"runId":started["runId"]})
        )
        .unwrap()["state"],
        "cancelled"
    );
}

pub(super) fn empty_live_zotero() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let mut buffer = [0u8; 4096];
            let n = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..n]).to_string();
            log.lock().unwrap().push(request);
            let body = "[]";
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nTotal-Results: 0\r\nLast-Modified-Version: 17\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).unwrap();
        }
    });
    (url, seen)
}

#[test]
fn manual_role_search_fixes_parameters_and_executes_real_steps_against_simulated_sources() {
    let (_directory, core) = core();
    let (zotero, seen) = empty_live_zotero();
    core.put_setting("zoteroUrl", &json!(zotero)).unwrap();
    let oa = serve(|_| {
        (200,json!({"results":[{"id":"https://openalex.org/W_SYNTHETIC","doi":"https://doi.org/10.9999/role","display_name":"Bayesian calibration of composite strength parameters","publication_year":2026,"publication_date":"2026-04-10","authorships":[{"author":{"display_name":"Synthetic Author"}}],"primary_location":{"source":{"display_name":"Synthetic Evidence Journal","issn":["1234-5678"]}},"abstract_inverted_index":{"Bayesian":[0],"calibration":[1],"composite":[2],"strength":[3],"identifiability":[4],"WWFE":[5],"biaxial":[6],"experimental":[7],"validation":[8],"Tsai-Hill":[9],"posterior":[10]}}]}).to_string())
    });
    let cr = serve(|_| (200, json!({"message":{"items":[]}}).to_string()));
    core.put_setting("discoveryOpenAlexUrl", &json!(oa.url))
        .unwrap();
    core.put_setting("discoveryCrossrefUrl", &json!(cr.url))
        .unwrap();
    let started=core.call("research.roles.run.start",json!({"roleId":"research-main","overrides":{"sourceWorkspace":"","diaryPath":"","lookbackDays":[365],"minimumTargets":{"A":1},"queryGroups":[{"id":"fit","label":"Synthetic fit","terms":["composite strength calibration"],"enabled":true,"weight":1.5,"minimumQueries":{"OpenAlex":1,"Crossref":1}}]},"route":{"kind":"agent","agentKind":"codex","backendInstance":"fixture"},"generation":{"model":null,"reasoningEffort":null}})).unwrap();
    let args = json!({"runId":started["runId"]});
    let prepared = core
        .call("research.roles.run.prepare", args.clone())
        .unwrap();
    assert_eq!(prepared["librarySnapshot"]["complete"], true);
    assert_eq!(prepared["librarySnapshot"]["libraryVersion"], 17);
    let mut current = prepared;
    for _ in 0..5 {
        if current["next"] == "review" {
            break;
        }
        current = core.call("research.roles.run.step", args.clone()).unwrap();
    }
    assert_eq!(current["completedSources"], 2);
    assert_eq!(current["quota"]["counts"]["A"], 1);
    assert_eq!(current["quota"]["targetsMet"], true);
    assert_eq!(oa.seen.lock().unwrap().len(), 1);
    assert_eq!(cr.seen.lock().unwrap().len(), 1);
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .all(|request| request.starts_with("GET ")));
    let prompt = core
        .call("research.roles.run.review.prepare", args.clone())
        .unwrap();
    assert_eq!(prompt["candidateCount"], 1);
    assert!(prompt["generation"]["model"].is_null());
    core.call("research.roles.run.review.finish",json!({"runId":started["runId"],"status":"completed","text":"## A1 方法分析\n\n这篇合成候选研究强度参数标定。","generation":{"sent":{"model":"fixture"},"confirmed":{"model":null}}})).unwrap();
    let full = core
        .call("research.roles.run.read.prepare", args.clone())
        .unwrap();
    assert_eq!(full["status"], "awaiting-full-text");
    let finished = core.call("research.roles.run.finish", args).unwrap();
    assert_eq!(finished["steps"][4]["status"], "pending");
    assert_eq!(finished["state"], "partial");
    assert!(finished["report"]
        .as_str()
        .unwrap()
        .contains(full["record"]["message"].as_str().unwrap()));
    assert_eq!(finished["zoteroImported"], false);
    assert_eq!(finished["schedulesChanged"], false);
}

#[test]
fn source_generation_and_journal_data_are_frozen_even_after_new_settings() {
    let (_directory, core) = core();
    let run=core.call("research.roles.run.start",json!({"roleId":"research-extension","generation":{"model":"chosen-model","reasoningEffort":"high"}})).unwrap();
    core.put_setting(
        "generationDefaults",
        &json!({"model":"new-model","reasoningEffort":"low"}),
    )
    .unwrap();
    let saved = core
        .call("research.roles.run.status", json!({"runId":run["runId"]}))
        .unwrap();
    assert_eq!(saved["generation"]["model"], "chosen-model");
    assert_eq!(saved["journalFingerprint"], run["journalFingerprint"]);
}

#[test]
fn linked_pdf_full_text_and_adjacent_definitions_enter_the_real_prepared_request_and_survive_reopen(
) {
    let (directory, core) = core();
    let pdf = directory.path().join("synthetic-paper.pdf");
    let original = b"%PDF-1.4\n% Synthetic text-index test identity only\n";
    fs::write(&pdf, original).unwrap();
    let loaded = core.call("reader.load", json!({"path":pdf})).unwrap();
    let source_id = loaded["paperId"].as_str().unwrap();
    core.call("fulltext.index.pages",json!({"paperId":source_id,"attachmentKey":"local","sha256":loaded["sha256"],"pageCount":2,"pages":[{"page":1,"text":"A synthetic composite calibration study.\nThe observation equation is $y = f(x) + e$.\nHere x is a parameter and e is observation noise."},{"page":2,"text":"The second synthetic page describes experimental validation and identifies the limitations of this model."}]})).unwrap();
    let started=core.call("research.roles.run.start",json!({"roleId":"research-main","generationRequest":{"route":{"kind":"agent","agentKind":"codex"},"generationPrepared":true,"model":"fixture-model","reasoningEffort":"low"}})).unwrap();
    let args = json!({"runId":started["runId"]});
    let mut run = core
        .call("research.roles.run.status", args.clone())
        .unwrap();
    let mut candidate = example("core");
    candidate["selected"] = json!(true);
    run["items"] = json!([candidate]);
    run["next"] = json!("read");
    core.save_role_run(&run).unwrap();
    core.call("research.roles.run.link",json!({"runId":started["runId"],"paperId":"core","sourcePaperId":source_id,"attachmentKey":"local","identityConfirmed":true})).unwrap();
    let prepared = core
        .call(
            "research.roles.run.read.prepare",
            json!({"runId":started["runId"],"paperId":"core"}),
        )
        .unwrap();
    assert_eq!(prepared["status"], "generating");
    assert_eq!(prepared["context"]["coverage"]["fullText"], 1);
    let sent = prepared["context"]["items"].to_string();
    assert!(sent.contains("y = f(x) + e"));
    assert!(sent.contains("observation noise"));
    assert!(sent.contains("second synthetic page"));
    assert_eq!(prepared["record"]["truncated"], false);
    assert!(prepared["prompt"]
        .as_str()
        .unwrap()
        .contains("论文结构化阅读笔记"));
    core.call("research.roles.run.read.finish",json!({"runId":started["runId"],"paperId":"core","status":"completed","text":"# 合成全文阅读笔记\n\n已解释给定的观测公式与符号。","generation":{"sent":{"model":"fixture-model","reasoningEffort":"low"},"confirmed":{"model":"reported-fixture","reasoningEffort":null}}})).unwrap();
    drop(core);
    let reopened = Core::open(directory.path()).unwrap();
    let saved = reopened.call("research.roles.run.status", args).unwrap();
    assert_eq!(saved["reads"][0]["status"], "completed");
    assert_eq!(
        saved["reads"][0]["generation"]["sent"]["model"],
        "fixture-model"
    );
    assert!(saved["reads"][0]["context"]["items"]
        .to_string()
        .contains("observation noise"));
    let note_id = saved["reads"][0]["noteId"].as_str().unwrap();
    let notes = reopened.call("notes.list", json!({})).unwrap();
    let note = notes["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|note| note["id"] == note_id)
        .unwrap();
    assert!(note["content"]
        .as_str()
        .unwrap()
        .contains("已解释给定的观测公式与符号"));
    assert_eq!(note["paperId"], saved["reads"][0]["notePaperId"]);
    assert_eq!(fs::read(pdf).unwrap(), original);
}
