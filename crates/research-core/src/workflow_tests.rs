use super::*;

fn setup() -> (tempfile::TempDir, Core) {
    let root = tempfile::tempdir().unwrap();
    let core = Core::open(root.path()).unwrap();
    (root, core)
}
fn paper(core: &Core, title: &str) -> Value {
    core.save_paper(json!({"title":title,"source":"fixture"})).unwrap()
}
fn chunk(core:&Core, chunk_id:&str, paper_id:&str, quote:&str) {
    core.db.lock().unwrap().execute("INSERT INTO chunks(id,paper_id,text,page,source,section,parser_version,fingerprint) VALUES(?1,?2,?3,4,'fixture.pdf','Methods','fixture','fixture')",params![chunk_id,paper_id,quote]).unwrap();
}

#[test]
fn selected_paper_search_is_scoped_before_ranking_and_limit() {
    let (_root,core) = setup();
    let selected = paper(&core,"Selected paper");
    let other = paper(&core,"Unselected paper");
    for n in 0..30 {
        chunk(&core,&format!("other-{n}"),text(&other,"id"),"calibration calibration calibration calibration");
    }
    chunk(&core,"selected-chunk",text(&selected,"id"),&format!("calibration {}", "padding ".repeat(250)));
    assert_eq!(core.call("evidence.search",json!({"query":"calibration","limit":1})).unwrap()["items"][0]["paperId"],other["id"]);
    let scoped = core.call("evidence.search",json!({"query":"calibration","paperIds":[selected["id"]],"limit":1})).unwrap();
    assert_eq!(scoped["items"][0]["id"],"selected-chunk");
    assert!(core.call("evidence.search",json!({"query":"calibration","paperIds":[],"limit":1})).unwrap()["items"].as_array().unwrap().is_empty());
}

#[test]
fn comparison_context_deduplicates_papers_preserves_quotes_and_reports_missing() {
    let (_root,core) = setup();
    let first = paper(&core,"First paper");
    let second = paper(&core,"Second paper");
    let absent = paper(&core,"Not indexed paper");
    let quote = "calibration: $\\sigma = 5.25$ MPa; original units retained.";
    chunk(&core,"first",text(&first,"id"),quote);
    chunk(&core,"second",text(&second,"id"),"calibration measured 42%.");
    let context = core.call("evidence.context",json!({"query":"calibration","paperIds":[first["id"],first["id"],second["id"],absent["id"]]})).unwrap();
    assert_eq!(context["papers"].as_array().unwrap().len(),3);
    assert_eq!(context["items"].as_array().unwrap().len(),2);
    assert_eq!(context["items"][0]["quote"],quote);
    assert_eq!(context["items"][0]["reference"],"E1");
    assert_eq!(context["missing"][0]["paperId"],absent["id"]);
    assert_eq!(context["partialCoverage"],true);
    chunk(&core,"oversized",text(&second,"id"),&format!("calibration {}", "原文".repeat(2000)));
    let small = core.call("evidence.context",json!({"query":"calibration","paperIds":[first["id"],second["id"]],"maxCharacters":2000})).unwrap();
    assert_eq!(small["omitted"].as_array().unwrap().len(),1);
    assert_eq!(small["items"][0]["quote"],quote);
    assert!(small["characters"].as_u64().unwrap() <= 2000);
}

#[test]
fn evidence_edits_keep_indexes_consistent_and_reset_source_verification() {
    let (_root,core) = setup();
    let saved = core.call("evidence.save",json!({"paperId":"p1","field":"old","quote":"Original 5 MPa","page":4,"source":"a.pdf","verification":"verified"})).unwrap();
    let mut edited = saved.clone();
    edited["paperId"] = json!("p2");
    edited["field"] = json!("new");
    edited["quote"] = json!("Changed 6 MPa");
    let result = core.call("evidence.save",edited).unwrap();
    assert_eq!(result["createdAt"],saved["createdAt"]);
    assert_eq!(result["verification"],"pending");
    assert_eq!(core.call("evidence.list",json!({"paperId":"p1"})).unwrap()["items"],json!([]));
    assert_eq!(core.call("evidence.list",json!({"paperId":"p2"})).unwrap()["items"][0]["field"],"new");
    assert!(core.call("evidence.save",json!({"paperId":"p1","field":"x","page":0})).is_err());
}

#[test]
fn repeated_extraction_reuses_reviewed_cells_and_stale_note_revisions_conflict() {
    let (_root,core) = setup();
    core.put_setting("zoteroUrl",&json!("http://127.0.0.1:1")).unwrap();
    let paper = paper(&core,"Extraction fixture");
    let args = json!({"paperIds":[paper["id"]],"fields":["parameter"]});
    let first = core.call("evidence.extract",args.clone()).unwrap();
    let mut cell = first["items"][0].clone();
    cell["value"] = json!("User reviewed: 5.25 MPa");
    cell["quote"] = json!("parameter = 5.25 MPa");
    cell["verification"] = json!("verified");
    core.call("evidence.save",cell).unwrap();
    let second = core.call("evidence.extract",args).unwrap();
    assert_eq!(second["items"][0]["id"],first["items"][0]["id"]);
    assert_eq!(second["items"][0]["value"],"User reviewed: 5.25 MPa");
    assert_eq!(core.call("evidence.list",json!({"paperId":paper["id"]})).unwrap()["items"].as_array().unwrap().len(),1);
    let note = core.call("notes.save",json!({"title":"Revision fixture","content":"first"})).unwrap()["note"].clone();
    let request = json!({"id":note["id"],"title":note["title"],"content":"second","expectedUpdatedAt":note["updatedAt"]});
    let updated = core.call("notes.save",request.clone()).unwrap();
    assert_ne!(updated["note"]["updatedAt"],note["updatedAt"]);
    assert!(core.call("notes.save",request).is_err());
}

