use super::*;

#[test]
fn project_056_answer_note_create_only_preserves_concurrent_manual_content() {
    let (temp, core) = core();
    let args = json!({"id":"answer-056-stable","title":"Synthetic answer","content":"Read receipt A", "createOnly":true});
    let saved = core.call("notes.save", args.clone()).unwrap();
    core.call("notes.save",json!({"id":"answer-056-stable","title":"Human title","content":"Human correction", "expectedUpdatedAt":saved["note"]["updatedAt"]})).unwrap();
    assert!(core.call("notes.save", args).unwrap_err().contains("未覆盖"));
    let notes = core.call("notes.list",json!({})).unwrap();
    let note = notes["items"].as_array().unwrap().iter().find(|n|n["id"]=="answer-056-stable").unwrap();
    assert_eq!(note["content"],"Human correction");assert_eq!(note["title"],"Human title");
    drop(core);let reopened=Core::open(temp.path()).unwrap();let notes=reopened.call("notes.list",json!({})).unwrap();
    assert!(notes["items"].as_array().unwrap().iter().any(|n|n["id"]=="answer-056-stable"&&n["content"]=="Human correction"));
    drop(reopened);
}

#[test]
fn project_056_selected_a_refuses_same_named_b_without_borrowed_evidence() {
    let (temp, core) = core();let project=saved_project(&core,json!({}));let mut files=Vec::new();
    for (name,body) in [("A","A_ONLY\nvariance = latent + noise\n"),("B","B_EXCLUDED\nvariance = latent\n")] {
        let folder=temp.path().join(name);fs::create_dir(&folder).unwrap();fs::write(folder.join("train.py"),body).unwrap();files.push(import(&core,&project,&folder));
    }
    let bundle=catalog(&core,&project,json!({"scope":{"kind":"project","projectId":project["id"],"mode":"selected","selected":{"fileIds":[files[0]["id"]]}}}));
    assert_eq!(bundle["items"],json!([]));assert!(!bundle.to_string().contains("B_EXCLUDED"));
    let run=begin(&core,&project,&bundle,"056-selected-a");
    let a=call(&core,&run,"read-a","business.project.open",json!({"projectId":project["id"],"fileId":files[0]["id"],"relativePath":"train.py","lineStart":1,"lineEnd":2}));
    assert_eq!(a["state"],"completed");assert!(a.to_string().contains("A_ONLY"));
    let b=call(&core,&run,"read-b","business.project.open",json!({"projectId":project["id"],"fileId":files[1]["id"],"relativePath":"train.py","lineStart":1,"lineEnd":2}));
    assert_eq!(b["state"],"failed");assert!(b["result"].is_null());assert!(!b.to_string().contains("A_ONLY"));assert!(!b.to_string().contains("B_EXCLUDED"));
    let saved=core.call("model.runs.get",json!({"id":run["id"],"workspaceId":run["workspaceId"]})).unwrap();
    assert_eq!(saved["run"]["toolTrace"].as_array().unwrap().iter().filter(|t|t["state"]=="completed").count(),1);
    assert_eq!(verify_reads(&core,&run,&project).unwrap()["verifiedContexts"],1);
}

