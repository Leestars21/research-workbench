//! Research operations against simulated OpenAlex and Crossref services and the shared
//! attachment fixture. Nothing here reaches a real external service, and no model is
//! called: model output is supplied by the test the way the UI would hand it over.

use super::folded;
use crate::attachment_tests::fixture;
use crate::test_support::{core, serve, FakeService};
use crate::{text, Core};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;

fn target_of(request: &str) -> (String, HashMap<String, String>) {
    let target = request.split_whitespace().nth(1).unwrap_or("/");
    let url = url::Url::parse(&format!("http://local{target}")).unwrap();
    (url.path().to_string(), url.query_pairs().map(|(k, v)| (k.to_string(), v.to_string())).collect())
}
fn work(id: &str, title: &str, doi: &str, cited: u64, references: &[&str], related: &[&str]) -> Value {
    let full = |ids: &[&str]| ids.iter().map(|r| format!("https://openalex.org/{r}")).collect::<Vec<_>>();
    json!({
        "id":format!("https://openalex.org/{id}"),"doi":format!("https://doi.org/{doi}"),"display_name":title,"publication_year":2024,"cited_by_count":cited,
        "authorships":[{"author_position":"first","author":{"id":"https://openalex.org/A1","display_name":"Ada Li"}}],
        "primary_location":{"source":{"display_name":"Composite Structures"}},
        "abstract_inverted_index":{"Abstract":[0],"of":[1],"the":[2],"work":[3]},
        "referenced_works":full(references),"related_works":full(related),
        "primary_topic":{"id":"https://openalex.org/T1","display_name":"Uncertainty quantification","score":0.9,"subfield":{"display_name":"Mechanics"},"field":{"display_name":"Engineering"},"domain":{"display_name":"Physical Sciences"}},
        "topics":[]
    })
}
/// A second record OpenAlex holds for a paper: same title, no DOI, references or citations.
fn shell(id: &str, title: &str) -> Value {
    json!({"id":format!("https://openalex.org/{id}"),"doi":null,"display_name":title,"publication_year":2012,"cited_by_count":0,"authorships":[],"primary_location":null,"referenced_works":[],"related_works":[],"primary_topic":null,"topics":[]})
}
fn catalog() -> HashMap<String, Value> {
    [
        shell("W77", "Bayesian calibration of composite strength"),
        shell("W78", "Bayesian updating of laminate stiffness"),
        work("W1", "Bayesian calibration of composite strength", "10.1/a", 50, &["W10", "W11"], &["W40"]),
        work("W2", "Hierarchical Bayesian calibration of composite laminates", "10.1/b", 20, &["W1", "W10"], &[]),
        work("W3", "Deep learning for image segmentation", "10.1/x", 900, &[], &[]),
        work("W4", "Bayesian updating of laminate stiffness", "10.1/d", 5, &[], &[]),
        work("W10", "Bayesian calibration of composite material models", "10.1/j", 300, &["W11"], &[]),
        work("W11", "A classic paper on probability", "10.1/k", 5000, &[], &[]),
        work("W20", "Hierarchical composite calibration with Bayesian networks", "10.1/t", 2, &["W1"], &[]),
        work("W30", "Hierarchical Bayesian calibration composite review", "10.1/r", 1, &[], &[]),
        work("W40", "A related study of composite uncertainty", "10.1/s", 7, &[], &[]),
        work("W99", "An isolated work whose citing list cannot be fetched", "10.1/z", 0, &[], &[]),
    ]
    .into_iter()
    .map(|w| (text(&w, "id").rsplit('/').next().unwrap().to_string(), w))
    .collect()
}
fn page(works: Vec<Value>, total: usize) -> (u16, String) {
    (200, json!({"meta":{"count":total},"results":works}).to_string())
}
fn openalex() -> FakeService {
    serve(|request| {
        let (path, query) = target_of(request);
        let all = catalog();
        let pick = |ids: &[&str]| ids.iter().map(|id| all[*id].clone()).collect::<Vec<_>>();
        if let Some(wanted) = path.strip_prefix("/works/") {
            let found = all.iter().find(|(id, w)| wanted == id.as_str() || wanted == text(w, "doi"));
            return match found {
                Some((_, w)) => (200, w.to_string()),
                None => (404, json!({"error":"not found"}).to_string()),
            };
        }
        if let Some(filter) = query.get("filter") {
            if let Some(ids) = filter.strip_prefix("ids.openalex:") {
                let works: Vec<Value> = ids.split('|').filter_map(|id| all.get(id).cloned()).collect();
                let total = works.len();
                return page(works, total);
            }
            if let Some(id) = filter.strip_prefix("cites:") {
                return match id {
                    "W1" => page(pick(&["W2", "W20"]), 37),
                    "W99" => (500, "{}".into()),
                    _ => page(Vec::new(), 0),
                };
            }
            if filter.starts_with("author.id:A1") {
                return page(pick(&["W1", "W2"]), 12);
            }
        }
        match query.get("search").map(String::as_str) {
            Some("bayesian calibration composite") => page(pick(&["W1", "W2", "W3"]), 3),
            Some("bayesian updating laminate") => page(pick(&["W2", "W4"]), 2),
            Some("bayesian calibration composite hierarchical") => page(pick(&["W2", "W30"]), 2),
            Some("composite strength calibration") => page(pick(&["W1", "W77"]), 2),
            Some("laminate stiffness updating") => page(pick(&["W78", "W4"]), 2),
            Some("fail everything") => (500, "{}".into()),
            Some("malformed answer") => (200, json!({"unexpected":true}).to_string()),
            Some(_) => page(Vec::new(), 0),
            None => (400, "{}".into()),
        }
    })
}
fn crossref() -> FakeService {
    let item = |title: &str, doi: &str, cited: u64| json!({"title":[title],"DOI":doi,"abstract":"<jats:p>Bayesian calibration of <jats:italic>composite</jats:italic> models.</jats:p>","author":[{"given":"Bo","family":"Wang"}],"issued":{"date-parts":[[2023]]},"container-title":["Composites Part B"],"is-referenced-by-count":cited});
    serve(move |request| {
        let (_, query) = target_of(request);
        let items = match query.get("query.bibliographic").map(String::as_str) {
            // The first item is the same paper OpenAlex returns as W1, with the DOI in upper case.
            Some("bayesian calibration composite") => vec![item("Bayesian calibration of composite strength", "10.1/A", 48), item("Bayesian calibration of composite fatigue models", "10.1/c", 3)],
            Some("bayesian updating laminate") | Some("fail everything") => return (500, "{}".into()),
            Some("malformed answer") => return (200, "not json at all".into()),
            _ => Vec::new(),
        };
        (200, json!({"message":{"total-results":items.len(),"items":items}}).to_string())
    })
}
/// A workspace whose scholarly sources are the two simulated services.
fn research_core() -> (tempfile::TempDir, Core, FakeService, FakeService) {
    let (temp, core) = core();
    let (oa, cr) = (openalex(), crossref());
    core.call("settings.set", json!({"key":"discoveryOpenAlexUrl","value":oa.url})).unwrap();
    core.call("settings.set", json!({"key":"discoveryCrossrefUrl","value":cr.url})).unwrap();
    (temp, core, oa, cr)
}
fn stored_id(core: &Core, doi: &str) -> String {
    core.db.lock().unwrap().query_row("SELECT id FROM papers WHERE doi=?1", [doi], |r| r.get(0)).unwrap()
}
fn two_queries() -> Value {
    json!({"method":"user","queries":["bayesian calibration composite","bayesian updating laminate"]})
}