#[test]
fn collection_tree_uses_keys_and_handles_cycles_and_same_names() {
    let values = json!([
        {"key":"ROOT0001","name":"Same name","parentKey":"CHILD001"},
        {"key":"CHILD001","name":"Same name","parentKey":"ROOT0001"},
        {"key":"LEAF0001","name":"Same name","parentKey":"CHILD001"},
        {"key":"OTHER001","name":"Same name","parentKey":null}
    ]);
    assert_eq!(zotero::descendant_collection_keys(values.as_array().unwrap(),"ROOT0001"),vec!["ROOT0001","CHILD001","LEAF0001"]);
    let (_root,core) = setup();
    assert!(core.call("library.search",json!({"groupId":123})).unwrap_err().contains("群组库"));
}

#[test]
fn discovery_cancel_restart_and_duplicate_run_ids_preserve_history() {
    let (root,core) = setup();
    {
        let db = core.db.lock().unwrap();
        for run_id in ["cancel-fixture","crash-fixture","duplicate-fixture"] {
            db.execute("INSERT INTO discovery_runs(id,state,data,started_at,updated_at) VALUES(?1,'running',?2,?3,?3)",params![run_id,json!({"runId":run_id,"query":"fixture","state":"running"}).to_string(),now()]).unwrap();
        }
    }
    assert_eq!(core.call("discovery.cancel",json!({"runId":"cancel-fixture"})).unwrap()["cancelRequested"],true);
    assert_eq!(core.call("discovery.status",json!({"runId":"cancel-fixture"})).unwrap()["state"],"cancelled");
    assert!(core.call("discovery.search",json!({"runId":"duplicate-fixture","query":"fixture"})).is_err());
    assert_eq!(core.call("discovery.status",json!({"runId":"duplicate-fixture"})).unwrap()["state"],"running");
    drop(core);
    let reopened = Core::open(root.path()).unwrap();
    assert_eq!(reopened.call("discovery.status",json!({"runId":"crash-fixture"})).unwrap()["state"],"interrupted");
    assert_eq!(reopened.call("discovery.history",json!({})).unwrap()["items"].as_array().unwrap().len(),3);
}

#[test]
fn saved_graph_reopens_actual_edges_and_rejects_invented_relations() {
    let (root,core) = setup();
    let a = paper(&core,"Graph paper A");
    let b = paper(&core,"Graph paper B");
    let edge = json!({"source":a["id"],"target":b["id"],"sourceName":"fixture","kind":"references","classification":null});
    let args = json!({"name":"Saved graph","nodes":[a,b],"edges":[edge]});
    assert!(core.call("graph.save",args.clone()).is_err());
    core.db.lock().unwrap().execute("INSERT INTO citations(source_id,target_id,data) VALUES(?1,?2,?3)",params![text(&edge,"source"),text(&edge,"target"),edge.to_string()]).unwrap();
    let saved = core.call("graph.save",args).unwrap();
    drop(core);
    let reopened = Core::open(root.path()).unwrap();
    let graph = reopened.call("graph.get",json!({"id":saved["id"]})).unwrap();
    assert_eq!(graph["edges"][0],edge);
    assert_eq!(reopened.call("graph.list",json!({})).unwrap()["items"][0]["nodeCount"],2);
}

#[test]
fn pdf_auto_selection_skips_missing_attachments_and_reports_all_missing() {
    let (root,core) = setup();
    core.put_setting("zoteroUrl",&json!("http://127.0.0.1:1")).unwrap();
    let p = core.save_paper(json!({"key":"PAPER001","title":"Attachment fixture","source":"fixture"})).unwrap();
    let pdf = root.path().join("available.pdf");
    fs::write(&pdf,b"%PDF-1.7\nfixture").unwrap();
    let library = core.source_library(&p).unwrap();
    {
        let db = core.db.lock().unwrap();
        for mut att in [json!({"key":"MISSING1","itemType":"attachment","contentType":"application/pdf","path":"","available":false}),json!({"key":"PRESENT1","itemType":"attachment","contentType":"application/pdf","path":pdf,"available":true})] {
            att["parentKey"] = p["key"].clone();
            att["libraryIdentity"] = json!(library);
            db.execute("INSERT INTO attachments(key,paper_id,data,cached_at) VALUES(?1,?2,?3,?4)",params![text(&att,"key"),text(&p,"id"),att.to_string(),now()]).unwrap();
        }
    }
    let loaded = core.call("reader.load",json!({"paperId":p["id"]})).unwrap();
    assert_eq!(loaded["attachmentKey"],"PRESENT1");
    assert_eq!(loaded["bytes"],16);
    assert!(core.call("reader.load",json!({"paperId":p["id"],"attachmentKey":"MISSING1"})).unwrap_err().contains("下载/同步"));
    core.db.lock().unwrap().execute("DELETE FROM attachments WHERE key='PRESENT1'",[]).unwrap();
    assert!(core.call("reader.load",json!({"paperId":p["id"]})).unwrap_err().contains("没有可用的本地文件"));
}