#[test]
#[ignore = "explicit isolated 056 old-protocol peer acceptance"]
fn project_056_old_peer_real_core_reads_pages_same_name_code_catalog31_and_budget12() {
    use std::sync::{Arc, mpsc};
    let requested = std::path::PathBuf::from(std::env::var("RWB_056_VAULT").expect("isolated vault"));
    println!("056 synthetic vault preflight: {requested:?}");
    let prepared_vault = requested.canonicalize().expect("existing isolated synthetic vault");
    let vault = prepared_vault.join(std::env::var("RWB_056_ATTEMPT").expect("new probe label"));fs::create_dir(&vault).unwrap();
    let root = vault.join("library"); fs::create_dir(&root).unwrap();
    let core = Arc::new(Core::open(&root).unwrap());
    let empty = vault.join("empty-source");fs::create_dir(&empty).unwrap();
    for (key,value) in [("zoteroProfileDiscovery",json!(false)),("zoteroDataDir",json!(empty)),("mineruRoot",json!(empty)),("zoteroUrl",json!("http://127.0.0.1:9"))] {core.call("settings.set",json!({"key":key,"value":value})).unwrap();}
    let workspace = crate::workspace_id(&root);
    let mut papers = Vec::new();
    for name in ["A", "B"] {
        let path = prepared_vault.join(format!("Synthetic-{name}.pdf"));
        assert!(path.is_file(), "parent prepared a real synthetic PDF: {path:?}");
        let paper = core.save_paper(json!({"id":format!("local-pdf-056-{name}"),"title":format!("Synthetic paper {name}"),"source":"local-pdf","pdfPath":path})).unwrap();
        let loaded = core.call("reader.load", json!({"paperId":paper["id"],"attachmentKey":"local"})).unwrap();
        let body = if name == "A" { "Synthetic A formula (5): prediction variance includes observation noise A_NOISE." } else { "Synthetic B formula (5): prediction variance excludes observation noise B_LATENT." };
        core.call("fulltext.index.pages",json!({"paperId":paper["id"],"attachmentKey":"local","sha256":loaded["sha256"],"pageCount":2,"pages":[{"page":1,"text":"Synthetic introduction."},{"page":2,"text":body}]})).unwrap();
        papers.push(paper);
    }
    let project = saved_project(&core,json!({"paperIds":papers.iter().map(|p|p["id"].clone()).collect::<Vec<_>>()}));
    let mut files = Vec::new();
    for (name, body) in [("A_repo","# A_NOISE\nvariance = latent + noise\n# formula (5)\n"),("B_repo","# B_LATENT\nvariance = latent\n# formula (5)\n")] {
        let folder = vault.join(name);fs::create_dir(&folder).unwrap();fs::write(folder.join("train.py"),body).unwrap();files.push(import(&core,&project,&folder));
    }
    let missing = vault.join("B_missing");fs::create_dir(&missing).unwrap();fs::write(missing.join("README.md"),"Synthetic B implementation is missing.").unwrap();let missing_file=import(&core,&project,&missing);
    let mut notes = Vec::new();for index in 0..35 {notes.push(note(&core,&format!("Synthetic catalog {index:02}"),&format!("Synthetic note body {index:02}."))["id"].clone());}
    let current=core.call("projects.get",json!({"id":project["id"]})).unwrap();
    let project=core.call("projects.save",json!({"id":project["id"],"expectedUpdatedAt":current["project"]["updatedAt"],"noteIds":notes})).unwrap();
    let read = |tool: &str,args:Value|json!({"toolId":tool,"arguments":args});
    let complete = vec![read("business.project.open",json!({"projectId":project["id"],"paperId":papers[0]["id"],"page":2})),read("business.project.open",json!({"projectId":project["id"],"fileId":files[0]["id"],"relativePath":"train.py","lineStart":1,"lineEnd":3})),read("business.project.open",json!({"projectId":project["id"],"paperId":papers[1]["id"],"page":2})),read("business.project.open",json!({"projectId":project["id"],"fileId":files[1]["id"],"relativePath":"train.py","lineStart":1,"lineEnd":3}))];
    let mut absent=complete[..3].to_vec();absent.push(read("business.project.open",json!({"projectId":project["id"],"fileId":missing_file["id"],"relativePath":"train.py","lineStart":1,"lineEnd":3})));
    let page31=vec![read("business.project.catalog",json!({"projectId":project["id"],"offset":30,"limit":1})),read("business.project.open",json!({"projectId":project["id"],"noteId":"$catalog-id"}))];
    let budget:Vec<_>=notes.iter().take(13).map(|id|read("business.project.open",json!({"projectId":project["id"],"noteId":id}))).collect();
    let plan=json!({"complete":{"calls":complete,"answer":"Synthetic A includes observation noise [P1] [P2]; B excludes it [P3] [P4]."},"missing":{"calls":absent,"answer":"Synthetic A [P1] [P2] and B paper [P3]; B train.py is missing, no borrowed implementation."},"catalog31":{"calls":page31,"answer":"Read the exact ID returned at offset 30 [P1]."},"budget12":{"calls":budget,"answer":"Twelve source reads retained; the thirteenth exceeds the explicit budget. Coverage is incomplete."}});
    fs::write(std::env::var("RWB_056_PLAN").unwrap(),plan.to_string()).unwrap();
    let callback_core=core.clone();let (tx,rx)=mpsc::channel();
    let runtime=research_agent::AgentRuntime::new(core.paths().vault_dir,Arc::new(move|event|{let _=tx.send(event);}))
        .with_connection_service(Arc::new(Default::default()),workspace.clone()).with_business_tools(Arc::new(move|op,args|callback_core.call(op,args)));
    runtime.call("agent.connect",json!({"command":std::env::var("RWB_056_PEER_EXE").unwrap(),"mode":"existing-cli","acceptProviderCosts":true})).unwrap();
    let mut saved_runs=Vec::new();
    let scenarios = std::env::var("RWB_056_SCENARIOS").unwrap_or_else(|_|"complete,missing,catalog31,budget12".into());
    for scenario in scenarios.split(',') {
        let question="这两篇怎样计算预测方差？请分别定位公式与实现，并说明是否包含观测噪声";
        let bundle=catalog(&core,&project,json!({"question":question}));assert_eq!(bundle["sources"].as_array().unwrap().len(),30);assert_eq!(bundle["items"],json!([]));
        let compact:Vec<_>=bundle["sources"].as_array().unwrap().iter().map(|source|json!({"id":source["id"],"type":source["sourceKind"],"title":source["title"]})).collect();
        let prompt=format!("[P056-{scenario}] {question}\nCatalog only: {}",json!(compact));assert!(!prompt.contains("A_NOISE"));assert!(!prompt.contains("B_LATENT"));
        let origin=json!({"module":"projects","objectId":project["id"],"projectId":project["id"]});
        let run=core.call("model.runs.begin",json!({"id":format!("project-056-{scenario}"),"workspaceId":workspace,"origin":origin,"purpose":"Synthetic 056 read-only comparison","request":{"prompt":prompt,"route":{"kind":"agent"},"context":bundle,"contextQuestion":question,"businessTools":{"formatVersion":1,"workspaceId":workspace,"origin":origin,"projectId":project["id"],"projectScope":bundle["projectSelection"],"paperIds":bundle["projectSelection"]["selected"]["paperIds"],"toolIds":["business.project.catalog","business.project.search","business.project.open"],"allowNetwork":false,"maxCalls":12}}})).unwrap()["run"].clone();
        runtime.call("agent.new",json!({"businessTools":{"workspaceId":workspace,"runId":run["id"]}})).unwrap();
        runtime.call("agent.send",json!({"text":prompt})).unwrap();
        let mut answer=String::new();let mut completed=false;
        for _ in 0..100 {let event=rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();if event["kind"]=="delta"{answer.push_str(text(&event,"delta"));}if event["kind"]=="completed"{completed=true;break;}}
        assert!(completed);assert!(!answer.is_empty());
        let current=core.call("model.runs.get",json!({"id":run["id"],"workspaceId":workspace})).unwrap()["run"].clone();let trace=current["toolTrace"].as_array().unwrap();
        match scenario {
            "complete"=>{assert_eq!(trace.len(),4);assert!(trace.iter().all(|r|r["state"]=="completed"));assert!(text(&trace[1]["result"]["items"][0],"quote").contains("A_NOISE"));assert!(text(&trace[3]["result"]["items"][0],"quote").contains("B_LATENT"));assert_eq!(trace[1]["result"]["items"][0]["locator"]["fileId"],files[0]["id"]);assert_eq!(trace[3]["result"]["items"][0]["locator"]["fileId"],files[1]["id"]);},
            "missing"=>{assert_eq!(trace.len(),4);assert_eq!(trace[3]["state"],"failed");assert!(!trace[3].to_string().contains("A_NOISE"));},
            "catalog31"=>{assert_eq!(trace[0]["result"]["offset"],30);assert_eq!(trace[0]["result"]["items"],json!([]));assert_eq!(trace[1]["arguments"]["noteId"],trace[0]["result"]["sources"][0]["id"]);assert_eq!(trace[1]["state"],"completed");},
            "budget12"=>{assert_eq!(trace.len(),12);assert_eq!(current["toolClaims"].as_array().unwrap().len(),12);},_=>unreachable!(),
        }
        let finished=core.call("model.runs.finish",json!({"workspaceId":workspace,"id":run["id"],"expectedRevision":current["revision"],"state":"completed","inferenceStarted":false,"result":{"text":answer,"toolMode":"native","toolTrace":trace}})).unwrap();
        saved_runs.push(finished["run"].clone());
    }
    runtime.call("agent.disconnect",json!({})).unwrap();drop(runtime);drop(core);
    let reopened=Core::open(&root).unwrap();for run in &saved_runs{let actual=reopened.call("model.runs.get",json!({"workspaceId":workspace,"id":run["id"]})).unwrap();assert_eq!(actual["run"]["result"],run["result"]);assert_eq!(actual["run"]["toolTrace"],run["toolTrace"]);}
    let receipt=json!({"status":"passed","evidenceKind":"real AgentRuntime old App Server stdio peer plus real Core; synthetic-only, not desktop or model comprehension","vault":root,"workspaceId":workspace,"project":project,"papers":papers,"files":files,"runs":saved_runs,"scenarios":scenarios,"correctSources":4,"wrongBindings":0,"missingCodeSources":if scenarios.contains("missing"){1}else{0},"catalogOffset":if scenarios.contains("catalog31"){json!(30)}else{Value::Null},"budgetAccepted":if scenarios.contains("budget12"){json!(12)}else{Value::Null},"budgetAttempted":if scenarios.contains("budget12"){json!(13)}else{Value::Null},"modelRequests":0});
    fs::write(std::path::PathBuf::from(std::env::var("RWB_056_OUT").unwrap()).join("receipt.json"),serde_json::to_string_pretty(&receipt).unwrap()).unwrap();
}

