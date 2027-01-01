// One focused production-entry regression; no provider, peer, or service.
#[test]
#[ignore = "explicit isolated Core synthetic probe; dedicated runner supplies a fresh fixture root"]
fn positive_filter_selected_scope_wide_budget_open_and_references() {
    use std::io::Write;
    use std::time::Instant;
    assert_eq!(std::env::var("RWB_CORE_CONTEXT_SYNTHETIC_ONLY").as_deref(), Ok("1"));
    let isolated = std::path::PathBuf::from(std::env::var("RWB_CORE_CONTEXT_FIXTURE_ROOT").unwrap())
        .canonicalize().unwrap();
    assert!(std::env::temp_dir().canonicalize().unwrap().starts_with(&isolated));
    let output = isolated.join("regression-metrics");
    fs::create_dir(&output).unwrap();
    let (temp, core) = core();
    assert!(temp.path().canonicalize().unwrap().starts_with(&isolated));
    let mut ids = Vec::new();
    for (index, body) in [
        "UNRELATED_ONLY independent 中文🧪.\n".repeat(40),
        "orbitalmarker group one 中文🧪.\n".repeat(120),
        "orbitalmarker group two evidence.\n".repeat(100),
        "orbitalmarker EXCLUDED_SELECTED_SOURCE.\n".repeat(30),
    ].iter().enumerate() {
        let saved = core.call("notes.save", json!({"id":format!("positive-filter-{index:02}"),
            "title":format!("Filter {index:02}"),"content":body})).unwrap();
        ids.push(saved["note"]["id"].clone());
    }
    let project = saved_project(&core, json!({"noteIds":ids}));
    let scope = json!({"kind":"project","projectId":project["id"],"mode":"selected",
        "selected":{"noteIds":[ids[0],ids[1],ids[2]]}});
    let bundle = catalog(&core, &project, json!({"scope":scope}));
    let mut measurements = Vec::new();
    let mut record = |name: &str, started: Instant, value: &Value| {
        let milliseconds = started.elapsed().as_secs_f64() * 1000.0;
        let result = value.get("result").unwrap_or(value);
        let items = result["items"].as_array();
        let raw = value.to_string();
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
            .open(output.join(format!("{name}.json"))).unwrap();
        file.write_all(raw.as_bytes()).unwrap();
        measurements.push(json!({"name":name,"localCoreCallMilliseconds":milliseconds,
            "compactReceiptUtf8Bytes":raw.len(),"compactResultUtf8Bytes":result.to_string().len(),
            "quoteUtf8Bytes":items.into_iter().flatten().map(|v|text(v,"quote").len()).sum::<usize>(),
            "quoteUnicodeScalars":items.into_iter().flatten().map(|v|text(v,"quote").chars().count()).sum::<usize>(),
            "wireOrModelPayloadBytes":Value::Null,"networkWaitMilliseconds":Value::Null}));
    };
    let run = begin(&core,&project,&bundle,"positive-filter-selected-nohit");
    let started = Instant::now();
    let absent = call(&core,&run,"nohit","business.project.search",
        json!({"projectId":project["id"],"query":"nohitxxsentinel","maxCharacters":8000}));
    record("selected-nonempty-nohit",started,&absent);

    let run = begin(&core,&project,&bundle,"positive-filter-selected-wide");
    let started = Instant::now();
    let wide = call(&core,&run,"wide","business.project.search",
        json!({"projectId":project["id"],"query":"orbitalmarker","maxCharacters":8000}));
    record("selected-cross-group-wide-8000",started,&wide);
    let started = Instant::now();
    let opened = call(&core,&run,"unrelated-open","business.project.open",
        json!({"projectId":project["id"],"noteId":ids[0],"maxCharacters":6000}));
    record("selected-unrelated-open",started,&opened);
    let started = Instant::now();
    let denied = call(&core,&run,"excluded-open","business.project.open",
        json!({"projectId":project["id"],"noteId":ids[3],"maxCharacters":6000}));
    record("excluded-open-denied",started,&denied);
    let started = Instant::now();
    let verified = verify_reads(&core,&run,&project).unwrap();
    record("read-references-verified",started,&verified);
    let started = Instant::now();
    let legacy = core.context_project_build(&json!({"projectId":project["id"],"question":"orbitalmarker",
        "scope":scope,"maxCharacters":8000})).unwrap();
    record("selected-default-builder-unchanged",started,&legacy);

    let items = wide["result"]["items"].as_array().unwrap();
    let both = ids[1..3].iter().all(|id|items.iter().any(|v|v["sourceId"]==*id));
    let checks = vec![
        json!({"name":"explicit_nonempty_selected_nohit_empty","passed":absent["state"]=="completed"&&absent["result"]["items"]==json!([])}),
        json!({"name":"selected_wide_both_groups_positive_and_in_scope","passed":wide["state"]=="completed"&&both&&items.iter().all(|v|v["score"].as_u64().is_some_and(|n|n>0)&&ids[1..3].contains(&v["sourceId"]))}),
        json!({"name":"wide_8000_budget_and_references","passed":wide["result"]["budget"]["perRead"]==8000&&wide["result"]["characters"].as_u64().is_some_and(|n|n>0&&n<=8000)&&items.iter().all(|v|text(v,"reference").starts_with('P'))}),
        json!({"name":"open_unrelated_selected_still_works","passed":opened["state"]=="completed"&&opened.to_string().contains("UNRELATED_ONLY")}),
        json!({"name":"excluded_source_still_denied","passed":denied["state"]=="failed"&&denied["result"].is_null()&&!denied.to_string().contains("EXCLUDED_SELECTED_SOURCE")}),
        json!({"name":"search_open_references_verify","passed":verified["verifiedContexts"]==2}),
        json!({"name":"selected_builder_without_flag_keeps_zero_score","passed":legacy["items"].as_array().unwrap().iter().any(|v|v["sourceId"]==ids[0]&&v["score"]==0)}),
    ];
    let passed = checks.iter().all(|v|v["passed"]==true);
    let report = json!({"status":if passed{"MEASURED_ALL_CHECKS_PASS"}else{"MEASURED_ASSERTION_FAILURES"},
        "measurements":measurements,"checks":checks,"selected":scope,"excludedId":ids[3]});
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
        .open(output.join("measurements.json")).unwrap();
    file.write_all(report.to_string().as_bytes()).unwrap();
    assert!(passed,"Saved focused regression: {}",output.join("measurements.json").display());
}
