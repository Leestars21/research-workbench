// v002: synthetic-only measurements through the production Core entry point.
// All measurements and independent checks are saved before the final assertion.
#[test]
#[ignore = "explicit isolated Core synthetic probe; dedicated runner supplies a fresh fixture root"]
fn pending_core_context_payload_and_late_hit_measurements() {
    use std::io::Write;
    use std::time::Instant;
    assert_eq!(std::env::var("RWB_CORE_CONTEXT_SYNTHETIC_ONLY").as_deref(), Ok("1"));
    let isolated = std::path::PathBuf::from(std::env::var("RWB_CORE_CONTEXT_FIXTURE_ROOT").unwrap())
        .canonicalize().unwrap();
    assert!(std::env::temp_dir().canonicalize().unwrap().starts_with(&isolated));
    let output = isolated.join("metrics");
    fs::create_dir(&output).unwrap(); // Refuse an existing metrics directory.
    let (temp, core) = core();
    assert!(temp.path().canonicalize().unwrap().starts_with(&isolated));
    let marker = "nebulaquartz";
    let mut ids = Vec::new();
    let mut inputs = Vec::new();
    for index in 0..36 {
        let id = format!("note-core-payload-{index:02}");
        let body = match index {
            34 => format!("{marker} 中文🧪 long evidence line.\n").repeat(1600),
            35 => format!("{marker} short final evidence.\n"),
            _ => format!("Unrelated document {index:02}. 独立合成🧪\n").repeat(10 + index * 7),
        };
        inputs.push(json!({"id":id,"title":format!("Probe {index:02}"),
            "unicodeScalars":body.chars().count(),"utf8Bytes":body.len(),
            "expectedMatch":index>=34}));
        let saved = core.call("notes.save", json!({"id":id,"title":format!("Probe {index:02}"),"content":body})).unwrap();
        assert_eq!(saved["note"]["id"], id);
        ids.push(saved["note"]["id"].clone());
    }
    let project = saved_project(&core, json!({"noteIds":ids}));
    let mut measurements = Vec::new();
    let mut record = |name: &str, started: Instant, value: &Value| {
        let local_milliseconds = started.elapsed().as_secs_f64() * 1000.0;
        let result = value.get("result").unwrap_or(value);
        let quote_bytes: usize = result["items"].as_array().into_iter().flatten()
            .map(|item| text(item,"quote").len()).sum();
        let quote_scalars: usize = result["items"].as_array().into_iter().flatten()
            .map(|item| text(item,"quote").chars().count()).sum();
        let raw = value.to_string();
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
            .open(output.join(format!("{name}.json"))).unwrap();
        file.write_all(raw.as_bytes()).unwrap();
        measurements.push(json!({"name":name,"localCoreCallMilliseconds":local_milliseconds,
            "compactReceiptUtf8Bytes":raw.len(),"compactResultUtf8Bytes":result.to_string().len(),
            "quoteUtf8Bytes":quote_bytes,"quoteUnicodeScalars":quote_scalars,
            "wireOrModelPayloadBytes":Value::Null,"networkWaitMilliseconds":Value::Null,
            "itemCount":result["items"].as_array().map(Vec::len),
            "characters":result["characters"],"budget":result["budget"]}));
    };
    let started = Instant::now();
    let bundle = catalog(&core, &project, json!({}));
    record("catalog36", started, &bundle);
    assert_eq!(bundle["items"],json!([]));
    assert!(!bundle.to_string().contains(marker));
    let single = catalog(&core, &project, json!({"query":"Probe 34"}));
    let long_key = single["sources"].as_array().unwrap().iter()
        .find(|item|item["id"]==ids[34]).unwrap()["sourceKey"].clone();
    let run = begin(&core,&project,&bundle,"core-payload-late-hits");
    let started = Instant::now();
    let batch = call(&core,&run,"batch","business.project.search",
        json!({"projectId":project["id"],"query":marker,"maxCharacters":4000}));
    record("batch-default-late-hits",started,&batch);
    let run = begin(&core,&project,&bundle,"core-payload-no-hit");
    let started = Instant::now();
    let absent = call(&core,&run,"absent","business.project.search",
        json!({"projectId":project["id"],"query":"zxqnomatchsentinel"}));
    record("nonempty-scope-no-hit",started,&absent);
    let run = begin(&core,&project,&bundle,"core-payload-open-long");
    let started = Instant::now();
    let opened = call(&core,&run,"open","business.project.open",
        json!({"projectId":project["id"],"noteId":ids[34],"maxCharacters":6000}));
    record("single-open-6000",started,&opened);
    let run = begin(&core,&project,&bundle,"core-payload-search-max");
    let started = Instant::now();
    let maximum = call(&core,&run,"maximum","business.project.search",
        json!({"projectId":project["id"],"query":marker,"sourceKey":long_key,"maxCharacters":8000}));
    record("single-source-search-8000",started,&maximum);

    let two = catalog(&core,&project,json!({"scope":{"kind":"project","projectId":project["id"],"mode":"selected","selected":{"noteIds":[ids[34],ids[35]]}}}));
    let run = begin(&core,&project,&two,"core-payload-positive-control");
    let started = Instant::now();
    let positive = call(&core,&run,"positive","business.project.search",
        json!({"projectId":project["id"],"query":marker,"maxCharacters":4000}));
    record("two-positive-groups-control",started,&positive);

    let run = begin(&core,&project,&bundle,"core-payload-open-under");
    let started = Instant::now();
    let open_under = call(&core,&run,"under","business.project.open",
        json!({"projectId":project["id"],"noteId":ids[34],"maxCharacters":5999}));
    record("single-open-5999",started,&open_under);
    let run = begin(&core,&project,&bundle,"core-payload-search-under");
    let started = Instant::now();
    let search_under = call(&core,&run,"under","business.project.search",
        json!({"projectId":project["id"],"query":marker,"sourceKey":long_key,"maxCharacters":7999}));
    record("single-source-search-7999",started,&search_under);

    let mut over_limit = Vec::new();
    for (tool,limit) in [("business.project.open",6001),("business.project.search",8001)] {
        let run=begin(&core,&project,&bundle,&format!("core-payload-reject-{limit}"));
        let arguments=if tool=="business.project.open" {
            json!({"projectId":project["id"],"noteId":ids[34],"maxCharacters":limit})
        } else {
            json!({"projectId":project["id"],"query":marker,"sourceKey":long_key,"maxCharacters":limit})
        };
        let started=Instant::now();
        let response=core.call("business.tools.call",json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":"over-limit","toolId":tool,"arguments":arguments}));
        let value=match response { Ok(value)=>json!({"coreRejected":false,"unexpectedReceipt":value}), Err(error)=>json!({"coreRejected":true,"error":error}) };
        record(&format!("schema-reject-{limit}"),started,&value);
        over_limit.push(value);
    }

    let run=begin(&core,&project,&bundle,"core-payload-exhaust-total");
    let mut cumulative=Vec::new();
    for index in 0..5 {
        let started=Instant::now();
        let value=call(&core,&run,&format!("block-{index}"),"business.project.open",
            json!({"projectId":project["id"],"noteId":ids[34],"lineStart":index*200+1,"lineEnd":(index+1)*200,"maxCharacters":6000}));
        record(&format!("cumulative-block-{index}"),started,&value);
        cumulative.push(value);
    }
    let started=Instant::now();
    let after_exhaustion=call(&core,&run,"after-exhaustion-search","business.project.search",
        json!({"projectId":project["id"],"query":marker,"sourceKey":long_key,"maxCharacters":8000}));
    record("search-after-24000",started,&after_exhaustion);

    let has_both=|value:&Value| ids[34..].iter().all(|id|
        value["result"]["items"].as_array().unwrap().iter().any(|item|item["sourceId"]==*id));
    let all_positive=|value:&Value| value["result"]["items"].as_array().unwrap().iter()
        .all(|item|item["score"].as_u64().is_some_and(|n|n>0));
    let checks=vec![
        json!({"name":"all_valid_tools_completed","passed":([&batch,&absent,&opened,&maximum,&positive,&open_under,&search_under,&after_exhaustion].iter().all(|v|v["state"]=="completed")&&cumulative.iter().all(|v|v["state"]=="completed"))}),
        json!({"name":"nonempty_scope_no_match_is_empty","passed":absent["result"]["items"]==json!([])}),
        json!({"name":"open_5999_exact","passed":open_under["result"]["characters"]==5999}),
        json!({"name":"open_6000_exact","passed":opened["result"]["characters"]==6000}),
        json!({"name":"search_7999_budget_and_positive","passed":search_under["result"]["budget"]["perRead"]==7999&&search_under["result"]["characters"].as_u64().is_some_and(|n|n>0&&n<=7999)}),
        json!({"name":"search_8000_budget_and_positive","passed":maximum["result"]["budget"]["perRead"]==8000&&maximum["result"]["characters"].as_u64().is_some_and(|n|n>0&&n<=8000)}),
        json!({"name":"open_6001_schema_rejected","passed":over_limit[0]["coreRejected"]==true}),
        json!({"name":"search_8001_schema_rejected","passed":over_limit[1]["coreRejected"]==true}),
        json!({"name":"cumulative_first_four_are_6000_each","passed":cumulative[..4].iter().all(|v|v["result"]["characters"]==6000)}),
        json!({"name":"cumulative_reaches_24000_exact","passed":cumulative[3]["result"]["budget"]["used"]==24000&&cumulative[3]["result"]["budget"]["remaining"]==0}),
        json!({"name":"fifth_open_after_24000_is_empty","passed":cumulative[4]["result"]["characters"]==0&&cumulative[4]["result"]["items"]==json!([])&&cumulative[4]["result"]["budget"]["used"]==24000&&text(&cumulative[4]["result"],"notice").contains("预算")}),
        json!({"name":"search_after_24000_is_empty","passed":after_exhaustion["result"]["characters"]==0&&after_exhaustion["result"]["items"]==json!([])&&after_exhaustion["result"]["budget"]["used"]==24000}),
        json!({"name":"two_positive_groups_fit_control","passed":has_both(&positive)&&all_positive(&positive)}),
        json!({"name":"batch_4000_only_positive_and_within_budget","passed":batch["result"]["characters"].as_u64().is_some_and(|n|n<=4000)&&all_positive(&batch)}),
        json!({"name":"batch_4000_recalls_both_late_hits","passed":has_both(&batch)}),
    ];
    let passed=checks.iter().all(|check|check["passed"]==true);
    let report = json!({"status":if passed{"MEASURED_ALL_CHECKS_PASS"}else{"MEASURED_ASSERTION_FAILURES"},
        "fixture":"36 original synthetic notes, two matching tail groups",
        "inputs":inputs,"measurements":measurements,"checks":checks,
        "network":"No provider, peer, service, or model call is made by this test",
        "scope":"Core receipt serialization, not actual agent/model transport bytes"});
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
        .open(output.join("measurements.json")).unwrap();
    file.write_all(report.to_string().as_bytes()).unwrap();
    assert!(passed,"Saved measurements and independent checks: {}",output.join("measurements.json").display());
}