fn core() -> (tempfile::TempDir, Core) {
    let (temp, core) = crate::test_support::core();
    core.db.lock().unwrap().execute_batch(SCHEMA).unwrap();
    (temp, core)
}
fn note(core: &Core, title: &str, content: &str) -> Value {
    core.call("notes.save", json!({"title":title,"content":content}))
        .unwrap()["note"]
        .clone()
}
fn saved_project(core: &Core, members: Value) -> Value {
    let mut request = json!({"name":"Isolated progressive fixture","question":"Weight sampling"});
    for key in ["paperIds", "noteIds", "sessionIds"] {
        if let Some(ids) = members.get(key) {
            request[key] = ids.clone();
        }
    }
    core.call("projects.save", request).unwrap()
}
fn catalog(core: &Core, project: &Value, extra: Value) -> Value {
    let mut args = json!({"projectId":project["id"],"question":"Explain weight sampling","scope":{"kind":"project","projectId":project["id"],"mode":"auto"}});
    for (key, value) in extra.as_object().into_iter().flatten() {
        args[key] = value.clone();
    }
    core.context_project_catalog(&args).unwrap()
}
fn begin(core: &Core, project: &Value, bundle: &Value, id: &str) -> Value {
    let workspace = crate::workspace_id(&core.root);
    let origin = json!({"module":"projects","objectId":project["id"],"projectId":project["id"]});
    let paper_ids = bundle["projectSelection"]["selected"]["paperIds"].as_array().cloned().unwrap_or_default();
    core.call("model.runs.begin",json!({"id":id,"workspaceId":workspace,"origin":origin,"purpose":"Progressive read fixture; no provider/model/network", "request":{"prompt":"Read only what is required","route":{"kind":"agent"},"context":bundle,"contextQuestion":bundle["question"],"businessTools":{"formatVersion":1,"workspaceId":workspace,"origin":origin,"projectId":project["id"],"projectScope":bundle["projectSelection"],"paperIds":paper_ids,"toolIds":["business.project.catalog","business.project.search","business.project.open"],"allowNetwork":false,"maxCalls":12}}})).unwrap()["run"].clone()
}
fn call(core: &Core, run: &Value, id: &str, tool: &str, args: Value) -> Value {
    core.call("business.tools.call",json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":id,"toolId":tool,"arguments":args})).unwrap()
}
fn verify_reads(core: &Core, run: &Value, project: &Value) -> CoreResult<Value> {
    core.call("business.tools.project.verify", json!({"workspaceId":run["workspaceId"],"runId":run["id"],"projectId":project["id"]}))
}
fn import(core: &Core, project: &Value, path: &Path) -> Value {
    let preview = core
        .project_import_preview(&json!({"projectId":project["id"],"path":path}))
        .unwrap()["preview"]
        .clone();
    core.project_import_confirm(&json!({"preview":preview,"confirmed":true}))
        .unwrap()["file"]
        .clone()
}
fn indexed_paper(core: &Core, temp: &Path) -> Value {
    let pdf = temp.join("isolated.pdf");
    fs::write(
        &pdf,
        crate::attachment_tests::pdf("Synthetic source weight sampling", 2),
    )
    .unwrap();
    let paper=core.save_paper(json!({"id":"local-pdf-progressive","title":"Second Bayesian paper","source":"local-pdf","pdfPath":pdf})).unwrap();
    let loaded = core
        .call(
            "reader.load",
            json!({"paperId":paper["id"],"attachmentKey":"local"}),
        )
        .unwrap();
    core.call("fulltext.index.pages",json!({"paperId":paper["id"],"attachmentKey":"local","sha256":loaded["sha256"],"pageCount":2,"pages":[{"page":1,"text":"Introduction and problem statement."},{"page":2,"text":"Bayes by Backprop weight sampling uses w = mu + sigma * epsilon, with standard normal epsilon. Reparameterization samples stochastic weights."}]})).unwrap();
    paper
}

#[test]
fn progressive_catalog_never_contains_bodies_and_searches_beyond_first_page() {
    let (_temp, core) = core();
    let notes: Vec<_> = (0..35)
        .map(|index| {
            note(
                &core,
                &format!("Research note {index:02}"),
                &format!("PRIVATE_BODY_{index} weight sampling"),
            )
        })
        .collect();
    let project = saved_project(
        &core,
        json!({"noteIds":notes.iter().map(|note|note["id"].clone()).collect::<Vec<_>>()}),
    );
    let first = catalog(&core, &project, json!({}));
    assert_eq!(first["items"], json!([]));
    assert_eq!(first["sources"].as_array().unwrap().len(), 30);
    assert_eq!(first["catalog"]["nextOffset"], 30);
    assert!(!first.to_string().contains("PRIVATE_BODY_"));
    assert!(!first.to_string().contains("relativeRoot"));
    assert!(!first.to_string().contains("manifest"));
    assert_eq!(
        first["projectSelection"]["selected"]["noteIds"]
            .as_array()
            .unwrap()
            .len(),
        35
    );
    let later = catalog(&core, &project, json!({"query":"note 34"}));
    assert!(later["sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|source| source["title"] == "Research note 34"));
    assert_eq!(
        core.context_project_verify(&json!({"bundle":first,"question":first["question"]}))
            .unwrap()["verifiedItems"],
        0
    );
}

#[test]
fn progressive_catalog_rejects_forged_bodies_scope_and_changed_note_content() {
    let (_temp, core) = core();
    let note = note(&core, "Weights", "Original private evidence");
    let project = saved_project(&core, json!({"noteIds":[note["id"]]}));
    let bundle = catalog(&core, &project, json!({}));
    let mut altered = bundle.clone();
    altered["items"] = json!([{"quote":"fake"}]);
    altered["snapshot"]
        .as_object_mut()
        .unwrap()
        .remove("bundleFingerprint");
    altered["snapshot"]["bundleFingerprint"] = json!(fingerprint(&altered));
    assert!(core
        .context_project_verify(&json!({"bundle":altered,"question":bundle["question"]}))
        .is_err());
    assert!(core
        .context_project_verify(&json!({"bundle":bundle,"question":"Different question"}))
        .is_err());
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE notes SET content='Changed without timestamp' WHERE id=?1",
            [text(&note, "id")],
        )
        .unwrap();
    assert!(core
        .context_project_verify(&json!({"bundle":bundle,"question":bundle["question"]}))
        .unwrap_err()
        .contains("版本已变化"));
}

#[test]
fn progressive_current_discussion_and_automatic_note_are_excluded_without_weakening_selected_reads()
{
    let (_temp, core) = core();
    let own = note(&core, "Current discussion", "Mutable discussion projection");
    let other = note(
        &core,
        "Research evidence",
        "Stable weight sampling evidence",
    );
    let session = json!({"id":"current-discussion","title":"Current test discussion","noteId":own["id"],"messages":[{"role":"user","content":"Earlier private chat"}]});
    core.db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO agent_sessions VALUES(?1,?2,'original')",
            params![session["id"].as_str().unwrap(), session.to_string()],
        )
        .unwrap();
    let project = saved_project(
        &core,
        json!({"noteIds":[own["id"],other["id"]],"sessionIds":[session["id"]]}),
    );
    let bundle = catalog(&core, &project, json!({"currentSessionId":session["id"]}));
    assert_eq!(bundle["readingExclusions"]["noteId"], own["id"]);
    assert!(!bundle["projectSelection"]["selected"]["noteIds"]
        .as_array()
        .unwrap()
        .contains(&own["id"]));
    assert_eq!(
        bundle["projectSelection"]["selected"]["sessionIds"],
        json!([])
    );
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE notes SET content='New generated discussion body' WHERE id=?1",
            [text(&own, "id")],
        )
        .unwrap();
    let mut appended = session.clone();
    appended["messages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"user","content":"New short question"}));
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET data=?1 WHERE id=?2",
            params![appended.to_string(), text(&session, "id")],
        )
        .unwrap();
    assert_eq!(
        core.context_project_verify(&json!({"bundle":bundle,"question":bundle["question"]}))
            .unwrap()["valid"],
        true
    );
    let selected = catalog(
        &core,
        &project,
        json!({"currentSessionId":session["id"],"scope":{"kind":"project","projectId":project["id"],"mode":"selected","selected":{"noteIds":[own["id"]]}}}),
    );
    assert!(selected["projectSelection"]["selected"]["noteIds"]
        .as_array()
        .unwrap()
        .contains(&own["id"]));
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE notes SET content='Replaced selected evidence' WHERE id=?1",
            [text(&own, "id")],
        )
        .unwrap();
    assert!(core
        .context_project_verify(&json!({"bundle":selected,"question":selected["question"]}))
        .is_err());
}