#[test]
fn iterative_discovery_records_every_round_and_deduplicates_across_sources_and_rounds() {
    let (_temp, core, oa, cr) = research_core();
    let run = core
        .call("discovery.iterative.run", json!({"question":"How is composite strength calibrated?","plan":two_queries(),"budget":{"maxRounds":4,"maxRequests":20,"perQuery":5,"queriesPerRound":1,"seedsPerRound":1}}))
        .unwrap();
    let rounds = run["rounds"].as_array().unwrap();
    assert_eq!(rounds.iter().map(|r| text(r, "kind")).collect::<Vec<_>>(), ["search", "search", "citations", "search"]);
    // Round 1: both sources answer; Crossref repeats one paper under an upper-case DOI.
    assert_eq!((rounds[0]["hits"].as_u64(), rounds[0]["new"].as_u64(), rounds[0]["duplicates"].as_u64()), (Some(5), Some(4), Some(1)));
    // Round 2: a failed source has no count; it is neither zero nor "empty".
    let failed = &rounds[1]["attempts"][1];
    assert_eq!((text(failed, "source"), text(failed, "status")), ("Crossref", "failed"));
    assert!(failed["hits"].is_null() && failed["new"].is_null() && text(failed, "error").contains("HTTP 500"));
    assert_eq!((rounds[1]["new"].as_u64(), rounds[1]["duplicates"].as_u64(), rounds[1]["failed"].as_u64()), (Some(1), Some(1), Some(1)));
    // Round 3: the most cited highly relevant candidate is expanded through its real citations.
    let (references, citing) = (&rounds[2]["attempts"][0], &rounds[2]["attempts"][1]);
    assert_eq!(rounds[2]["seeds"], json!([stored_id(&core, "10.1/a")]));
    assert_eq!((text(references, "direction"), references["hits"].as_u64(), references["new"].as_u64()), ("references", Some(2), Some(2)));
    assert_eq!((text(citing, "direction"), citing["new"].as_u64(), citing["duplicates"].as_u64(), citing["total"].as_u64(), citing["truncated"].as_bool()), ("citing", Some(1), Some(1), Some(37), Some(true)));
    // Round 4: a query built from a word shared by the titles of relevant candidates.
    assert_eq!(rounds[3]["queries"][0]["origin"], "feedback");
    assert_eq!(rounds[3]["queries"][0]["query"], "bayesian calibration composite hierarchical");
    assert_eq!((text(&rounds[3]["attempts"][1], "status"), rounds[3]["attempts"][1]["hits"].as_u64()), ("empty", Some(0)));
    // The run as a whole.
    let items = run["items"].as_array().unwrap();
    assert_eq!(items.len(), 9);
    assert_eq!(items.iter().map(|p| text(p, "id")).collect::<HashSet<_>>().len(), 9);
    let merged = items.iter().find(|p| text(p, "doi") == "10.1/a").unwrap();
    assert_eq!(merged["origins"].as_array().unwrap().iter().map(|o| text(o, "source")).collect::<Vec<_>>(), ["OpenAlex", "Crossref"]);
    assert_eq!(merged["relevanceTier"], "high");
    assert_eq!(items.iter().find(|p| text(p, "doi") == "10.1/x").unwrap()["relevanceTier"], "low");
    // Crossref abstracts arrive as JATS markup; only their text is kept.
    assert_eq!(items.iter().find(|p| text(p, "doi") == "10.1/c").unwrap()["abstract"], "Bayesian calibration of composite models.");
    assert!(items.iter().all(|p| p["screening"] == "metadata-candidate-unreviewed"));
    assert_eq!(run["state"], "partial");
    assert_eq!(run["stop"]["reason"], "max-rounds");
    assert_eq!(run["usage"], json!({"rounds":4,"requests":8,"candidates":9}));
    assert_eq!(run["partialCoverage"], true);
    let reasons = run["coverage"]["reasons"].to_string();
    assert!(reasons.contains("1 次来源请求失败") && reasons.contains("仍有 1 篇新增") && reasons.contains("超过单次取回上限"), "{reasons}");
    assert_eq!(run["zoteroImported"], false);
    assert_eq!(run["failures"].as_array().unwrap().len(), 1);
    assert!(run["sources"].as_array().unwrap().iter().any(|s| s["status"] == "failed" && s["count"].is_null()));
    // What was fetched is kept: the citation edge, the report and the attempt log.
    let db = core.db.lock().unwrap();
    let edge: String = db.query_row("SELECT data FROM citations WHERE source_id=?1 AND target_id=?2", params![stored_id_in(&db, "10.1/a"), stored_id_in(&db, "10.1/j")], |r| r.get(0)).unwrap();
    assert!(edge.contains("\"kind\":\"references\""));
    let (attempts, unknown): (i64, i64) = db.query_row("SELECT COUNT(*),SUM(count IS NULL) FROM source_attempts WHERE run_id=?1", [text(&run, "runId")], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((attempts, unknown), (8, 1));
    drop(db);
    let report = fs::read_to_string(text(&run, "reportPath")).unwrap();
    assert!(report.contains("各轮记录") && report.contains("引用扩展") && report.contains("未自动导入 Zotero"));
    assert_eq!(core.call("discovery.status", json!({"runId":run["runId"]})).unwrap()["state"], "partial");
    assert_eq!(core.call("discovery.history", json!({})).unwrap()["items"][0]["mode"], "iterative");
    // Only GET requests, and no key was sent because none is configured.
    for request in oa.seen.lock().unwrap().iter().chain(cr.seen.lock().unwrap().iter()) {
        assert!(request.starts_with("GET ") && !request.contains("api_key"), "{request}");
    }
}
fn stored_id_in(db: &rusqlite::Connection, doi: &str) -> String {
    db.query_row("SELECT id FROM papers WHERE doi=?1", [doi], |r| r.get(0)).unwrap()
}

#[test]
fn a_run_reports_the_rounds_it_executed_and_why_it_stopped() {
    let (_temp, core, oa, _cr) = research_core();
    // Round by round, ended by the user after one round: one round is what the record shows.
    let started = core.call("discovery.iterative.start", json!({"question":"calibration","plan":two_queries(),"budget":{"queriesPerRound":1}})).unwrap();
    assert_eq!(started["next"]["kind"], "search");
    assert!(oa.seen.lock().unwrap().is_empty(), "starting a run sends nothing");
    let run_id = started["runId"].clone();
    let first = core.call("discovery.iterative.round", json!({"runId":run_id})).unwrap();
    assert_eq!((first["round"]["round"].as_u64(), first["newItems"].as_array().unwrap().len(), first["stop"].is_null()), (Some(1), 4, true));
    assert_eq!(first["next"]["queries"][0]["query"], "bayesian updating laminate");
    let ended = core.call("discovery.iterative.finish", json!({"runId":run_id})).unwrap();
    assert_eq!(ended["rounds"].as_array().unwrap().len(), 1);
    assert_eq!((text(&ended, "state"), text(&ended["stop"], "reason")), ("completed", "user-stopped"));
    assert!(ended["coverage"]["reasons"].to_string().contains("仍有 4 篇新增"));
    assert_eq!(core.call("discovery.iterative.round", json!({"runId":run_id})).unwrap()["stop"]["reason"], "not-running");
    assert_eq!(core.call("discovery.iterative.finish", json!({"runId":run_id})).unwrap()["finishedAt"], ended["finishedAt"]);
    // Nothing found and nothing left to try: one completed round, not a failure.
    let empty = core.call("discovery.iterative.run", json!({"question":"x","plan":{"queries":["nothing matches this"]}})).unwrap();
    assert_eq!((text(&empty, "state"), text(&empty["stop"], "reason"), empty["rounds"].as_array().unwrap().len()), ("completed", "no-further-queries", 1));
    assert_eq!(empty["partialCoverage"], false);
    assert!(empty["sources"].as_array().unwrap().iter().all(|s| s["status"] == "empty" && s["count"] == 0));
    // Every source failing is a failed run with unknown counts, never "zero results".
    let failed = core.call("discovery.iterative.run", json!({"question":"x","plan":{"queries":["fail everything","bayesian calibration composite"]},"budget":{"queriesPerRound":1}})).unwrap();
    assert_eq!((text(&failed, "state"), text(&failed["stop"], "reason"), failed["rounds"].as_array().unwrap().len()), ("failed", "sources-failed", 1));
    assert!(failed["items"].as_array().unwrap().is_empty() && failed["sources"].as_array().unwrap().iter().all(|s| s["count"].is_null()));
    // A response without the result list, and one that is not JSON, are failures too.
    let malformed = core.call("discovery.iterative.run", json!({"question":"x","plan":{"queries":["malformed answer"]}})).unwrap();
    assert_eq!(malformed["state"], "failed");
    assert!(text(&malformed["rounds"][0]["attempts"][0], "error").contains("缺少结果数组"));
    let statuses: Vec<String> = {
        let db = core.db.lock().unwrap();
        let mut stmt = db.prepare("SELECT status FROM source_attempts WHERE run_id=?1").unwrap();
        let rows = stmt.query_map([text(&malformed, "runId")], |r| r.get::<_, String>(0)).unwrap();
        rows.flatten().collect()
    };
    assert_eq!(statuses, ["parse_error", "parse_error"]);
    // The request budget ends a round early and no caller-supplied query gets around it.
    let tight = core.call("discovery.iterative.start", json!({"question":"x","plan":two_queries(),"budget":{"maxRequests":3,"queriesPerRound":2}})).unwrap();
    let round = core.call("discovery.iterative.round", json!({"runId":tight["runId"]})).unwrap();
    assert_eq!((round["round"]["attempts"].as_array().unwrap().len(), round["round"]["budgetExhausted"].as_bool(), text(&round["stop"], "reason")), (3, Some(true), "max-requests"));
    let before = oa.seen.lock().unwrap().len();
    let refused = core.call("discovery.iterative.round", json!({"runId":tight["runId"],"queries":["bayesian calibration composite hierarchical"]})).unwrap();
    assert!(refused["round"].is_null() && refused["stop"]["reason"] == "max-requests");
    assert_eq!(oa.seen.lock().unwrap().len(), before);
    assert!(core.call("discovery.iterative.finish", json!({"runId":tight["runId"]})).unwrap()["coverage"]["reasons"].to_string().contains("用尽了请求预算"));
    // Cancelling before the first round leaves a cancelled run without rounds.
    let cancelled = core.call("discovery.iterative.start", json!({"question":"x","plan":two_queries()})).unwrap();
    core.call("discovery.cancel", json!({"runId":cancelled["runId"]})).unwrap();
    assert_eq!(core.call("discovery.iterative.round", json!({"runId":cancelled["runId"]})).unwrap()["stop"]["reason"], "cancelled");
    let closed = core.call("discovery.iterative.finish", json!({"runId":cancelled["runId"]})).unwrap();
    assert_eq!((text(&closed, "state"), closed["rounds"].as_array().unwrap().len()), ("cancelled", 0));
    // The single-pass search and a plain plan still work, and bad input is refused early.
    assert_eq!(core.call("discovery.search", json!({"query":"bayesian calibration composite","limit":5})).unwrap()["items"].as_array().unwrap().len(), 4);
    assert_eq!(core.call("discovery.plan", json!({"question":"surrogate model of composite failure"})).unwrap()["method"], "rule-based");
    assert!(core.call("discovery.iterative.start", json!({"question":" "})).unwrap_err().contains("请输入研究问题"));
    assert!(core.call("discovery.iterative.round", json!({"runId":"no such run"})).is_err());
    core.call("settings.set", json!({"key":"discoveryCrossrefUrl","value":"http://example.com"})).unwrap();
    assert!(core.call("discovery.iterative.start", json!({"question":"x"})).unwrap_err().contains("HTTPS"));
    assert!(core.call("discovery.search", json!({"query":"x"})).unwrap_err().contains("HTTPS"));
    assert_eq!(core.busy().unwrap(), false, "no run is left in the running state");
}

#[test]
fn the_graph_holds_fetched_citations_and_facts_and_marks_what_is_missing() {
    let (_temp, core, oa, cr) = research_core();
    let graph = core.call("graph.expand", json!({"doi":"https://doi.org/10.1/A","limit":5})).unwrap();
    let id = |doi: &str| stored_id(&core, doi);
    let has = |graph: &Value, source: &str, target: &str| graph["edges"].as_array().unwrap().iter().any(|e| e["source"] == source && e["target"] == target);
    assert_eq!(graph["nodes"].as_array().unwrap().len(), 5);
    assert_eq!(graph["edges"].as_array().unwrap().len(), 6);
    // Fetched: what W1 cites and who cites W1. Derived from the reference lists that came
    // with those works: W2 cites W10, and W10 cites W11.
    for (source, target) in [("10.1/a", "10.1/j"), ("10.1/a", "10.1/k"), ("10.1/b", "10.1/a"), ("10.1/t", "10.1/a"), ("10.1/b", "10.1/j"), ("10.1/j", "10.1/k")] {
        assert!(has(&graph, &id(source), &id(target)), "{source} -> {target}");
    }
    assert!(graph["edges"].as_array().unwrap().iter().all(|e| e["classification"].is_null() && e["contextAvailable"] == false && e["sourceName"] == "OpenAlex"));
    assert_eq!((graph["requests"].as_u64(), graph["totalReferences"].as_u64(), graph["totalCiting"].as_u64()), (Some(3), Some(2), Some(37)));
    assert_eq!(graph["truncated"], json!({"references":false,"citing":true}));
    assert_eq!(graph["center"], json!(id("10.1/a")));
    let facts = &graph["works"][id("10.1/b")];
    assert_eq!((facts["referencedWorks"].clone(), facts["referencesKnown"].as_bool(), text(&facts["authors"][0], "id"), text(&facts["primaryTopic"], "name")), (json!(["W1", "W10"]), Some(true), "A1", "Uncertainty quantification"));
    assert_eq!(oa.seen.lock().unwrap().len(), 3);
    assert!(cr.seen.lock().unwrap().is_empty());
    // A person's verified context classifies its edge; refetching keeps that and nothing else.
    let context = core.call("citations.context.save", json!({"sourcePaperId":id("10.1/b"),"targetPaperId":id("10.1/a"),"quote":"Our hierarchical results agree with the calibration reported in [4].","page":3,"source":"fixture.pdf","sourceParser":"manual-1","verification":"verified","confirmed":true})).unwrap();
    core.call("citations.context.classify", json!({"id":context["context"]["id"],"classification":"supporting","confirmed":true,"basis":"作者写明结果一致"})).unwrap();
    let again = core.call("graph.expand", json!({"paperId":id("10.1/a"),"limit":5})).unwrap();
    let classified: Vec<&Value> = again["edges"].as_array().unwrap().iter().filter(|e| !e["classification"].is_null()).collect();
    assert_eq!(classified.len(), 1);
    assert_eq!((classified[0]["source"].clone(), text(classified[0], "classification"), text(classified[0], "classificationMethod")), (json!(id("10.1/b")), "supporting", "human-context-review"));
    // Stored facts are served without a request; a paper that was never fetched is "missing".
    let bare = core.save_paper(json!({"title":"A paper known only to the library"})).unwrap();
    let requests = oa.seen.lock().unwrap().len();
    let mut ids: Vec<Value> = graph["nodes"].as_array().unwrap().iter().map(|n| n["id"].clone()).collect();
    ids.push(bare["id"].clone());
    let stored = core.call("graph.facts", json!({"paperIds":ids})).unwrap();
    assert_eq!((stored["works"].as_object().unwrap().len(), stored["missing"].clone(), stored["edges"].as_array().unwrap().len()), (5, json!([bare["id"]]), 6));
    assert_eq!(oa.seen.lock().unwrap().len(), requests);
    // Similar works come from the related list of the work; an empty list is "insufficient data".
    let similar = core.call("graph.similar", json!({"paperId":id("10.1/a")})).unwrap();
    assert_eq!((text(&similar, "status"), similar["requests"].as_u64(), similar["relations"].clone()[0]["target"].clone(), text(&similar["relations"][0], "kind")), ("fetched", Some(1), json!(id("10.1/s")), "similar"));
    let none = core.call("graph.similar", json!({"paperId":id("10.1/k")})).unwrap();
    assert_eq!((text(&none, "status"), none["requests"].as_u64(), none["relations"].as_array().unwrap().len()), ("insufficient-data", Some(0), 0));
    assert!(core.call("graph.similar", json!({"paperId":bare["id"]})).unwrap_err().contains("DOI或OpenAlex"));
    let author = core.call("graph.author", json!({"authorId":"https://openalex.org/A1"})).unwrap();
    assert_eq!((text(&author["author"], "name"), author["total"].as_u64(), author["nodes"].as_array().unwrap().len()), ("Ada Li", Some(12), 2));
    assert!(core.call("graph.author", json!({"authorId":"Ada Li"})).is_err());
    // A direction that could not be fetched is a recorded failure, not an absence of citations.
    let isolated = core.call("graph.expand", json!({"openalexId":"https://openalex.org/W99"})).unwrap();
    assert_eq!((isolated["nodes"].as_array().unwrap().len(), isolated["partialCoverage"].as_bool(), text(&isolated["failures"][0], "direction")), (1, Some(true), "citing"));
    assert!(isolated["totalCiting"].is_null());
    assert!(core.call("graph.expand", json!({"paperId":bare["id"]})).unwrap_err().contains("DOI或OpenAlex"));
    // A saved view keeps its filters; only real citation edges can be saved.
    let nodes: Vec<Value> = graph["nodes"].as_array().unwrap().iter().enumerate().map(|(i, n)| json!({"id":n["id"],"position":{"x":i as f64 * 40.0,"y":10.0}})).collect();
    let edges: Vec<Value> = graph["edges"].as_array().unwrap().iter().map(|e| json!({"source":e["source"],"target":e["target"]})).collect();
    let view = json!({"relations":["references","co-citation"],"layout":"timeline","nodeCap":120,"yearFrom":2020,"candidates":"all"});
    let saved = core.call("graph.save", json!({"name":"Calibration","nodes":nodes,"edges":edges,"view":view})).unwrap();
    let reopened = core.call("graph.get", json!({"id":saved["id"]})).unwrap();
    assert_eq!((reopened["view"].clone(), reopened["edges"].as_array().unwrap().len(), reopened["nodes"][1]["position"]["x"].as_f64()), (view, 6, Some(40.0)));
    assert!(core.call("graph.save", json!({"name":"x","nodes":nodes,"edges":[],"view":"timeline"})).is_err());
    assert!(core.call("graph.save", json!({"name":"x","nodes":nodes,"edges":[{"source":id("10.1/k"),"target":id("10.1/t")}]})).unwrap_err().contains("真实引用关系"));
    assert!(core.call("graph.delete", json!({"id":saved["id"]})).is_err());
    core.call("graph.delete", json!({"id":saved["id"],"confirmed":true})).unwrap();
    assert!(core.call("graph.get", json!({"id":saved["id"]})).is_err());
    // An optional OpenAlex key is sent to OpenAlex only and is not written anywhere.
    core.secrets.set("provider:openalex", "test-openalex-key").unwrap();
    let keyed = core.call("graph.expand", json!({"doi":"10.1/a","limit":5})).unwrap();
    assert!(oa.seen.lock().unwrap().last().unwrap().contains("api_key=test-openalex-key"));
    core.call("discovery.search", json!({"query":"bayesian calibration composite","limit":5})).unwrap();
    assert!(cr.seen.lock().unwrap().iter().all(|request| !request.contains("test-openalex-key")));
    let logged: i64 = core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM source_attempts WHERE query LIKE '%test-openalex-key%' OR IFNULL(error,'') LIKE '%test-openalex-key%'", [], |r| r.get(0)).unwrap();
    assert_eq!(logged, 0);
    assert!(!keyed.to_string().contains("test-openalex-key"));
}

const A: &str = "ATTACHA1";

#[test]
fn ai_extraction_checks_model_output_against_the_passages_and_never_overwrites_a_person() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    let fields = json!([{"name":"标定方法","description":"calibration procedure"},{"name":"验证方式","description":"validation"},{"name":"未知字段","query":"zzzunmatched"}]);
    let request = json!({"papers":[{"paperId":id,"attachmentKey":A}],"fields":fields});
    let prepared = f.core.call("evidence.ai.prepare", request.clone()).unwrap();
    let task = &prepared["tasks"][0];
    assert_eq!((text(task, "state"), text(task, "level"), text(task, "attachmentKey")), ("ready", "fulltext-mineru", A));
    let items = task["context"]["items"].as_array().unwrap();
    assert!(!items.is_empty() && items.iter().all(|i| i["attachmentKey"] == A && text(i, "quote").starts_with("ORIGINAL") && text(i, "reference").starts_with('E') && i["level"] == "fulltext-mineru"));
    // A field nothing matched has no passages of its own; the model is not handed filler.
    assert_eq!(task["fields"].as_array().unwrap().iter().map(|r| text(r, "retrieval")).collect::<Vec<_>>(), ["lexical-bm25", "lexical-bm25", "no-match"]);
    assert!(task["fields"][0]["searchedAs"].as_array().unwrap().contains(&json!("calibration")));
    assert!(!task["fields"][0]["candidates"].as_array().unwrap().is_empty() && task["fields"][2]["candidates"].as_array().unwrap().is_empty());
    // Every field has its best passage before any field has a second one.
    assert_eq!(task["fields"][0]["candidates"][0], "E1");
    assert!(["E1", "E2"].contains(&task["fields"][1]["candidates"][0].as_str().unwrap()));
    // What a model might return: a real quote, an invented one, and "not found".
    let quoted: String = text(&items[0], "quote").chars().skip(9).take(70).collect::<String>().trim().to_string();
    let results = json!([
        {"field":"标定方法","status":"found","value":"a calibration procedure with a Bayesian prior","quote":quoted,"refs":[items[0]["reference"]]},
        {"field":"验证方式","status":"found","value":"forty coupon tests","quote":"validation against forty coupon tests confirmed the model","refs":["E1"]},
        {"field":"未知字段","status":"not_found","value":"","quote":"","refs":[]}
    ]);
    let applied = f.core.call("evidence.ai.apply", json!({"runId":prepared["runId"],"paperId":id,"results":results,"model":"fake-model","route":"agent"})).unwrap();
    assert_eq!(applied["outcomes"].as_array().unwrap().iter().map(|o| (text(o, "outcome"), text(o, "status"))).collect::<Vec<_>>(), [("created", "extracted"), ("created", "insufficient-source"), ("created", "not-found")]);
    assert!(f.core.call("evidence.ai.apply", json!({"runId":prepared["runId"],"paperId":id,"results":[]})).unwrap_err().contains("已经保存"));
    let cells = |core: &Core| core.call("evidence.list", json!({"paperId":id})).unwrap()["items"].as_array().unwrap().clone();
    let cell = |core: &Core, field: &str| cells(core).into_iter().find(|c| text(c, "field") == field).unwrap();
    let first = cell(&f.core, "标定方法");
    assert_eq!((text(&first, "method"), text(&first, "model"), text(&first, "attachmentKey"), first["pageLinkable"].as_bool(), text(&first, "paperTitle")), ("ai-extraction", "fake-model", A, Some(false), "Probabilistic failure prediction"));
    // The stored quote is the passage's own wording, located from what the model quoted.
    assert!(text(&items[0], "quote").contains(text(&first, "quote")) && folded(text(&first, "quote")).0 == folded(&quoted).0, "{} / {quoted}", text(&first, "quote"));
    assert_eq!((text(&first, "passageId"), text(&first, "statusLabel")), (text(&items[0], "id"), "已提取待核验"));
    let second = cell(&f.core, "验证方式");
    assert_eq!((text(&second, "value"), text(&second, "modelValue")), ("", "forty coupon tests"));
    assert!(text(&cell(&f.core, "未知字段"), "reason").contains("不代表论文没有报告"));
    // A person verifies one cell and corrects another.
    assert!(f.core.call("evidence.review", json!({"id":first["id"],"action":"verify"})).is_err());
    let verified = f.core.call("evidence.review", json!({"id":first["id"],"action":"verify","confirmed":true})).unwrap();
    assert_eq!((text(&verified, "status"), text(&verified, "verification")), ("verified", "verified"));
    let mut corrected = second.clone();
    corrected["value"] = json!("Validated on coupons (typed by the user)");
    corrected["quote"] = json!("validation of composite wing structures");
    assert_eq!(f.core.call("evidence.save", corrected).unwrap()["edited"], true);
    // Rerunning skips both, says why, and only asks about the fields nobody has touched.
    let mut wider = request.clone();
    wider["fields"].as_array_mut().unwrap().push(json!({"name":"研究结构","query":"wing structures"}));
    let rerun = f.core.call("evidence.ai.prepare", wider).unwrap();
    let again = &rerun["tasks"][0];
    assert_eq!(again["skipped"].as_array().unwrap().iter().map(|s| (text(s, "field"), text(s, "reason"))).collect::<Vec<_>>(), [("标定方法", "已人工核验"), ("验证方式", "已人工修改")]);
    assert_eq!(again["fields"].as_array().unwrap().iter().map(|r| text(r, "name")).collect::<Vec<_>>(), ["未知字段", "研究结构"]);
    assert_eq!(rerun["counts"]["protectedCells"], 2);
    // Output that names the protected fields anyway changes nothing in them.
    let other = again["context"]["items"].as_array().unwrap().iter().find(|i| i["id"] != first["passageId"]).unwrap();
    let structure: String = text(other, "quote").chars().take(60).collect::<String>().trim().to_string();
    let pushy = json!([
        {"field":"标定方法","status":"found","value":"overwritten","quote":quoted,"refs":["E1"]},
        {"field":"验证方式","status":"not_found"},
        {"field":"未知字段","status":"not_found"},
        {"field":"研究结构","status":"found","value":"composite wing structures","quote":structure,"refs":[other["reference"]]}
    ]);
    let reapplied = f.core.call("evidence.ai.apply", json!({"runId":rerun["runId"],"paperId":id,"results":pushy})).unwrap();
    assert_eq!(reapplied["outcomes"].as_array().unwrap().iter().map(|o| (text(o, "field"), text(o, "outcome"), text(o, "status"))).collect::<Vec<_>>(), [("未知字段", "replaced", "not-found"), ("研究结构", "created", "extracted")]);
    let (kept, outcome) = f.core.machine_cell_save(json!({"paperId":id,"field":"标定方法","method":"ai-extraction","status":"extracted","value":"overwritten"})).unwrap();
    assert_eq!((outcome, kept["id"].clone()), ("skipped", first["id"].clone()));
    let keyword = f.core.call("evidence.extract", json!({"paperIds":[id],"fields":["标定方法"],"attachmentKeys":{id.clone():A}})).unwrap();
    assert_eq!((keyword["items"][0]["id"].clone(), text(&keyword["skipped"][0], "reason")), (first["id"].clone(), "已人工核验"));
    assert_eq!(cells(&f.core).len(), 4);
    assert_eq!((text(&cell(&f.core, "标定方法"), "value"), text(&cell(&f.core, "标定方法"), "status")), ("a calibration procedure with a Bayesian prior", "verified"));
    assert_eq!(text(&cell(&f.core, "验证方式"), "value"), "Validated on coupons (typed by the user)");
    // Confirming an absence is a person's statement and needs a note; it has nothing to quote.
    let third = cell(&f.core, "未知字段");
    assert!(f.core.call("evidence.review", json!({"id":third["id"],"action":"not-reported","confirmed":true})).unwrap_err().contains("核对说明"));
    let absent = f.core.call("evidence.review", json!({"id":third["id"],"action":"not-reported","confirmed":true,"note":"通读方法与附录，未出现该字段"})).unwrap();
    assert_eq!((text(&absent, "status"), text(&absent, "value"), text(&absent, "verification")), ("not-reported", "原文未报告", "verified"));
    let mut reworded = cell(&f.core, "未知字段");
    reworded["value"] = json!("原文未报告（已通读）");
    assert_eq!(f.core.call("evidence.save", reworded).unwrap()["status"], "not-reported");
    assert!(f.core.call("evidence.save", json!({"paperId":id,"field":"手工","value":"x","verification":"verified","status":"not-reported"})).unwrap_err().contains("原文摘录"));
    let csv = fs::read_to_string(text(&f.core.call("evidence.export", json!({"format":"csv"})).unwrap(), "path")).unwrap();
    assert!(csv.contains("已人工核验") && csv.contains("原文明确未报告") && csv.contains("Probabilistic failure prediction"));
    // Whether a page may be opened is decided when a cell is read, not when it was written.
    let state = |core: &Core, field: &str| {
        let found = cell(core, field);
        (text(&found, "pageStatus").to_string(), found["pageLinkable"] == true)
    };
    assert_eq!(state(&f.core, "标定方法"), ("human-verified".to_string(), true));
    assert_eq!(state(&f.core, "研究结构"), ("parser-page-unverified".to_string(), false));
    // A page that was only typed in is not a link, whatever the caller claims; a reader selection is.
    f.core.call("evidence.save", json!({"paperId":id,"field":"手工页码","value":"x","quote":"typed by hand","page":3,"attachmentKey":A,"pageLinkable":true,"pageStatus":"pdf-text-verified"})).unwrap();
    f.core.call("evidence.save", json!({"paperId":id,"field":"阅读器选区","value":"x","quote":"selected in the reader","page":2,"attachmentKey":A,"pageStatus":"user-selection"})).unwrap();
    assert_eq!(state(&f.core, "手工页码"), ("unverified".to_string(), false));
    assert_eq!(state(&f.core, "阅读器选区"), ("user-selection".to_string(), true));
    assert!(fs::read_to_string(text(&f.core.call("evidence.export", json!({"format":"markdown"})).unwrap(), "path")).unwrap().contains("| 3（未核验） |"));
    // The passage behind a verified cell is re-indexed with other words: its page is no link.
    f.core.db.lock().unwrap().execute("UPDATE chunks SET text='the passage was re-indexed with other words' WHERE id=?1", [text(&first, "passageId")]).unwrap();
    let stale = cell(&f.core, "标定方法");
    assert_eq!((text(&stale, "pageStatus"), stale["pageLinkable"].as_bool(), text(&stale, "status")), ("source-changed", Some(false), "verified"));
    assert_eq!(state(&f.core, "研究结构"), ("parser-page-unverified".to_string(), false));
    let reopened = f.core.call("evidence.review", json!({"id":first["id"],"action":"reopen","confirmed":true})).unwrap();
    assert_eq!((text(&reopened, "status"), text(&reopened, "verification")), ("extracted", "pending"));
    // Full text that matches no field is "not found" without a model call, never "not reported".
    let unmatched = f.core.call("evidence.ai.prepare", json!({"papers":[{"paperId":id,"attachmentKey":A}],"fields":[{"name":"另一个字段","query":"zzzunmatched"}]})).unwrap();
    assert_eq!((text(&unmatched["tasks"][0], "state"), unmatched["counts"]["noMatch"].as_u64(), unmatched["tasks"][0].get("context").is_none()), ("no-match", Some(1), true));
    let missing = cell(&f.core, "另一个字段");
    assert_eq!((text(&missing, "status"), text(&missing, "value")), ("not-found", ""));
    assert!(text(&missing, "reason").contains("不代表论文没有报告"));
    assert!(f.core.call("evidence.ai.apply", json!({"runId":unmatched["runId"],"paperId":id,"results":[]})).unwrap_err().contains("没有需要模型处理"));
    // A placeholder is not a value a person can confirm.
    let excerpt = f.core.call("evidence.extract", json!({"paperIds":[id],"fields":["验证数据"],"attachmentKeys":{id.clone():A}})).unwrap()["items"][0].clone();
    assert_eq!((text(&excerpt, "value"), text(&excerpt, "status")), ("待核验摘录", "extracted"));
    assert!(f.core.call("evidence.review", json!({"id":excerpt["id"],"action":"verify","confirmed":true})).unwrap_err().contains("从原文读到的内容"));
}

