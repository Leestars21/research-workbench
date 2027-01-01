//! Isolated contract/regression tests; these are not real research acceptance.
use super::*;
use crate::test_support::core;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
};

fn verified_run() -> Value {
    json!({"currentYear":2026,"currentDate":"2026-12-07","librarySnapshot":{"complete":true,"inventoryVerified":true,"libraryVersion":23,"items":[]},"decisionSnapshot":{"complete":true,"items":[]},"diarySnapshot":{"available":true,"records":[]},"historySnapshot":{"complete":true,"items":[]},"journalRecords":[]})
}

#[test]
fn candidate_057_decision_invalidates_saved_report_and_undo_preserves_history() {
    let (_temp, core) = core();
    let root = core.root.clone();
    let mut run = core.call("research.roles.run.start", json!({"runId":"057-report-decision","roleId":"research-main","overrides":{"sourceWorkspace":"","diaryPath":"","workflowInputs":[],"maxReadingTasks":0}})).unwrap();
    for (key, value) in verified_run().as_object().unwrap() { run[key] = value.clone(); }
    let role = run["configSnapshot"].clone();
    let mut items = vec![scoring::screen(&paper(), &role, &run)];
    run["quota"] = scoring::select(&mut items, &role);
    assert_eq!(items[0]["selected"], true);
    let id = items[0]["id"].clone();
    run["items"] = json!(items);
    run["state"] = json!("completed");
    run["review"] = json!({"status":"completed","selectedCandidateIds":[id],"sectionsValidated":true,"standardOutputsComplete":true,"text":"Synthetic retained review"});
    let output_path = root.join("retained-synthetic-report.md");
    fs::write(&output_path, "Synthetic retained output").unwrap();
    run["outputs"] = json!([{"kind":"research-summary","path":output_path}]);
    run["report"] = json!("Synthetic retained report");
    core.save_role_run(&run).unwrap();
    let decide = |action: &str| {
        let current = core.call("research.roles.run.status", json!({"runId":run["runId"]})).unwrap();
        core.call("research.roles.run.decision", json!({"runId":run["runId"],"paperId":id,"action":action,"expectedUpdatedAt":current["candidateRevision"]})).unwrap()
    };
    let ignored = decide("ignore");
    assert_eq!(ignored["items"][0]["selected"], false);
    assert_eq!(ignored["review"]["staleAfterLibraryRefresh"], true);
    assert_eq!(ignored["review"]["standardOutputsComplete"], false);
    assert_eq!(ignored["outputsStale"], true);
    assert_eq!(ignored["state"], "partial");
    let future = core.call("research.roles.run.start", json!({"runId":"057-future-decision","roleId":"research-main","overrides":{"sourceWorkspace":"","diaryPath":"","workflowInputs":[],"maxReadingTasks":0}})).unwrap();
    let excluded = |current: &Value| core.role_history_snapshot(current).unwrap()["items"].as_array().unwrap().iter().any(|p| p["id"] == id && p["explicitUserExcluded"] == true);
    assert!(!excluded(&future));
    decide("exclude");
    assert!(excluded(&future));
    let undone = decide("undo");
    assert_eq!(undone["items"][0]["userDecision"]["action"], "ignore");
    assert!(!excluded(&future));
    let restored = decide("undo");
    assert_eq!(restored["items"][0]["selected"], true);
    assert!(restored["items"][0]["userDecision"].is_null());
    assert_eq!(restored["review"]["standardOutputsComplete"], false);
    assert_eq!(restored["review"]["text"], run["review"]["text"]);
    assert_eq!(restored["report"], run["report"]);
    assert_eq!(restored["outputs"], run["outputs"]);
    assert_eq!(fs::read_to_string(&output_path).unwrap(), "Synthetic retained output");
    assert_eq!(core.db.lock().unwrap().query_row("SELECT count(*) FROM model_runs", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
    drop(core);
    let reopened = Core::open(&root).unwrap();
    let saved = reopened.call("research.roles.run.status", json!({"runId":run["runId"]})).unwrap();
    assert_eq!(saved["items"], restored["items"]);
    assert_eq!(saved["outputsStale"], true);
    assert_eq!(saved["state"], "partial");
    assert_eq!(saved["review"]["standardOutputsComplete"], false);
    assert_eq!(saved["outputs"], restored["outputs"]);
    assert_eq!(reopened.db.lock().unwrap().query_row("SELECT count(*) FROM model_runs", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
}

#[test]
#[ignore = "explicit isolated 057 twelve-candidate acceptance"]
fn candidate_057_twelve_cases_page_two_failure_decisions_and_reopen() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let root=std::path::PathBuf::from(std::env::var("RWB_057_VAULT").expect("isolated vault"));assert!(!root.exists());fs::create_dir_all(&root).unwrap();
    let core=Core::open(&root).unwrap();core.put_setting("zoteroProfileDiscovery",&json!(false)).unwrap();
    let titles=["Synthetic research methodology and measurement validity", "Synthetic evidence quality estimation for controlled sample measurements", "Synthetic measurement variability in replicated observations", "Synthetic observation noise estimates for controlled measurements", "Synthetic response inference across controlled observations", "Synthetic parameter identifiability in simple model simulations", "Synthetic replicated validation of measurement distributions", "Synthetic posterior checking for measurement reliability", "Synthetic stochastic uncertainty in calibrated simulations", "Synthetic evidence selection for residual discrepancy prediction", "Synthetic joint variance analysis of nonlinear statistical models", "Synthetic reliable inference of measurement probability distributions"];
    let mut candidates=Vec::new();for (i,title) in titles.iter().enumerate(){let mut p=paper();p["id"]=json!(format!("c{:02}",i+1));p["title"]=json!(title);p["doi"]=json!(format!("10.9999/c{:02}",i+1));p["stableUrl"]=json!(format!("https://example.invalid/c{:02}",i+1));if i==2||i==5{p["doi"]=json!("");}if i==5{p["stableUrl"]=json!("");}candidates.push(p);}
    let mut inventory:Vec<Value>=(0..100).map(|i|json!({"key":format!("F{i:07}"),"data":{"itemType":"journalArticle","title":format!("Unrelated synthetic stock item {i}")}})).collect();
    for (index,candidate) in [(0,2),(1,3)] {inventory[index]=json!({"key":format!("K{candidate:07}"),"data":{"itemType":"journalArticle","title":candidates[candidate]["title"],"DOI":if candidate==3{json!("10.9999/other-version")}else{Value::Null}}});}
    inventory[2]=json!({"key":"K0000005","data":{"itemType":"journalArticle","title":"Synthetic older edition","DOI":"10.9999/older", "relations":{"is-version-of":"https://doi.org/10.9999/c05"}}});
    inventory[3]=json!({"key":"K0000012","data":{"itemType":"journalArticle","title":"Synthetic reliable inferenc of measurement probability distributions","DOI":"10.9999/near-title"}});
    inventory.push(json!({"key":"LIB05702","data":{"itemType":"journalArticle","title":candidates[1]["title"],"DOI":"DOI: HTTPS://DX.DOI.ORG/10.9999/C02"}}));
    let fail=Arc::new(AtomicBool::new(true));let seen=Arc::new(Mutex::new(Vec::<String>::new()));let failures=fail.clone();let log=seen.clone();let stock=inventory.clone();
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();let endpoint=format!("http://{}",listener.local_addr().unwrap());
    std::thread::spawn(move||{for connection in listener.incoming(){let Ok(mut stream)=connection else{continue};let mut buffer=[0;8192];let count=stream.read(&mut buffer).unwrap_or(0);let request=String::from_utf8_lossy(&buffer[..count]);let line=request.lines().next().unwrap_or("").to_string();log.lock().unwrap().push(line.clone());let start=line.split("start=").nth(1).and_then(|s|s.split(|c:char|!c.is_ascii_digit()).next()).and_then(|s|s.parse::<usize>().ok()).unwrap_or(0);let limit=line.split("limit=").nth(1).and_then(|s|s.split(|c:char|!c.is_ascii_digit()).next()).and_then(|s|s.parse::<usize>().ok()).unwrap_or(100);let failed=start==100&&failures.load(Ordering::SeqCst);let body=if failed{"synthetic page two unavailable".into()}else{json!(stock.iter().skip(start).take(limit).cloned().collect::<Vec<_>>()).to_string()};let response=format!("HTTP/1.1 {} OK\r\nContent-Type: application/json\r\nTotal-Results: 101\r\nLast-Modified-Version: 23\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",if failed{503}else{200},body.len());let _=stream.write_all(response.as_bytes());}});
    core.put_setting("zoteroUrl",&json!(endpoint)).unwrap();
    let start=|id:&str|core.call("research.roles.run.start",json!({"runId":id,"roleId":"research-main","overrides":{"sourceWorkspace":"","diaryPath":"","workflowInputs":[],"maxReadingTasks":0}})).unwrap();
    let mut prior=start("057-prior-history");prior["state"]=json!("partial");prior["items"]=json!([{ "id":"prior7","title":candidates[6]["title"],"doi":candidates[6]["doi"],"selected":true},{"id":"prior8","title":candidates[7]["title"],"doi":candidates[7]["doi"]}]);prior["reads"]=json!([{"paperId":"prior8","status":"completed","truncated":false}]);core.save_role_run(&prior).unwrap();
    let mut run=start("057-twelve");for (key,value) in verified_run().as_object().unwrap(){run[key]=value.clone();}run["historySnapshot"]=core.role_history_snapshot(&run).unwrap();run["state"]=json!("partial");run["next"]=json!("done");run["roleName"]=json!("Synthetic 057 candidates");run["configSnapshot"]["question"]=json!("Original synthetic question: screen twelve candidates");run["report"]=json!("Synthetic retained report; no model execution.");run["review"]=json!({"status":"skipped","message":"No model inference in this fixture"});
    // Complete known stock is used to define the pre-failure expectation table.
    run["librarySnapshot"]["items"]=json!(inventory.iter().map(|item|json!({"key":item["key"],"title":item["data"]["title"],"doi":item["data"]["DOI"],"relations":item["data"]["relations"]})).collect::<Vec<_>>());
    let role=run["configSnapshot"].clone();let mut items=candidates.iter().map(|p|scoring::screen(p,&role,&run)).collect::<Vec<_>>();run["quota"]=scoring::select(&mut items,&role);run["items"]=json!(items);core.save_role_run(&run).unwrap();
    let decide=|id:&str,action:&str|{let r=core.call("research.roles.run.status",json!({"runId":"057-twelve"})).unwrap();core.call("research.roles.run.decision",json!({"runId":"057-twelve","paperId":id,"action":action,"expectedUpdatedAt":r["candidateRevision"]})).unwrap()};
    decide("c09","exclude");decide("c10","ignore");
    let failed=core.call("research.roles.run.library.refresh",json!({"runId":"057-twelve"})).unwrap();assert_eq!(failed["librarySnapshot"]["inventoryVerified"],false);assert!(failed["items"].as_array().unwrap().iter().all(|p|p["selected"]==false));let c11=failed["items"].as_array().unwrap().iter().find(|p|p["id"]=="c11").unwrap();assert_eq!(c11["screeningStatus"],"identity-pending");
    let failed_requests=seen.lock().unwrap().clone();assert!(failed_requests.iter().any(|r|r.contains("start=100")));
    fail.store(false,Ordering::SeqCst);let recovered=core.call("research.roles.run.library.refresh",json!({"runId":"057-twelve"})).unwrap();assert_eq!(recovered["librarySnapshot"]["inventoryVerified"],true);assert_eq!(recovered["report"],run["report"]);
    let expectations:Value=serde_json::from_str(include_str!("synthetic-expectations.json")).unwrap();
    for expected in expectations.as_array().unwrap(){if expected["phase"]=="failed-page-two"{continue;}let actual=recovered["items"].as_array().unwrap().iter().find(|p|p["id"]==expected["id"]).unwrap();assert_eq!(actual["screeningStatus"],expected["status"],"{}: {actual}",expected["id"]);if expected.get("inLibrary").is_some(){assert_eq!(actual["inLibrary"],expected["inLibrary"]);}if expected["possibleDuplicate"]==true{assert!(actual["literatureStates"].as_array().unwrap().contains(&json!("suspected-duplicate")));}if expected.get("fact").is_some(){assert!(actual["literatureStates"].as_array().unwrap().contains(&expected["fact"]));}if expected.get("decision").is_some(){assert_eq!(actual["userDecision"]["action"],expected["decision"]);}assert_eq!(actual["selected"],expected["selected"],"{}",expected["id"]);}
    let undone=decide("c09","undo");assert!(undone["items"].as_array().unwrap().iter().any(|p|p["id"]=="c09"&&p["userDecision"].is_null()));
    let stale=core.call("research.roles.run.decision",json!({"runId":"057-twelve","paperId":"c01","action":"keep","expectedUpdatedAt":recovered["candidateRevision"]}));assert!(stale.is_err());
    decide("c01","keep");
    for p in &candidates{core.save_paper(p.clone()).unwrap();}
    let project=core.call("projects.save",json!({"name":"Synthetic 057 reading project","paperIds":[],"noteIds":[],"sessionIds":[]})).unwrap();
    let requests=seen.lock().unwrap().clone();assert!(requests.iter().all(|r|r.starts_with("GET ")));assert!(requests[failed_requests.len()..].iter().any(|r|r.contains("start=100")));
    assert_eq!(core.db.lock().unwrap().query_row("SELECT count(*) FROM model_runs",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    let mut current=bundled_roles()[0].clone();current["question"]=json!("Current synthetic role question");current["sourceWorkspace"]=json!("");current["diaryPath"]=json!("");current["workflowInputs"]=json!([]);current["maxReadingTasks"]=json!(0);current["earlyPaperExceptions"]=json!([]);current["lookbackDays"]=json!([3650]);for group in current["queryGroups"].as_array_mut().unwrap(){group["minimumQueries"]=json!({"OpenAlex":0,"Crossref":0});}core.call("research.roles.save",json!({"role":current,"expectedVersion":current["configVersion"]})).unwrap();
    let final_run=core.call("research.roles.run.status",json!({"runId":"057-twelve"})).unwrap();drop(core);let reopened=Core::open(&root).unwrap();assert_eq!(reopened.call("research.roles.run.status",json!({"runId":"057-twelve"})).unwrap()["items"],final_run["items"]);
    let out=std::path::PathBuf::from(std::env::var("RWB_057_OUT").unwrap());fs::create_dir_all(&out).unwrap();fs::write(out.join("receipt.json"),serde_json::to_vec_pretty(&json!({"status":"passed","evidenceKind":"real Core; synthetic fixed candidates and loopback paginated stock; no model","vault":root,"run":final_run,"failed":failed,"recovered":recovered,"project":project,"expectations":expectations,"stock":inventory,"requests":requests,"failedRequests":failed_requests,"zoteroWrites":0,"modelRequests":0,"correctCases":12})).unwrap()).unwrap();
}

#[test]
fn final_inventory_change_invalidates_newness_without_repeating_full_library_scan_or_model() {
    let (_directory, core) = core();
    let items = Arc::new(Mutex::new(Vec::new()));
    core.put_setting("zoteroUrl", &json!(live_inventory(items.clone(), Some(23))))
        .unwrap();
    let started = core
        .call("research.roles.run.start", json!({"roleId":"research-main"}))
        .unwrap();
    let mut run = core
        .call(
            "research.roles.run.prepare",
            json!({"runId":started["runId"]}),
        )
        .unwrap();
    assert!(core.role_verify_inventory_version(&mut run));
    assert_eq!(
        run["libraryAudit"]["finalVersionCheck"]["fullInventoryReused"],
        true
    );
    let mut candidate = scoring::screen(&paper(), &run["configSnapshot"], &run);
    candidate["selected"] = json!(true);
    run["items"] = json!([candidate]);
    items.lock().unwrap().push(json!({"key":"CHANGED","data":{"itemType":"journalArticle","title":paper()["title"],"DOI":paper()["doi"]}}));
    assert!(!core.role_verify_inventory_version(&mut run));
    assert_eq!(run["librarySnapshot"]["inventoryVerified"], false);
    assert_eq!(run["items"][0]["selected"], false);
    assert_eq!(run["items"][0]["noveltyVerified"], false);
    assert_eq!(run["review"]["staleAfterLibraryRefresh"], true);
}

#[test]
fn final_instructions_are_sent_and_rule_files_cannot_silently_replace_the_input_entry() {
    let (directory, core) = core();
    let started=core.call("research.roles.run.start",json!({"roleId":"research-main","overrides":{"instructions":"EXPLICIT_FINAL_INSTRUCTION","boundaries":["EXPLICIT_FINAL_BOUNDARY"]}})).unwrap();
    let context = workflow::context_text(&started);
    assert!(context.contains("EXPLICIT_FINAL_INSTRUCTION"));
    assert!(context.contains("EXPLICIT_FINAL_BOUNDARY"));
    let rules = directory.path().join("unsafe-rules.json");
    fs::write(
        &rules,
        r#"{"roleOverrides":{"workflowInputs":[],"sourceWorkspace":"another directory"}}"#,
    )
    .unwrap();
    let result=core.call("research.roles.run.preview",json!({"roleId":"research-main","runId":"rules-source-change","overrides":{"workflowInputs":[{"id":"rules","kind":"rules","path":rules,"required":true}]}}));
    assert!(result.unwrap_err().contains("不能变更资料入口"));
}

fn paper() -> Value {
    json!({"id":"fixture-paper","title":"Synthetic research methodology and measurement validity","doi":"10.9999/fixture","stableUrl":"https://doi.org/10.9999/fixture","authors":["Fixture Author"],"year":2024,"publicationDate":"2024-05-10","abstract":"Research methodology, measurement validity and external validation in simulated datasets.","venue":"Synthetic Evidence Journal"})
}

fn live_inventory(items: Arc<Mutex<Vec<Value>>>, version: Option<i64>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            let Ok(mut stream) = connection else {
                continue;
            };
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let body = serde_json::to_string(&*items.lock().unwrap()).unwrap();
            let count = items.lock().unwrap().len();
            let header = version
                .map(|version| format!("Last-Modified-Version: {version}\r\n"))
                .unwrap_or_default();
            let response=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTotal-Results: {count}\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
            let _ = stream.write_all(response.as_bytes());
        }
    });
    address
}

#[test]
fn preview_freezes_real_input_layers_without_creating_a_run_or_output_directory() {
    let (directory, core) = core();
    let profile = directory.path().join("profile.json");
    fs::write(
        &profile,
        r#"{"roleDefaults":{"background":"profile value"}}"#,
    )
    .unwrap();
    let rules = directory.path().join("rules.json");
    fs::write(&rules, r#"{"roleOverrides":{"background":"rules value"}}"#).unwrap();
    core.put_setting("researchDefaults", &json!({"background":"global value"}))
        .unwrap();
    let args = json!({"roleId":"research-main","runId":"preview-contract","asOfDate":"2026-12-07","overrides":{"background":"temporary value","workflowInputs":[{"id":"profile","label":"profile","kind":"profile","path":profile,"required":true},{"id":"rules","label":"rules","kind":"rules","path":rules,"required":true}],"specialRules":{"background":"special value","calendarYears":7},"lookbackDays":[2557]}});
    let preview = core
        .call("research.roles.run.preview", args.clone())
        .unwrap();
    assert_eq!(preview["canStart"], true);
    assert_eq!(preview["role"]["background"], "temporary value");
    assert_eq!(
        preview["configurationSnapshot"]["window"]["from"],
        "2019-12-07"
    );
    assert_eq!(
        preview["configurationSnapshot"]["inputFiles"][0]["sha256"],
        hash(&fs::read(&profile).unwrap())
    );
    assert!(!Path::new(text(&preview, "outputDirectory")).exists());
    assert_eq!(
        core.db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM discovery_runs", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let mut start = args;
    start["expectedConfigurationFingerprint"] =
        preview["configurationSnapshot"]["fingerprint"].clone();
    let run = core.call("research.roles.run.start", start).unwrap();
    assert_eq!(run["plannedOutputDirectory"], preview["outputDirectory"]);
    assert_eq!(
        run["configurationSnapshot"],
        preview["configurationSnapshot"]
    );
}

#[test]
fn changed_or_missing_required_input_blocks_start_and_preserves_the_source() {
    let (directory, core) = core();
    let source = directory.path().join("rules.md");
    fs::write(&source, "first rule").unwrap();
    let args = json!({"roleId":"research-main","runId":"changed-input","overrides":{"workflowInputs":[{"id":"source","label":"source","kind":"rules","path":source,"required":true}]}});
    let preview = core
        .call("research.roles.run.preview", args.clone())
        .unwrap();
    fs::write(&source, "second rule").unwrap();
    let mut changed = args.clone();
    changed["expectedConfigurationFingerprint"] =
        preview["configurationSnapshot"]["fingerprint"].clone();
    assert!(core
        .call("research.roles.run.start", changed)
        .unwrap_err()
        .contains("预览后"));
    assert_eq!(
        core.db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM discovery_runs", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let mut missing = args;
    missing["overrides"]["workflowInputs"][0]["path"] = json!(directory.path().join("missing.md"));
    let blocked = core
        .call("research.roles.run.preview", missing.clone())
        .unwrap();
    assert_eq!(blocked["canStart"], false);
    assert!(!blocked["blockingIssues"].as_array().unwrap().is_empty());
    assert!(core.call("research.roles.run.start", missing).is_err());
    assert_eq!(fs::read_to_string(source).unwrap(), "second rule");
}

#[test]
fn explicit_selection_and_large_readable_index_have_separate_raw_and_model_coverage() {
    let (directory, core) = core();
    let source = directory.path().join("prompt.md");
    fs::write(
        &source,
        "old task\nactual rule\nactual boundary\nunrelated task",
    )
    .unwrap();
    let index = directory.path().join("index.jsonl");
    let content=(0..700).map(|number|json!({"title":format!("Long indexed paper {number} {}","x".repeat(60)),"zotero_item_key":format!("K{number}"),"note_markdown":"notes/a.md","abstract":"a".repeat(3500)}).to_string()).collect::<Vec<_>>().join("\n");
    assert!(content.len() > 2 * 1024 * 1024);
    fs::write(&index, &content).unwrap();
    let preview=core.call("research.roles.run.preview",json!({"roleId":"research-main","runId":"index-read","overrides":{"workflowInputs":[{"id":"rule","kind":"rules","path":source,"required":true,"lineStart":2,"lineEnd":3},{"id":"index","kind":"readable-index","path":index,"required":true,"indexOnly":true,"fullTextRead":false}]}})).unwrap();
    assert_eq!(preview["canStart"], true);
    let files = &preview["configurationSnapshot"]["inputFiles"];
    assert_eq!(files[0]["text"], "actual rule\nactual boundary");
    assert_eq!(
        files[0]["selectedSha256"],
        hash(b"actual rule\nactual boundary")
    );
    assert_eq!(files[1]["sha256"], hash(content.as_bytes()));
    assert_eq!(files[1]["lineCount"], 700);
    assert_eq!(files[1]["indexEntries"].as_array().unwrap().len(), 700);
    assert_eq!(files[1]["fullTextRead"], false);
    assert_eq!(files[1]["modelSummaryComplete"], false);
    assert!(files[1]["modelCharacters"].as_u64().unwrap() < 31000);
}

#[test]
fn calendar_window_and_early_method_exception_do_not_pad_new_core_quota() {
    let mut role = bundled_roles()[0].clone();
    role["lookbackDays"] = json!([2557]);
    role["calendarYears"] = json!(7);
    role["earlyPaperExceptions"] =
        json!([{"doi":"10.9999/fixture","reason":"explicit method value"}]);
    let mut candidate = paper();
    candidate["publicationDate"] = json!("2020-01-01");
    candidate["year"] = json!(2020);
    assert_eq!(
        scoring::screen(&candidate, &role, &verified_run())["screeningStatus"],
        "method-reference"
    );
    role["earlyPaperExceptions"] = json!([]);
    assert_eq!(
        scoring::screen(&candidate, &role, &verified_run())["screeningStatus"],
        "included"
    );
    candidate["publicationDate"] = json!("2019-12-06");
    candidate["year"] = json!(2019);
    assert_eq!(
        scoring::screen(&candidate, &role, &verified_run())["screeningStatus"],
        "excluded"
    );
    role["earlyPaperExceptions"] = json!([{"doi":"10.9999/fixture","reason":"method exception"}]);
    let mut items = vec![scoring::screen(&candidate, &role, &verified_run())];
    assert_eq!(scoring::select(&mut items, &role)["selected"], 0);
    let leap = chrono::NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
    assert_eq!(
        workflow::cutoff(&role, leap, 2557).to_string(),
        "2017-02-28"
    );
}

#[test]
fn configured_specialty_can_use_neural_and_impact_methods_without_main_profile_downgrade() {
    let mut role = bundled_roles()[0].clone();
    role["researchFitPolicy"] = json!({"mode":"configured"});
    role["deferredTopics"] = json!([]);
    role["queryGroups"] = json!([{"id":"independent","label":"specialty","enabled":true,"terms":["Bayesian neural network composite impact"],"weight":1.0,"minimumQueries":{"OpenAlex":1,"Crossref":1}}]);
    let mut candidate = paper();
    candidate["title"] = json!("Bayesian neural network for composite impact prediction");
    candidate["abstract"] =
        json!("Bayesian neural network weights and posterior inference for composite impact.");
    let screened = scoring::screen(&candidate, &role, &verified_run());
    assert_eq!(screened["researchFit"]["policy"], "configured");
    assert_eq!(screened["researchFit"]["scope"], "current_core");
    assert_eq!(screened["screeningStatus"], "included");
}

#[test]
fn normalized_doi_exact_no_doi_and_version_suspects_are_distinct() {
    let role = bundled_roles()[0].clone();
    let candidate = paper();
    let mut run = verified_run();
    run["librarySnapshot"]["items"] =
        json!([{"key":"DOIKEY","doi":"DOI: HTTPS://DX.DOI.ORG/10.9999/FIXTURE"}]);
    assert_eq!(scoring::screen(&candidate, &role, &run)["inLibrary"], true);
    run["librarySnapshot"]["items"] = json!([{"key":"TITLEKEY","title":candidate["title"]}]);
    assert_eq!(
        scoring::screen(&candidate, &role, &run)["matchedZoteroKey"],
        "TITLEKEY"
    );
    run["librarySnapshot"]["items"] =
        json!([{"key":"VERSION","doi":"10.9999/other-version","title":candidate["title"]}]);
    let suspected = scoring::screen(&candidate, &role, &run);
    assert_eq!(suspected["inLibrary"], false);
    assert_eq!(suspected["screeningStatus"], "manual-review");
    assert_eq!(suspected["noveltyVerified"], false);
    assert!(suspected["literatureStates"]
        .as_array()
        .unwrap()
        .contains(&json!("suspected-duplicate")));
    run["librarySnapshot"]["items"] = json!([{"key":"RELATED","doi":"10.9999/other-version","title":"Different version title","relations":{"is-version-of":"https://doi.org/10.9999/fixture"}}]);
    assert_eq!(
        scoring::screen(&candidate, &role, &run)["noveltyVerified"],
        false
    );
}

#[test]
fn markdown_doi_link_delimiters_are_removed_without_altering_valid_internal_parentheses() {
    let mut candidate = paper();
    candidate["selected"] = json!(true);
    candidate["noveltyVerified"] = json!(true);
    let run = json!({"items":[candidate]});
    let sections = json!({"recommendations":"Synthetic research methodology and measurement validity [原文](https://doi.org/10.9999/fixture)","presentation-frame":"实际数学与证据范围"});
    assert!(workflow::recommendation_policy_errors(&run, &sections).is_empty());
    let legitimate = "10.9999/SYNTHETIC-0000(99)01234-5";
    assert_eq!(
        scoring::normalized_doi(legitimate),
        legitimate.to_lowercase()
    );
    let mut run = run;
    run["items"][0]["doi"] = json!(legitimate);
    let sections = json!({"recommendations":format!("Synthetic research methodology and measurement validity [原文](https://doi.org/{legitimate})"),"presentation-frame":"方法与证据边界"});
    assert!(workflow::recommendation_policy_errors(&run, &sections).is_empty());
    assert_eq!(
        scoring::normalized_doi("10.9999/(method)"),
        "10.9999/(method)"
    );
}

#[test]
fn history_states_coexist_without_turning_import_or_diary_into_user_rejection_or_full_read() {
    let (directory, core) = core();
    let source = directory.path().join("history.json");
    fs::write(&source,json!({"decisions":[{"canonical_doi":"10.9999/fixture","user_label":"import","title":paper()["title"]}],"candidates":[paper()],"recorded_background_excluded_from_new_main_recommendations":[paper()],"other_excluded_or_unverified_leads":[paper()]}).to_string()).unwrap();
    let mut run=core.call("research.roles.run.start",json!({"roleId":"research-main","runId":"history-states","overrides":{"workflowInputs":[{"id":"history","kind":"history","required":true,"path":source}]}})).unwrap();
    run["historySnapshot"] = core.role_history_snapshot(&run).unwrap();
    run["librarySnapshot"] = verified_run()["librarySnapshot"].clone();
    run["decisionSnapshot"] = json!({"complete":true,"items":[]});
    run["diarySnapshot"] = json!({"available":true,"records":[{"title":paper()["title"]}]});
    let screened = scoring::screen(&paper(), &run["configSnapshot"], &run);
    let states = screened["literatureStates"].as_array().unwrap();
    assert!(states.contains(&json!("previously-recommended")));
    assert!(states.contains(&json!("diary-recorded")));
    assert!(!states.contains(&json!("user-excluded")));
    assert!(!states.contains(&json!("already-read")));
    assert_eq!(screened["noveltyVerified"], false);
}

#[test]
fn missing_library_version_and_failed_refresh_cannot_prove_newness() {
    let role = bundled_roles()[0].clone();
    let mut run = verified_run();
    run["librarySnapshot"]["libraryVersion"] = Value::Null;
    assert_eq!(
        scoring::screen(&paper(), &role, &run)["screeningStatus"],
        "identity-pending"
    );
    let (_directory, core) = core();
    let items = Arc::new(Mutex::new(Vec::new()));
    let endpoint = live_inventory(items, None);
    core.put_setting("zoteroUrl", &json!(endpoint)).unwrap();
    let started = core
        .call("research.roles.run.start", json!({"roleId":"research-main"}))
        .unwrap();
    let prepared = core
        .call(
            "research.roles.run.prepare",
            json!({"runId":started["runId"]}),
        )
        .unwrap();
    assert_eq!(prepared["librarySnapshot"]["inventoryVerified"], false);
    core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1"))
        .unwrap();
    let refreshed = core
        .call(
            "research.roles.run.library.refresh",
            json!({"runId":started["runId"]}),
        )
        .unwrap();
    assert_eq!(refreshed["libraryAudit"]["inventoryVerified"], false);
    assert!(!text(&refreshed["libraryAudit"], "error").is_empty());
}

#[test]
fn fresh_library_refresh_removes_new_recommendation_and_preserves_reading_source_and_activity() {
    let (_directory, core) = core();
    let items = Arc::new(Mutex::new(Vec::new()));
    core.put_setting("zoteroUrl", &json!(live_inventory(items.clone(), Some(23))))
        .unwrap();
    let started = core
        .call("research.roles.run.start", json!({"roleId":"research-main"}))
        .unwrap();
    let mut run = started.clone();
    for (key, value) in verified_run().as_object().unwrap() {
        run[key] = value.clone();
    }
    let mut candidate = scoring::screen(&paper(), &run["configSnapshot"], &run);
    candidate["selected"] = json!(true);
    candidate["readingSource"] =
        json!({"paperId":"source-fixture","attachmentKey":"ATTACH","identityConfirmed":true});
    run["items"] = json!([candidate]);
    run["reads"] = json!([{"paperId":"fixture-paper","status":"completed","text":"saved real-shape fixture text","activity":{"operations":[{"type":"tool-call","label":"fixture"}]}}]);
    core.save_role_run(&run).unwrap();
    items.lock().unwrap().push(json!({"key":"NEWKEY","data":{"itemType":"journalArticle","title":paper()["title"],"DOI":"10.9999/fixture","date":"2024","creators":[],"collections":[]}}));
    let refreshed = core
        .call(
            "research.roles.run.library.refresh",
            json!({"runId":started["runId"]}),
        )
        .unwrap();
    assert_eq!(refreshed["items"][0]["selected"], false);
    assert_eq!(
        refreshed["items"][0]["readingSource"],
        run["items"][0]["readingSource"]
    );
    assert_eq!(refreshed["reads"], run["reads"]);
    assert_eq!(refreshed["review"]["staleAfterLibraryRefresh"], true);
}

#[test]
fn copy_disable_archive_restore_preserves_old_run_snapshot() {
    let (_directory, core) = core();
    let original = core.role_by_id("research-main").unwrap();
    let copied = core
        .call(
            "research.roles.copy",
            json!({"id":"research-main","name":"fixture copy"}),
        )
        .unwrap()["role"]
        .clone();
    assert_eq!(copied["configVersion"], 1);
    assert_ne!(copied["id"], original["id"]);
    let started = core
        .call("research.roles.run.start", json!({"roleId":copied["id"]}))
        .unwrap();
    let mut disabled = copied.clone();
    disabled["enabled"] = json!(false);
    let disabled = core
        .call(
            "research.roles.save",
            json!({"role":disabled,"expectedVersion":1}),
        )
        .unwrap()["role"]
        .clone();
    assert!(core
        .call("research.roles.run.start", json!({"roleId":copied["id"]}))
        .is_err());
    let archived = core
        .call(
            "research.roles.delete",
            json!({"id":copied["id"],"expectedVersion":disabled["configVersion"],"confirmed":true}),
        )
        .unwrap()["role"]
        .clone();
    assert!(
        !core.call("research.roles.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|role| role["id"] == copied["id"])
    );
    let history = core
        .call("research.roles.history", json!({"id":copied["id"]}))
        .unwrap();
    let previous = history["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["configuration"]["enabled"] != false)
        .unwrap();
    let restored=core.call("research.roles.restore",json!({"id":copied["id"],"historyId":previous["id"],"expectedVersion":archived["configVersion"],"expectedFingerprint":archived["configFingerprint"],"confirmed":true})).unwrap()["role"].clone();
    assert_ne!(restored["deleted"], true);
    assert_ne!(restored["enabled"], false);
    assert_eq!(
        core.call(
            "research.roles.run.status",
            json!({"runId":started["runId"]})
        )
        .unwrap()["configSnapshot"],
        started["configSnapshot"]
    );
    let recopy = core
        .call("research.roles.copy", json!({"id":copied["id"]}))
        .unwrap();
    assert_eq!(recopy["role"]["enabled"], true);
}

#[test]
fn four_real_sections_are_required_and_duplicate_or_empty_sections_are_incomplete() {
    let complete="# 调研报告\nActual report\n# 候选文献清单\nActual candidates\n# 汇报推荐\nActual recommendation\n# 主讲框架\nActual framework";
    assert!(workflow::sections_complete(
        &workflow::deliverable_sections(complete)
    ));
    assert!(!workflow::sections_complete(
        &workflow::deliverable_sections(&format!("{complete}\n# 调研报告\nOther report"))
    ));
    assert!(!workflow::sections_complete(
        &workflow::deliverable_sections(
            "# 调研报告\nReport\n# 候选文献清单\n# 汇报推荐\nRecommendation\n# 主讲框架\nFrame"
        )
    ));
    assert!(!workflow::sections_complete(
        &workflow::deliverable_sections("```\n# 调研报告\nFake heading\n```")
    ));
}

#[test]
fn immutable_seven_outputs_reopen_verify_and_refuse_modified_or_reassigned_files() {
    let (directory, core) = core();
    core.put_setting(
        "zoteroUrl",
        &json!(live_inventory(Arc::new(Mutex::new(Vec::new())), Some(23))),
    )
    .unwrap();
    let started=core.call("research.roles.run.start",json!({"roleId":"research-main","runId":"output-contract","overrides":{"maxReadingTasks":0}})).unwrap();
    let args = json!({"runId":started["runId"]});
    let mut run = started;
    run["sources"] = json!([{"status":"ok"}]);
    run["quota"] = json!({"targetsMet":true,"selected":0});
    run["librarySnapshot"] = verified_run()["librarySnapshot"].clone();
    run["review"] = json!({"status":"generating"});
    core.save_role_run(&run).unwrap();
    core.call("research.roles.run.review.finish",json!({"runId":args["runId"],"status":"completed","text":"# 调研报告\n真实形状的隔离报告\n# 候选文献清单\n本次无候选\n# 汇报推荐\n无已核实新候选\n# 主讲框架\n继续核实资料","activity":{"operations":[{"type":"tool-call","label":"fixture actual event shape"}]}})).unwrap();
    let saved = core
        .call("research.roles.run.finish", args.clone())
        .unwrap();
    assert_eq!(saved["outputs"].as_array().unwrap().len(), 7);
    assert_eq!(saved["standardOutputs"]["complete"], true);
    assert_eq!(saved["state"], "completed");
    assert_eq!(saved["outputDirectory"], saved["plannedOutputDirectory"]);
    let read_manifest = || core.call("research.roles.run.output",json!({"runId":args["runId"],"kind":"run-manifest"})).unwrap();
    let manifest_file=read_manifest();
    let manifest:Value=serde_json::from_str(text(&manifest_file,"text")).unwrap();
    assert_eq!(manifest["reportPath"],saved["reportPath"]);
    assert_eq!(manifest["reportPath"],manifest["outputs"][0]["path"]);
    assert_eq!(std::path::Path::new(text(&manifest,"reportPath")).parent().unwrap(),std::path::Path::new(text(&manifest,"outputDirectory")));
    let manifest_bytes=fs::read(text(&manifest_file,"path")).unwrap();
    let first = core
        .call(
            "research.roles.run.output.open",
            json!({"runId":args["runId"],"kind":"report"}),
        )
        .unwrap();
    let bytes = fs::read(text(&first, "path")).unwrap();
    let report_text = String::from_utf8(bytes.clone()).unwrap();
    assert_eq!(report_text.matches("真实形状的隔离报告").count(), 1);
    assert!(report_text.contains("本次未安排全文阅读"));
    assert_eq!(first["verified"], true);
    let again = core
        .call("research.roles.run.finish", args.clone())
        .unwrap();
    assert_ne!(again["outputDirectory"], saved["outputDirectory"]);
    let latest_manifest:Value=serde_json::from_str(text(&read_manifest(),"text")).unwrap();
    assert_eq!(latest_manifest["reportPath"],again["reportPath"]);
    assert_eq!(latest_manifest["reportPath"],latest_manifest["outputs"][0]["path"]);
    assert_ne!(latest_manifest["reportPath"],manifest["reportPath"]);
    assert_eq!(std::path::Path::new(text(&latest_manifest,"reportPath")).parent().unwrap(),std::path::Path::new(text(&latest_manifest,"outputDirectory")));
    assert_eq!(fs::read(text(&manifest_file,"path")).unwrap(),manifest_bytes);
    assert_eq!(fs::read(text(&first, "path")).unwrap(), bytes);
    assert_eq!(
        again["outputHistory"][0]["directory"],
        saved["outputDirectory"]
    );
    assert!(core
        .call(
            "research.roles.run.output.open",
            json!({"runId":args["runId"],"kind":"../report"})
        )
        .is_err());
    drop(core);
    let reopened = Core::open(directory.path()).unwrap();
    assert_eq!(
        reopened
            .call(
                "research.roles.run.output",
                json!({"runId":args["runId"],"kind":"report"})
            )
            .unwrap()["verified"],
        true
    );
    let latest = reopened
        .call(
            "research.roles.run.output",
            json!({"runId":args["runId"],"kind":"report"}),
        )
        .unwrap();
    fs::write(text(&latest, "path"), "tampered").unwrap();
    assert!(reopened
        .call(
            "research.roles.run.output",
            json!({"runId":args["runId"],"kind":"report"})
        )
        .unwrap_err()
        .contains("发生变化"));
}

#[test]
fn model_missing_section_or_recommendation_of_existing_paper_saves_partial_without_claiming_complete(
) {
    let (_directory, core) = core();
    let started = core
        .call(
            "research.roles.run.start",
            json!({"roleId":"research-main","overrides":{"maxReadingTasks":0}}),
        )
        .unwrap();
    let args = json!({"runId":started["runId"]});
    let mut run = started;
    run["review"] = json!({"status":"generating"});
    run["items"] = json!([paper()]);
    run["quota"] = json!({"selected":0,"targetsMet":true});
    run["sources"] = json!([{"status":"ok"}]);
    run["librarySnapshot"] = verified_run()["librarySnapshot"].clone();
    core.save_role_run(&run).unwrap();
    core.call("research.roles.run.review.finish",json!({"runId":args["runId"],"status":"completed","text":"# 调研报告\nfixture partial report\n# 候选文献清单\nfixture candidate\n# 汇报推荐\nSynthetic research methodology and measurement validity"})).unwrap();
    let saved = core
        .call("research.roles.run.finish", args.clone())
        .unwrap();
    assert_eq!(saved["state"], "partial");
    assert_eq!(saved["standardOutputs"]["complete"], false);
    assert_eq!(saved["outputs"].as_array().unwrap().len(), 7);
    assert!(!saved["review"]["recommendationPolicyErrors"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        core.call("research.roles.run.directory.open", args)
            .unwrap()["verified"],
        true
    );
}