#[test]
fn progressive_model_reads_real_paper_pages_code_lines_and_unique_references_then_deduplicates() {
    let (temp, core) = core();
    let paper = indexed_paper(&core, temp.path());
    let project = saved_project(&core, json!({"paperIds":[paper["id"]]}));
    let folder = temp.path().join("BCNN_UQ_materials");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("bnn.py"),"import torch\n# Bayes by Backprop weight sampling\nepsilon = torch.randn_like(mu)\nsigma = torch.log1p(torch.exp(rho))\nweight = mu + sigma * epsilon\n").unwrap();
    let file = import(&core, &project, &folder);
    let bundle = catalog(&core, &project, json!({}));
    assert!(!bundle.to_string().contains("randn_like"));
    let run = begin(&core, &project, &bundle, "progressive-original-read");
    let first = call(
        &core,
        &run,
        "paper-page",
        "business.project.open",
        json!({"projectId":project["id"],"paperId":paper["id"],"page":2}),
    );
    assert_eq!(first["state"], "completed", "{first}");
    let item = &first["result"]["items"][0];
    assert_eq!(item["reference"], "P1");
    assert_eq!(item["page"], 2);
    assert_eq!(item["pageLinkable"], true);
    assert!(text(item, "quote").contains("sigma * epsilon"));
    let second = call(
        &core,
        &run,
        "code-lines",
        "business.project.open",
        json!({"projectId":project["id"],"fileId":file["id"],"relativePath":"bnn.py","lineStart":3,"lineEnd":5}),
    );
    assert_eq!(second["state"], "completed", "{second}");
    let code = &second["result"]["items"][0];
    assert_eq!(code["reference"], "P2");
    assert_eq!(code["locator"]["relativePath"], "bnn.py");
    assert_eq!(code["locator"]["lineStart"], 3);
    assert!(text(code, "quote").contains("weight = mu"));
    assert!(code["page"].is_null());
    let repeated = call(
        &core,
        &run,
        "code-repeat",
        "business.project.open",
        json!({"projectId":project["id"],"fileId":file["id"],"relativePath":"bnn.py","lineStart":3,"lineEnd":5}),
    );
    assert_eq!(repeated["state"], "completed", "{repeated}");
    assert_eq!(repeated["result"]["characters"], 0);
    assert_eq!(repeated["result"]["reusedReferences"], json!(["P2"]));
    let search = call(
        &core,
        &run,
        "search-posterior",
        "business.project.search",
        json!({"projectId":project["id"],"query":"weight sampling"}),
    );
    assert_eq!(search["state"], "completed", "{search}");
    assert!(search["result"]["characters"].as_u64().unwrap() <= 4000);
    assert!(search["result"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["reference"] != "P1" && item["reference"] != "P2"));
    assert_eq!(core.context_project_verify(&json!({"bundle":second["result"]["context"],"question":second["result"]["context"]["question"]})).unwrap()["valid"],true);
}