#[test]
fn extraction_without_full_text_says_so_and_failures_write_nothing() {
    let f = fixture();
    let fields = json!(["先验分布", "验证方式"]);
    let bare = f.core.save_paper(json!({"title":"A paper without any source"})).unwrap();
    let summary = f.core.save_paper(json!({"title":"A paper with an abstract only","abstract":"We calibrate a Gaussian prior with mean 230 GPa for the fibre modulus."})).unwrap();
    let prepared = f.core.call("evidence.ai.prepare", json!({"papers":[bare["id"],summary["id"],"no-such-paper"],"fields":fields})).unwrap();
    assert_eq!(prepared["tasks"].as_array().unwrap().iter().map(|t| text(t, "state")).collect::<Vec<_>>(), ["no-source", "ready", "unavailable"]);
    assert_eq!(prepared["counts"], json!({"ready":1,"skipped":0,"noSource":1,"noMatch":0,"unavailable":1,"protectedCells":0}));
    // No source at all: the cells exist and say why, without any model call.
    let unread = f.core.call("evidence.list", json!({"paperId":bare["id"]})).unwrap();
    assert_eq!(unread["items"].as_array().unwrap().len(), 2);
    assert!(unread["items"].as_array().unwrap().iter().all(|c| c["status"] == "insufficient-source" && c["value"] == "" && !text(c, "reason").is_empty()));
    assert!(f.core.call("evidence.ai.apply", json!({"runId":prepared["runId"],"paperId":bare["id"],"results":[]})).unwrap_err().contains("没有需要模型处理"));
    // Abstract only: what is found is labelled as such; what is not found is not "not reported".
    let task = &prepared["tasks"][1];
    assert_eq!((text(task, "level"), task["context"]["partialCoverage"].as_bool(), text(&task["context"]["items"][0], "pageStatus")), ("metadata-abstract", Some(true), "metadata-abstract"));
    let run = prepared["runId"].clone();
    let paper = summary["id"].clone();
    // A failed model call is recorded and leaves the matrix untouched; the paper can be retried.
    let failed = f.core.call("evidence.ai.apply", json!({"runId":run,"paperId":paper,"failure":{"category":"timeout","message":"模型响应超时"}})).unwrap();
    assert_eq!(failed["state"], "failed");
    assert!(f.core.call("evidence.list", json!({"paperId":paper})).unwrap()["items"].as_array().unwrap().is_empty());
    let applied = f.core.call("evidence.ai.apply", json!({"runId":run,"paperId":paper,"results":[{"field":"先验分布","status":"found","value":"Gaussian, mean 230 GPa","quote":"a Gaussian prior with mean 230 GPa","refs":["E1"]}],"model":"m","truncated":true})).unwrap();
    assert_eq!(applied["outcomes"].as_array().unwrap().iter().map(|o| text(o, "status")).collect::<Vec<_>>(), ["extracted", "parse-failed"]);
    let cells = f.core.call("evidence.list", json!({"paperId":paper})).unwrap()["items"].as_array().unwrap().clone();
    let prior = cells.iter().find(|c| text(c, "field") == "先验分布").unwrap();
    assert_eq!((text(prior, "sourceLevel"), prior["pageLinkable"].as_bool(), prior["page"].is_null(), text(prior, "source")), ("metadata-abstract", Some(false), true, "Zotero 摘要"));
    assert!(text(prior, "reason").contains("仅依据摘要"));
    assert!(text(cells.iter().find(|c| text(c, "field") == "验证方式").unwrap(), "reason").contains("长度上限"));
    // Unparsable output marks the cells of a new run; "not found" on an abstract is "insufficient".
    let second = f.core.call("evidence.ai.prepare", json!({"papers":[paper],"fields":fields})).unwrap();
    let unparsed = f.core.call("evidence.ai.apply", json!({"runId":second["runId"],"paperId":paper,"parseError":"Unexpected token < in JSON","rawOutput":"<html>not json</html>"})).unwrap();
    assert!(unparsed["outcomes"].as_array().unwrap().iter().all(|o| o["status"] == "parse-failed" && o["outcome"] == "replaced"));
    let third = f.core.call("evidence.ai.prepare", json!({"papers":[paper],"fields":fields})).unwrap();
    let insufficient = f.core.call("evidence.ai.apply", json!({"runId":third["runId"],"paperId":paper,"results":[{"field":"先验分布","status":"not_reported","quote":"We calibrate a Gaussian prior"},{"field":"验证方式","status":"not_found"}]})).unwrap();
    assert!(insufficient["outcomes"].as_array().unwrap().iter().all(|o| o["status"] == "insufficient-source" && text(o, "reason").contains("只有摘要")));
    assert_eq!(f.core.call("evidence.list", json!({"paperId":paper})).unwrap()["items"].as_array().unwrap().len(), 2);
    // The run record names every paper and its state, without repeating the passages.
    let status = f.core.call("evidence.ai.status", json!({"runId":run})).unwrap();
    assert_eq!(status["tasks"].as_array().unwrap().iter().map(|t| text(t, "state")).collect::<Vec<_>>(), ["no-source", "applied"]);
    assert!(status["tasks"][1].get("context").is_none() && status["tasks"][1]["failure"]["category"] == "timeout");
    assert_eq!(f.core.call("evidence.ai.status", json!({})).unwrap()["items"].as_array().unwrap().len(), 3);
    // The field template is validated and kept.
    assert_eq!(f.core.call("evidence.fields.get", json!({})).unwrap()["source"], "default");
    assert!(f.core.call("evidence.fields.set", json!({"fields":["a","a"]})).unwrap_err().contains("重复"));
    assert!(f.core.call("evidence.fields.set", json!({"fields":[" "]})).is_err());
    let saved = f.core.call("evidence.fields.set", json!({"fields":[{"name":"层合板铺层","description":"layup and stacking sequence"}]})).unwrap();
    assert_eq!((text(&saved, "source"), text(&saved["fields"][0], "name")), ("saved", "层合板铺层"));
    assert!(f.core.call("evidence.delete", json!({"id":prior["id"]})).is_err());
    f.core.call("evidence.delete", json!({"id":prior["id"],"confirmed":true})).unwrap();
}