#[test]
fn progressive_tools_reject_foreign_ids_traversal_unknown_pages_and_changed_managed_bytes() {
    let (temp, core) = core();
    let paper = indexed_paper(&core, temp.path());
    let project = saved_project(&core, json!({"paperIds":[paper["id"]]}));
    let foreign = note(&core, "Foreign", "Never read this evidence");
    let other = saved_project(&core, json!({"noteIds":[foreign["id"]]}));
    let path = temp.path().join("code.py");
    fs::write(&path, "weight = mu + sigma * epsilon\n").unwrap();
    let file = import(&core, &project, &path);
    let bundle = catalog(&core, &project, json!({}));
    let run = begin(&core, &project, &bundle, "progressive-isolation");
    for (id, args) in [
        (
            "foreign-note",
            json!({"projectId":project["id"],"noteId":foreign["id"]}),
        ),
        (
            "foreign-project",
            json!({"projectId":other["id"],"noteId":foreign["id"]}),
        ),
        (
            "bad-path",
            json!({"projectId":project["id"],"fileId":file["id"],"relativePath":"../secret.txt"}),
        ),
        (
            "unknown-page",
            json!({"projectId":project["id"],"paperId":paper["id"],"page":99}),
        ),
    ] {
        assert_eq!(
            call(&core, &run, id, "business.project.open", args)["state"],
            "failed",
            "{id}"
        );
    }
    let root = core.paths.vault_dir.join(text(&file, "relativeRoot"));
    fs::write(root.join("code.py"), "Replaced managed bytes").unwrap();
    assert_eq!(
        call(
            &core,
            &run,
            "changed-bytes",
            "business.project.open",
            json!({"projectId":project["id"],"fileId":file["id"],"relativePath":"code.py"})
        )["state"],
        "failed"
    );
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "weight = mu + sigma * epsilon\n"
    );
}