#[test]
fn citation_contexts_are_located_in_full_text_and_only_a_person_classifies_them() {
    let f = fixture();
    let source = text(&f.paper, "id").to_string();
    let target = f.core.save_paper(json!({"title":"Stochastic strength prediction of laminated wings under uncertainty","doi":"10.5555/target","authors":["Bo Wang","Chen Zhao"],"year":2021,"source":"fixture"})).unwrap();
    let blocks = json!([
        {"type":"text","text":"1. Introduction","text_level":2,"page_idx":0},
        {"type":"text","text":"Deterministic design ignores scatter [1]. The calibrated strength agrees with the values reported in [2, 3], although Eq. (2) uses another normalisation. A different matter is discussed here.","page_idx":0},
        {"type":"text","text":"2. Results","text_level":2,"page_idx":1},
        {"type":"text","text":"In contrast to the trend found by Wang and Zhao (2021), thick laminates fail earlier in our tests. Wang (2019) studied metals.","page_idx":1},
        {"type":"text","text":"References","text_level":2,"page_idx":2},
        {"type":"ref_text","text":"[1] A. Other, Deterministic design of structures, 2015.","page_idx":2},
        {"type":"ref_text","text":"[2] B. Wang, C. Zhao, Stochastic strength prediction of lami-\nnated wings under uncertainty, Compos. Struct. (2021).","page_idx":2},
        {"type":"ref_text","text":"[3] D. Third, Another study of something, 2020.","page_idx":2}
    ]);
    fs::write(f.caches.join("101").join("content_list.json"), blocks.to_string()).unwrap();
    fs::write(f.caches.join("101").join("full.md"), "# rewritten").unwrap();
    f.core.mineru_invalidate();
    let found = f.core.call("citations.context.candidates", json!({"sourcePaperId":source,"targetPaperId":target["id"],"attachmentKey":A})).unwrap();
    assert_eq!((text(&found, "status"), found["reference"]["number"].as_u64(), text(&found["reference"], "matchedBy"), text(&found, "parser")), ("found", Some(2), "title", "mineru"));
    let candidates = found["candidates"].as_array().unwrap();
    assert_eq!(candidates.iter().map(|c| (text(c, "markerStyle"), text(c, "quote"))).collect::<Vec<_>>(), [
        ("numeric", "The calibrated strength agrees with the values reported in [2, 3], although Eq. (2) uses another normalisation."),
        ("author-year", "In contrast to the trend found by Wang and Zhao (2021), thick laminates fail earlier in our tests."),
    ]);
    assert_eq!((candidates[0]["page"].as_u64(), candidates[0]["pageLinkable"].as_bool(), text(&candidates[0], "section"), text(&candidates[0], "attachmentKey")), (Some(1), Some(false), "1. Introduction", A));
    // Nothing was saved, and there is no classification without a context.
    assert!(f.core.call("citations.context.list", json!({"targetPaperId":target["id"]})).unwrap()["items"].as_array().unwrap().is_empty());
    // Other outcomes say why there are no candidates.
    let other = f.core.save_paper(json!({"title":"A completely unrelated article about turbulence modelling","source":"fixture"})).unwrap();
    assert_eq!(f.core.call("citations.context.candidates", json!({"sourcePaperId":source,"targetPaperId":other["id"],"attachmentKey":A})).unwrap()["status"], "target-not-in-references");
    assert_eq!(f.core.call("citations.context.candidates", json!({"sourcePaperId":source,"targetPaperId":target["id"],"attachmentKey":"ATTACHC1"})).unwrap()["status"], "no-fulltext");
    let unresolved = f.core.call("citations.context.candidates", json!({"sourcePaperId":source,"targetPaperId":target["id"]})).unwrap();
    assert_eq!((text(&unresolved, "status"), unresolved["attachmentCandidates"].as_array().unwrap().len()), ("attachment-unresolved", 3));
    // A candidate becomes a pending context; a model may only suggest.
    let candidate = &candidates[0];
    let mut record = json!({"sourcePaperId":source,"targetPaperId":target["id"],"quote":candidate["quote"],"page":candidate["page"],"source":"MinerU 解析全文","sourceParser":candidate["parserVersion"],"verification":"pending","attachmentKey":A,"section":candidate["section"],"pageStatus":"pdf-text-verified","pageLinkable":true,"passageId":candidate["passageId"],"marker":candidate["marker"],"origin":"fulltext-candidate"});
    let saved = f.core.call("citations.context.save", record.clone()).unwrap()["context"].clone();
    assert_eq!((text(&saved, "attachmentKey"), text(&saved, "section"), text(&saved, "origin"), text(&saved, "classification")), (A, "1. Introduction", "fulltext-candidate", "unknown"));
    // Whether the page may be opened follows from the passage, not from what the caller claims.
    let listed = |core: &Core| core.call("citations.context.list", json!({"targetPaperId":target["id"]})).unwrap()["items"][0].clone();
    assert_eq!((text(&listed(&f.core), "pageStatus"), listed(&f.core)["pageLinkable"].as_bool(), listed(&f.core)["passageId"].clone()), ("parser-page-unverified", Some(false), candidate["passageId"].clone()));
    assert!(f.core.call("citations.context.suggest", json!({"id":saved["id"],"classification":"supporting","rationale":""})).is_err());
    assert!(f.core.call("citations.context.suggest", json!({"id":saved["id"],"classification":"proves","rationale":"x"})).is_err());
    let suggested = f.core.call("citations.context.suggest", json!({"id":saved["id"],"classification":"supporting","rationale":"句中写明校准强度与文献值一致","model":"fake-model","route":"agent"})).unwrap()["context"].clone();
    assert_eq!((text(&suggested["suggestion"], "status"), text(&suggested, "classification")), ("pending-human-review", "unknown"));
    let pair = json!({"sourcePaperId":source,"targetPaperId":target["id"]});
    assert_eq!(f.core.call("citations.classification", pair.clone()).unwrap()["classification"], "unknown");
    assert!(f.core.call("citations.context.classify", json!({"id":saved["id"],"classification":"supporting","confirmed":true,"adoptSuggestion":true})).is_err());
    // After a person verified the passage, the suggestion can be adopted, by that person.
    record["id"] = saved["id"].clone();
    record["verification"] = json!("verified");
    record["confirmed"] = json!(true);
    let verified = f.core.call("citations.context.save", record.clone()).unwrap()["context"].clone();
    assert!(verified["suggestion"].is_object() && verified["verifiedAt"].is_string());
    assert_eq!((text(&listed(&f.core), "pageStatus"), listed(&f.core)["pageLinkable"].as_bool()), ("human-verified", Some(true)));
    let classified = f.core.call("citations.context.classify", json!({"id":saved["id"],"classification":"supporting","confirmed":true,"adoptSuggestion":true})).unwrap()["context"].clone();
    assert_eq!((text(&classified, "classificationMethod"), text(&classified["suggestion"], "status")), ("human-context-review", "adopted-by-human"));
    assert!(text(&classified, "classificationBasis").starts_with("采纳模型建议"));
    let overview = f.core.call("citations.overview", json!({"paperId":target["id"]})).unwrap();
    assert_eq!((overview["incoming"][0]["paperId"].clone(), text(&overview["incoming"][0], "classification"), overview["counts"]["incoming"]["supporting"].as_u64()), (json!(source), "supporting", Some(1)));
    assert_eq!(f.core.call("citations.overview", json!({"paperId":source})).unwrap()["counts"]["outgoing"]["supporting"], 1);
    // Changing the wording withdraws both the classification and the suggestion made for it.
    record["quote"] = json!("The calibrated strength agrees with the values reported in [2, 3].");
    record["verification"] = json!("pending");
    let edited = f.core.call("citations.context.save", record).unwrap()["context"].clone();
    assert!(edited["suggestion"].is_null() && edited["classification"] == "unknown");
    assert_eq!(f.core.call("citations.classification", pair).unwrap()["classification"], "unknown");
    assert!(f.core.call("citations.context.delete", json!({"id":saved["id"]})).is_err());
    f.core.call("citations.context.delete", json!({"id":saved["id"],"confirmed":true})).unwrap();
    let after = f.core.call("citations.overview", json!({"paperId":target["id"]})).unwrap();
    assert_eq!((after["counts"]["incoming"]["unknown"].as_u64(), after["incoming"][0]["contextCount"].as_u64()), (Some(1), Some(0)));
}