#[test]
fn progressive_reads_cap_each_round_and_cumulative_content_with_overlap_deduplication() {
    let (temp, core) = core();
    let project = saved_project(&core, json!({}));
    let path = temp.path().join("many.py");
    let content = (0..12)
        .map(|index| format!("{index}: {}\n", "weight sampling ".repeat(250)))
        .collect::<String>();
    fs::write(&path, &content).unwrap();
    let file = import(&core, &project, &path);
    let bundle = catalog(&core, &project, json!({}));
    let run = begin(&core, &project, &bundle, "progressive-budget");
    for index in 0..6 {
        let receipt = call(
            &core,
            &run,
            &format!("read-{index}"),
            "business.project.open",
            json!({"projectId":project["id"],"fileId":file["id"],"relativePath":"many.py","lineStart":index+1,"lineEnd":index+1,"maxCharacters":6000}),
        );
        assert_eq!(receipt["state"], "completed", "{receipt}");
        assert!(receipt["result"]["characters"].as_u64().unwrap() <= 6000);
        assert!(receipt["result"]["budget"]["used"].as_u64().unwrap() <= 24_000);
    }
    let repeat = call(
        &core,
        &run,
        "repeat-wide",
        "business.project.open",
        json!({"projectId":project["id"],"fileId":file["id"],"relativePath":"many.py","lineStart":1,"lineEnd":2}),
    );
    assert_eq!(repeat["state"], "completed", "{repeat}");
    assert_eq!(repeat["result"]["characters"], 0);
    assert!(!repeat["result"]["reusedReferences"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn progressive_project_fields_are_frozen_without_body_disclosure_or_selected_expansion() {
    let (_temp, core) = core();
    let project = core.call("projects.save", json!({"name":"Field fixture","question":"PRIVATE_PROJECT_GOAL","description":"PRIVATE_PROJECT_DESCRIPTION","conclusions":"PRIVATE_PROJECT_CONCLUSION"})).unwrap();
    for mode in ["auto", "all"] {
        let bundle = catalog(&core, &project, json!({"scope":{"kind":"project","projectId":project["id"],"mode":mode}}));
        assert_eq!(bundle["projectSelection"]["mode"], "selected");
        assert_eq!(bundle["projectSelection"]["selected"]["projectFieldIds"], json!(["question","description","conclusions"]));
        assert!(!bundle.to_string().contains("PRIVATE_PROJECT_"));
        let run = begin(&core, &project, &bundle, &format!("progressive-fields-{mode}"));
        for (index, field) in ["question", "description", "conclusions"].iter().enumerate() {
            let entry = bundle["sources"].as_array().unwrap().iter().find(|source|source["field"]==*field).unwrap();
            let read = call(&core, &run, &format!("field-{index}"), "business.project.open", json!({"projectId":project["id"],"sourceKey":entry["sourceKey"]}));
            assert_eq!(read["state"], "completed", "{read}");
            assert_eq!(read["result"]["items"][0]["quote"], project[*field]);
        }
        assert_eq!(verify_reads(&core, &run, &project).unwrap()["verifiedReadReceipts"], 3);
    }
    let selected = catalog(&core, &project, json!({"scope":{"kind":"project","projectId":project["id"],"mode":"selected","selected":{}}}));
    assert_eq!(selected["sources"], json!([]));
    let run = begin(&core, &project, &selected, "progressive-fields-selected");
    let search = call(&core, &run, "no-fields", "business.project.search", json!({"projectId":project["id"],"query":"PRIVATE_PROJECT"}));
    assert_eq!(search["result"]["items"], json!([]));
    let one = catalog(&core, &project, json!({"scope":{"kind":"project","projectId":project["id"],"mode":"selected","selected":{"projectFieldIds":["description"]}}}));
    assert_eq!(one["sources"].as_array().unwrap().len(), 1);
    assert_eq!(one["sources"][0]["field"], "description");
    assert!(core.context_project_catalog(&json!({"question":"Fields?","scope":{"kind":"project","projectId":project["id"],"mode":"selected","selected":{"projectFieldIds":["workingDirectory"]}}})).is_err());
    let empty = saved_project(&core, json!({}));
    assert!(core.context_project_catalog(&json!({"question":"Fields?","scope":{"kind":"project","projectId":empty["id"],"mode":"selected","selected":{"projectFieldIds":["conclusions"]}}})).is_err());
}

#[test]
fn progressive_completion_rechecks_read_pdf_bytes_after_the_last_read() {
    let (temp, core) = core();
    let paper = indexed_paper(&core, temp.path());
    let project = saved_project(&core, json!({"paperIds":[paper["id"]]}));
    let bundle = catalog(&core, &project, json!({}));
    let run = begin(&core, &project, &bundle, "progressive-final-pdf");
    let read = call(&core, &run, "pdf-page", "business.project.open", json!({"projectId":project["id"],"paperId":paper["id"],"page":2}));
    assert_eq!(read["state"], "completed", "{read}");
    assert_eq!(verify_reads(&core, &run, &project).unwrap()["verifiedContexts"], 1);
    fs::write(temp.path().join("isolated.pdf"), crate::attachment_tests::pdf("Replacement source bytes", 2)).unwrap();
    assert!(core.context_project_verify(&json!({"bundle":bundle,"question":bundle["question"]})).is_ok());
    assert!(verify_reads(&core, &run, &project).is_err());
}

#[test]
fn progressive_completion_rechecks_managed_code_after_the_last_read_and_search_query() {
    let (temp, core) = core();
    let project = saved_project(&core, json!({}));
    let path = temp.path().join("weights.py");
    fs::write(&path, "weight = mu + sigma * epsilon\n").unwrap();
    let file = import(&core, &project, &path);
    let bundle = catalog(&core, &project, json!({}));
    let run = begin(&core, &project, &bundle, "progressive-final-code");
    let read = call(&core, &run, "search-code", "business.project.search", json!({"projectId":project["id"],"query":"epsilon"}));
    assert_eq!(read["state"], "completed", "{read}");
    assert_ne!(read["result"]["context"]["question"], bundle["question"]);
    assert!(!read["result"]["items"].as_array().unwrap().is_empty());
    assert_eq!(verify_reads(&core, &run, &project).unwrap()["verifiedContexts"], 1);
    fs::write(core.paths.vault_dir.join(text(&file,"relativeRoot")).join("weights.py"), "changed = True\n").unwrap();
    assert!(core.context_project_verify(&json!({"bundle":bundle,"question":bundle["question"]})).is_ok());
    assert!(verify_reads(&core, &run, &project).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "weight = mu + sigma * epsilon\n");
}

#[test]
fn progressive_completion_uses_persisted_signed_receipts_and_rejects_foreign_bindings() {
    let (_temp, core) = core();
    let note = note(&core, "Weight evidence", "weight sampling evidence");
    let project = saved_project(&core, json!({"noteIds":[note["id"]]}));
    let other = saved_project(&core, json!({}));
    let bundle = catalog(&core, &project, json!({}));
    let run = begin(&core, &project, &bundle, "progressive-final-binding");
    let directory = call(&core, &run, "directory", "business.project.catalog", json!({"projectId":project["id"]}));
    assert_eq!(directory["state"], "completed");
    let failed = call(&core, &run, "foreign", "business.project.open", json!({"projectId":other["id"],"noteId":note["id"]}));
    assert_eq!(failed["state"], "failed");
    assert_eq!(verify_reads(&core, &run, &project).unwrap()["verifiedReadReceipts"], 0);
    assert!(verify_reads(&core, &run, &other).is_err());
    assert!(core.call("business.tools.project.verify", json!({"workspaceId":"foreign","runId":run["id"],"projectId":project["id"]})).is_err());
    assert!(core.call("business.tools.project.verify", json!({"workspaceId":run["workspaceId"],"runId":"missing-run","projectId":project["id"]})).is_err());
    let read = call(&core, &run, "read-note", "business.project.open", json!({"projectId":project["id"],"noteId":note["id"]}));
    assert_eq!(read["state"], "completed");
    assert_eq!(verify_reads(&core, &run, &project).unwrap()["verifiedReadReceipts"], 1);
    let db = core.db.lock().unwrap();
    let raw: String = db.query_row("SELECT data FROM model_runs WHERE id=?1", [text(&run,"id")], |row|row.get(0)).unwrap();
    let mut persisted: Value = serde_json::from_str(&raw).unwrap();
    persisted["toolTrace"][2]["result"]["items"][0]["quote"] = json!("Forged model projection");
    db.execute("UPDATE model_runs SET data=?1 WHERE id=?2", params![persisted.to_string(),text(&run,"id")]).unwrap();
    drop(db);
    assert!(verify_reads(&core, &run, &project).unwrap_err().contains("指纹"));
}

#[test]
fn progressive_open_rejects_two_hundred_and_one_inclusive_lines() {
    let (temp, core) = core();
    let project = saved_project(&core, json!({}));
    let path = temp.path().join("lines.py");
    fs::write(&path, (0..201).map(|line|format!("{line}\n")).collect::<String>()).unwrap();
    let file = import(&core, &project, &path);
    let bundle = catalog(&core, &project, json!({}));
    let run = begin(&core, &project, &bundle, "progressive-line-budget");
    assert_eq!(call(&core, &run, "two-hundred", "business.project.open", json!({"projectId":project["id"],"fileId":file["id"],"relativePath":"lines.py","lineStart":1,"lineEnd":200}))["state"], "completed");
    assert_eq!(call(&core, &run, "too-many", "business.project.open", json!({"projectId":project["id"],"fileId":file["id"],"relativePath":"lines.py","lineStart":1,"lineEnd":201}))["state"], "failed");
}

// Isolated payload measurements; production implementation unchanged.
include!("core_payload_probe_v002.rs");

// Focused selected-scope regression for the positive-only search filter.
include!("positive_filter_regression.rs");