#[test]
fn a_waiting_run_does_not_block_the_workspace_and_an_interrupted_one_keeps_its_rounds() {
    let (temp, core, oa, _cr) = research_core();
    let started = core.call("discovery.iterative.start", json!({"question":"calibration","plan":two_queries(),"budget":{"queriesPerRound":1}})).unwrap();
    let run_id = text(&started, "runId").to_string();
    assert_eq!(started["state"], "waiting");
    // Between rounds nothing is executing: the workspace may be switched or closed.
    assert_eq!(core.busy().unwrap(), false);
    assert_eq!(core.call("discovery.iterative.round", json!({"runId":run_id})).unwrap()["state"], "waiting");
    assert_eq!(core.call("discovery.status", json!({"runId":run_id})).unwrap()["state"], "waiting");
    assert_eq!(core.busy().unwrap(), false);
    // While a round is executing, a second round and closing the run are both refused.
    core.db.lock().unwrap().execute("UPDATE discovery_runs SET state='running' WHERE id=?1", [&run_id]).unwrap();
    assert_eq!(core.busy().unwrap(), true);
    let before = oa.seen.lock().unwrap().len();
    assert!(core.call("discovery.iterative.round", json!({"runId":run_id})).unwrap_err().contains("上一轮仍在执行"));
    assert!(core.call("discovery.iterative.finish", json!({"runId":run_id})).unwrap_err().contains("上一轮仍在执行"));
    assert_eq!(oa.seen.lock().unwrap().len(), before);
    // The executing process is gone: the next open marks the run interrupted and keeps round 1.
    core.db.lock().unwrap().execute("UPDATE discovery_runs SET data=json_remove(data,'$.ownerPid') WHERE id=?1", [&run_id]).unwrap();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(reopened.call("discovery.status", json!({"runId":run_id})).unwrap()["state"], "interrupted");
    assert_eq!(reopened.busy().unwrap(), false);
    assert_eq!(reopened.call("discovery.iterative.round", json!({"runId":run_id})).unwrap()["stop"]["reason"], "not-running");
    let closed = reopened.call("discovery.iterative.finish", json!({"runId":run_id})).unwrap();
    assert_eq!((text(&closed, "state"), text(&closed["stop"], "reason"), closed["rounds"].as_array().unwrap().len(), closed["items"].as_array().unwrap().len()), ("interrupted", "interrupted", 1, 4));
    assert!(closed["coverage"]["reasons"].to_string().contains("中途退出") && fs::read_to_string(text(&closed, "reportPath")).unwrap().contains("各轮记录"));
    // The history can be read without the candidates of every run.
    let history = reopened.call("discovery.history", json!({"summary":true})).unwrap();
    let entry = &history["items"][0];
    assert_eq!((text(entry, "mode"), text(entry, "state"), entry["candidateCount"].as_u64(), entry["rounds"].as_u64(), entry.get("items").is_none()), ("iterative", "interrupted", Some(4), Some(1), true));
    assert_eq!(reopened.call("discovery.history", json!({})).unwrap()["items"][0]["items"].as_array().unwrap().len(), 4);
}

#[test]
fn a_doi_is_one_path_segment_sequence_whatever_characters_it_contains() {
    use crate::discovery::doi_work_path;
    assert_eq!(doi_work_path("10.5555/synthetic-strength-2026"), "works/https://doi.org/10.5555/synthetic-strength-2026");
    assert_eq!(doi_work_path("10.5555/(TEST)0000-0000(20261231)01:2<ABC::XYZ-123456>9.8.AB;1-2"), "works/https://doi.org/10.5555/(TEST)0000-0000(20261231)01:2%3CABC::XYZ-123456%3E9.8.AB;1-2");
    let (_temp, core) = core();
    let url = core.scholarly_url("OpenAlex", &doi_work_path("10.1/a?b#c d")).unwrap();
    assert_eq!((url.path(), url.query(), url.fragment()), ("/works/https://doi.org/10.1/a%3Fb%23c%20d", None, None));
    assert_eq!(url.host_str(), Some("api.openalex.org"));
}

#[test]
fn a_paper_stays_known_by_its_real_openalex_record_when_a_duplicate_record_appears() {
    let (_temp, core, oa, _cr) = research_core();
    // One result list holds the article and an empty duplicate record of it.
    let run = core.call("discovery.iterative.run", json!({"question":"x","plan":{"queries":["composite strength calibration"]},"budget":{"maxRounds":2,"queriesPerRound":1,"seedsPerRound":1,"perQuery":5}})).unwrap();
    let rounds = run["rounds"].as_array().unwrap();
    let first = &rounds[0]["attempts"][0];
    assert_eq!((first["hits"].as_u64(), first["new"].as_u64(), first["duplicates"].as_u64()), (Some(2), Some(1), Some(1)));
    let id = stored_id(&core, "10.1/a");
    let facts = core.work_of(&id).unwrap();
    assert_eq!((text(&facts, "openalexId"), facts["referencedWorks"].as_array().unwrap().len(), facts["otherRecords"].clone()), ("W1", 2, json!(["W77"])));
    // The duplicate's year and empty citation count did not replace the article's.
    let paper = core.paper(&id).unwrap();
    assert_eq!((paper["year"].as_i64(), paper["citationCount"].as_u64(), text(&paper, "openalexId")), (Some(2024), Some(50), "https://openalex.org/W1"));
    assert_eq!(run["items"][0]["year"], 2024);
    // Citation expansion therefore starts from the record that has references and citations.
    assert_eq!(text(&rounds[1], "kind"), "citations");
    let expansion: Vec<(String, Option<u64>)> = rounds[1]["attempts"].as_array().unwrap().iter().map(|a| (text(a, "direction").to_string(), a["new"].as_u64())).collect();
    assert_eq!(expansion, [("references".to_string(), Some(2)), ("citing".to_string(), Some(2))]);
    let requests = oa.seen.lock().unwrap().join("\n");
    assert!(requests.contains("filter=cites%3AW1&") && !requests.contains("cites%3AW77"), "{requests}");
    // Looking the paper up again goes to that record too.
    core.call("graph.expand", json!({"paperId":id,"limit":5,"direction":"references"})).unwrap();
    assert!(oa.seen.lock().unwrap().iter().any(|request| request.starts_with("GET /works/W1 ")));
    // The other order: the duplicate is seen first, and the article then takes its place.
    core.call("discovery.search", json!({"query":"laminate stiffness updating","limit":5})).unwrap();
    let later = stored_id(&core, "10.1/d");
    let facts = core.work_of(&later).unwrap();
    assert_eq!((text(&facts, "openalexId"), facts["otherRecords"].clone()), ("W4", json!(["W78"])));
    assert_eq!(core.paper(&later).unwrap()["year"], 2024);
    // A reference that points at the duplicate record still reaches the paper.
    let citing = core.save_paper(json!({"title":"A paper that cites the repository copy"})).unwrap();
    core.save_work(text(&citing, "id"), &json!({"openalexId":"W500","referencedWorks":["W77"],"referencesKnown":true})).unwrap();
    let linked = core.call("graph.facts", json!({"paperIds":[citing["id"], id]})).unwrap();
    assert_eq!((linked["edges"][0]["source"].clone(), linked["edges"][0]["target"].clone(), linked["edges"].as_array().unwrap().len()), (citing["id"].clone(), json!(id), 1));
}

#[test]
fn a_record_without_a_title_is_skipped_and_does_not_fail_the_search() {
    let (_temp, core) = core();
    let titled = work("W1", "Bayesian calibration of composite strength", "10.1/a", 50, &[], &[]);
    let untitled = json!({"id":"https://openalex.org/W9","doi":null,"display_name":null,"publication_year":2020});
    let service = serve(move |request| {
        let (_, query) = target_of(request);
        if query.contains_key("search") {
            (200, json!({"meta":{"count":2},"results":[untitled, titled]}).to_string())
        } else {
            (200, json!({"message":{"total-results":0,"items":[]}}).to_string())
        }
    });
    core.call("settings.set", json!({"key":"discoveryOpenAlexUrl","value":service.url})).unwrap();
    core.call("settings.set", json!({"key":"discoveryCrossrefUrl","value":service.url})).unwrap();
    let found = core.call("discovery.search", json!({"query":"composite strength","limit":5})).unwrap();
    assert_eq!((text(&found, "state"), found["items"].as_array().unwrap().len()), ("completed", 1));
    assert_eq!((found["sources"][0]["count"].as_u64(), found["sources"][0]["unusable"].as_u64()), (Some(2), Some(1)));
}
