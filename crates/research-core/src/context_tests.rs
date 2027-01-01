//! Agent context: scope, attachment isolation, degradation and budgets.

use super::attachment_tests::{cache as legacy_cache, fixture as legacy_fixture, paragraphs, Fixture};
use super::*;

const A: &str = "ATTACHA1";
const B: &str = "ATTACHB1";
const C: &str = "ATTACHC1";

#[test]
fn old_library_abstract_is_not_context_or_a_ready_matrix_task() {
    let f = fixture();
    let id = text(&f.paper, "id");
    f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    let mut old_paper = f.core.paper(id).unwrap();
    old_paper["abstract"] = json!("Synthetic calibration and independent validation.");
    old_paper["libraryIdentity"] = json!("zotero:OTHER001:user");
    f.core.db.lock().unwrap().execute("UPDATE papers SET metadata=?1 WHERE id=?2", params![old_paper.to_string(),id]).unwrap();
    let context = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"papers","items":[id]}})).unwrap();
    assert_eq!(context["sources"][0]["level"], "none");
    assert_eq!(context["sources"][0]["cause"], "source-library-mismatch");
    assert!(text(&context["sources"][0], "reason").contains("此前绑定"));
    assert!(context["items"].as_array().unwrap().is_empty());
    assert!(!context.to_string().contains("Synthetic calibration"));
    let local = f.core.save_paper(json!({"title":"Synthetic local abstract","abstract":"Synthetic calibration and independent validation."})).unwrap();
    let prepared = f.core.call("evidence.ai.prepare", json!({"papers":[id,local["id"]],"fields":["校准与验证"]})).unwrap();
    assert_eq!(prepared["tasks"][0]["state"], "no-source");
    assert_eq!(prepared["tasks"][1]["state"], "ready");
    assert_eq!(prepared["tasks"][1]["level"], "metadata-abstract");
    assert_eq!(f.core.paper(id).unwrap(), old_paper);
}

#[test]
fn a_library_change_first_observed_by_children_cannot_fall_back_to_old_abstract() {
    assert_children_identity_refusal(200, Some("INSTANCEBBBB"), true);
    assert_children_identity_refusal(200, Some("INSTANCEBBBB"), false);
}

#[test]
fn a_children_412_without_a_valid_server_header_cannot_fall_back_to_old_abstract() {
    for header in [None, Some("invalid server identity")] {
        assert_children_identity_refusal(412, header, true);
        assert_children_identity_refusal(412, header, false);
    }
}

#[test]
fn a_probe_412_without_a_valid_server_header_is_not_an_offline_source() {
    for header in [None, Some("invalid server identity")] {
        for document in [false, true] {
            let f = fixture();
            let id = text(&f.paper, "id");
            *f.zotero.server_id.lock().unwrap() = Some("INSTANCEAAAA".into());
            let first = f.core.call("library.attachments", json!({"paperId":id})).unwrap();
            let mut paper = f.core.paper(id).unwrap();
            paper["libraryIdentity"] = first["libraryIdentity"].clone();
            paper["abstract"] = json!("Synthetic calibration from the previous library.");
            f.core.db.lock().unwrap().execute("UPDATE papers SET metadata=?1 WHERE id=?2", params![paper.to_string(),id]).unwrap();
            let cached = f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap();
            assert_eq!(f.core.source_library(&paper).unwrap(), "zotero:INSTANCEAAAA:user");
            let request_start = f.zotero.requests.lock().unwrap().len();
            *f.zotero.next_probe_response.lock().unwrap() = Some((412, header.map(str::to_string)));
            let response = if document {
                f.core.call("context.document", json!({"paperId":id,"attachmentKey":A})).unwrap()
            } else {
                f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A}})).unwrap()
            };
            let source = if document { &response } else { &response["sources"][0] };
            assert_eq!(source["level"], "none");
            assert_eq!(source["cause"], "source-library-mismatch");
            assert!(text(source, "reason").contains("Zotero库身份"));
            assert!(source["snapshot"].is_null());
            assert!(source["sourceSnapshot"].is_null());
            assert!(!response.to_string().contains("Synthetic calibration from"));
            if document { assert_eq!(response["abstract"], ""); assert!(response["sections"].as_array().unwrap().is_empty()); }
            else { assert!(response["items"].as_array().unwrap().is_empty()); }
            assert_eq!(f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap(), cached);
            assert_eq!(f.core.paper(id).unwrap(), paper);
            assert_eq!(f.core.source_library(&paper).unwrap(), "zotero:INSTANCEAAAA:user");
            let requests = f.zotero.requests.lock().unwrap();
            assert_eq!(requests.len() - request_start, 1);
            assert!(requests[request_start].starts_with("/api/users/0/items/top?limit=1"));
            assert!(requests[request_start].ends_with("#server-id=INSTANCEAAAA"));
            assert!(f.zotero.next_probe_response.lock().unwrap().is_none());
        }
    }
}

fn assert_children_identity_refusal(status: u16, header: Option<&str>, stale_listing: bool) {
    let f = fixture();
    let id = text(&f.paper, "id");
    *f.zotero.server_id.lock().unwrap() = Some("INSTANCEAAAA".into());
    let first = f.core.call("library.attachments", json!({"paperId":id})).unwrap();
    let mut paper = f.core.paper(id).unwrap();
    paper["libraryIdentity"] = first["libraryIdentity"].clone();
    paper["abstract"] = json!("Synthetic calibration from the previous library.");
    f.core.db.lock().unwrap().execute("UPDATE papers SET metadata=?1 WHERE id=?2", params![paper.to_string(),id]).unwrap();
    if stale_listing {
        f.core.db.lock().unwrap().execute("UPDATE attachments SET cached_at='2000-01-01T00:00:00.000Z' WHERE paper_id=?1", [id]).unwrap();
    }
    let cached = f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap();
    assert_eq!(f.core.source_library(&paper).unwrap(), "zotero:INSTANCEAAAA:user");
    let request_start = f.zotero.requests.lock().unwrap().len();
    *f.zotero.next_children_response.lock().unwrap() = Some((status, header.map(str::to_string)));
    let context = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A}})).unwrap();
    assert_eq!(context["sources"][0]["level"], "none");
    assert_eq!(context["sources"][0]["cause"], "source-library-mismatch");
    assert!(text(&context["sources"][0], "reason").contains("Zotero库身份"));
    assert!(context["sources"][0]["snapshot"].is_null());
    assert!(context["sources"][0]["sourceSnapshot"].is_null());
    assert!(context["items"].as_array().unwrap().is_empty());
    assert!(!context.to_string().contains("Synthetic calibration from"));
    assert_eq!(f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", id).unwrap(), cached);
    let requests = f.zotero.requests.lock().unwrap();
    let requests = &requests[request_start..];
    assert!(requests[0].starts_with("/api/users/0/items/top?limit=1"));
    assert!(requests[0].ends_with("#server-id=INSTANCEAAAA"));
    assert!(requests.iter().skip(1).any(|request| request.contains("/children") && request.ends_with("#server-id=INSTANCEAAAA")));
    assert!(f.zotero.next_children_response.lock().unwrap().is_none());
}

// Retrieval fixtures explicitly record the parser's synthetic input file hash. Tests of
// unverified caches and actual PDF wording use separate fixtures and assertions.
fn declare_input_hash(root: &Path, dir: &Path, key: &str) {
    let storage=root.parent().unwrap().join("zotero-data/storage").join(key);
    if let Some(path)=fs::read_dir(storage).ok().and_then(|mut entries|entries.find_map(|entry|entry.ok().map(|entry|entry.path()))) {
        let mut mapping:Value=serde_json::from_slice(&fs::read(dir.join("_llm_source.json")).unwrap()).unwrap();
        mapping["contentSha256"]=json!(hash(&fs::read(path).unwrap()));
        fs::write(dir.join("_llm_source.json"),mapping.to_string()).unwrap();
    }
}
fn fixture() -> Fixture {
    let fixture=legacy_fixture();
    for (dir,key) in [("101",A),("102",B)] {declare_input_hash(&fixture.caches,&fixture.caches.join(dir),key);}
    fixture
}
fn cache(root: &Path, dir: &str, key: &str, parent: &str, texts: &[String], pages: usize, parsed_at: &str) -> PathBuf {
    let path=legacy_cache(root,dir,key,parent,texts,pages,parsed_at);
    declare_input_hash(root,&path,key);
    path
}

fn selection_input(f: &Fixture, key: &str, page: u64, quote: &str) -> Value {
    let loaded = f.core.call("reader.load", json!({"paperId":f.paper["id"],"attachmentKey":key})).unwrap();
    json!({"paperId":f.paper["id"],"attachmentKey":key,"attachmentSha256":loaded["sha256"],"sourceSnapshot":loaded["sourceSnapshot"],"page":page,"quote":quote})
}

fn quotes(context: &Value) -> Vec<String> {
    context["items"].as_array().unwrap().iter().map(|i| text(i, "quote").to_string()).collect()
}
fn references(context: &Value) -> Vec<String> {
    context["items"].as_array().unwrap().iter().map(|i| text(i, "reference").to_string()).collect()
}
/// A second paper with a single PDF and its own cache, in the same collection.
fn second_paper(f: &Fixture) -> Value {
    let key = "PAPER002";
    let data_dir = f.temp.path().join("zotero-data");
    fs::create_dir_all(data_dir.join("storage/ATTACHD1")).unwrap();
    fs::write(data_dir.join("storage/ATTACHD1/second.pdf"), super::attachment_tests::pdf("second", 3)).unwrap();
    f.zotero.items.lock().unwrap().extend([
        json!({"key":key,"version":1,"data":{"itemType":"journalArticle","title":"Second paper","abstractNote":"Second abstract.","collections":["COLL1234"]}}),
        json!({"key":"ATTACHD1","version":1,"data":{"itemType":"attachment","parentItem":key,"title":"second.pdf","filename":"second.pdf","contentType":"application/pdf"}}),
    ]);
    cache(&f.caches, "201", "ATTACHD1", key, &paragraphs("SECOND", 8), 3, "2030-01-01T00:00:00Z");
    f.core.mineru_invalidate();
    f.core.save_paper(json!({"key":key,"title":"Second paper","abstract":"Second abstract.","source":"zotero-local-api"})).unwrap()
}
/// Replaces the parsed content of attachment A by a long paper: five sections over ten
/// pages, about 150,000 characters, followed by references.
fn long_document(f: &Fixture) -> usize {
    let sentence = |tag: &str, n: usize| format!("{tag} paragraph {n} reports the heteroscedastic calibration of composite wing structures under uncertainty, with a prior, a likelihood, a validation set and the observed error for case {n}. ");
    let mut blocks = vec![json!({"type":"text","text":"Abstract","text_level":2,"page_idx":0}), json!({"type":"text","text":sentence("ABSTRACT", 0).repeat(3),"page_idx":0})];
    let mut total = sentence("ABSTRACT", 0).repeat(3).trim().chars().count();
    for (heading, tag, pages) in [("1. Introduction", "INTRO", 0..2), ("2. Methodology", "METHOD", 2..5), ("3. Results and discussion", "RESULT", 5..9), ("4. Conclusions", "CONCLUSION", 9..10)] {
        blocks.push(json!({"type":"text","text":heading,"text_level":2,"page_idx":pages.start}));
        for page in pages {
            for n in 0..(if tag == "CONCLUSION" { 2 } else { 16 }) {
                let body = sentence(tag, page * 100 + n).repeat(5);
                total += body.trim().chars().count();
                blocks.push(json!({"type":"text","text":body,"page_idx":page}));
            }
        }
        if tag == "METHOD" {
            blocks.push(json!({"type":"image","image_caption":["Fig. 2. Calibration workflow."],"page_idx":3}));
        }
    }
    blocks.push(json!({"type":"text","text":"References","text_level":2,"page_idx":9}));
    blocks.push(json!({"type":"ref_text","text":"[1] A reference about calibration.","page_idx":9}));
    blocks.push(json!({"type":"text","text":"Declaration of competing interest","text_level":2,"page_idx":9}));
    blocks.push(json!({"type":"text","text":"The authors declare that they have no known competing financial interests.","page_idx":9}));
    let dir = f.caches.join("101");
    fs::write(dir.join("content_list.json"), json!(blocks).to_string()).unwrap();
    fs::write(dir.join("full.md"), "# long paper").unwrap();
    f.core.mineru_invalidate();
    total
}

#[test]
fn an_attachment_question_only_ever_sees_that_attachment() {
    let f = fixture();
    let id = &f.paper["id"];
    let context = f.core.call("context.build", json!({"question":"How is the calibration procedure validated?","scope":{"kind":"attachment","paperId":id,"attachmentKey":A}})).unwrap();
    assert_eq!(context["coverage"]["fullTextMineru"], 1);
    assert_eq!(context["sources"][0]["attachmentKey"], A);
    assert_eq!(context["sources"][0]["retrieval"], "lexical-bm25");
    let found = quotes(&context);
    assert_eq!(found.len(), 4);
    assert!(found.iter().all(|q| q.starts_with("ORIGINAL")), "{found:?}");
    assert!(context["items"].as_array().unwrap().iter().all(|i| i["attachmentKey"] == A && i["level"] == "fulltext-mineru" && i["pageLinkable"] == false));
    assert_eq!(context["items"][0]["reference"], "E1");
    // The translation is a different source with its own cache.
    let other = f.core.call("context.build", json!({"question":"calibration procedure","scope":{"kind":"attachment","paperId":id,"attachmentKey":B}})).unwrap();
    assert!(quotes(&other).iter().all(|q| q.starts_with("TRANSLATED")));
    // No cache and no text layer: the abstract is used and labelled as an abstract.
    let supplement = f.core.call("context.build", json!({"question":"calibration procedure","scope":{"kind":"attachment","paperId":id,"attachmentKey":C}})).unwrap();
    assert_eq!(supplement["sources"][0]["level"], "none");
    assert!(text(&supplement["sources"][0], "reason").contains("没有可用全文"));
    assert!(supplement["items"].as_array().unwrap().is_empty());
    assert_eq!(supplement["partialCoverage"], true);
}

#[test]
fn a_paper_without_a_chosen_attachment_degrades_to_its_abstract() {
    let f = fixture();
    let id = &f.paper["id"];
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    // Three PDFs and no choice: nothing is picked; the abstract stands in, clearly labelled.
    let context = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"papers","items":[id]}})).unwrap();
    let source = &context["sources"][0];
    assert_eq!(source["level"], "metadata-abstract");
    assert!(text(source, "reason").contains("3 个可打开的 PDF"));
    assert_eq!(source["candidates"].as_array().unwrap().len(), 3);
    assert_eq!(context["items"][0]["level"], "metadata-abstract");
    assert_eq!(context["items"][0]["pageStatus"], "metadata-abstract");
    assert_eq!(context["items"][0]["quote"], "We calibrate a heteroscedastic model.");
    assert_eq!(context["coverage"]["abstractOnly"], 1);
    assert_eq!(context["partialCoverage"], true);
    // With a preferred attachment the same request reads the full text of that attachment.
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"preferred":true})).unwrap();
    let chosen = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"papers","items":[id]}})).unwrap();
    assert_eq!(chosen["sources"][0]["level"], "fulltext-mineru");
    assert_eq!(chosen["sources"][0]["attachmentKey"], A);
    // Excluding it removes it from the context without touching the index.
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"contextExcluded":true})).unwrap();
    let excluded = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"papers","items":[id]}})).unwrap();
    assert_eq!(excluded["sources"][0]["level"], "excluded");
    assert!(excluded["items"].as_array().unwrap().is_empty());
    assert_eq!(excluded["coverage"]["excluded"], 1);
}

#[test]
fn chinese_questions_are_expanded_and_unmatched_ones_fall_back_to_structure() {
    let f = fixture();
    let id = &f.paper["id"];
    let scope = json!({"kind":"attachment","paperId":id,"attachmentKey":A});
    let chinese = f.core.call("context.build", json!({"question":"这篇文献的标定方法是什么？","scope":scope})).unwrap();
    assert_eq!(chinese["retrieval"]["expanded"][0]["term"], "方法");
    assert!(chinese["retrieval"]["terms"].as_array().unwrap().contains(&json!("calibration")));
    assert_eq!(chinese["sources"][0]["retrieval"], "lexical-bm25");
    assert!(!chinese["items"].as_array().unwrap().is_empty());
    // Nothing lexical to search for: the opening passages are used and reported as such.
    let vague = f.core.call("context.build", json!({"question":"讲了什么？","scope":scope})).unwrap();
    assert!(vague["retrieval"]["terms"].as_array().unwrap().is_empty());
    assert_eq!(vague["sources"][0]["retrieval"], "structure-fallback");
    assert_eq!(vague["items"].as_array().unwrap().len(), 3);
    assert!(text(&vague["items"][0], "quote").starts_with("ORIGINAL aerodynamic study 0"));
    // The user's own selection always leads the context.
    let selected = f.core.call("context.build", json!({"question":"calibration","scope":scope,"selection":selection_input(&f,A,2,"selected sentence")})).unwrap();
    assert_eq!(selected["items"][0]["reference"], "S1");
    assert_eq!(selected["items"][0]["pageLinkable"], true);
    assert_eq!(selected["items"][1]["reference"], "E1");
}

#[test]
fn budgets_give_every_paper_coverage_before_any_paper_gets_more() {
    let f = fixture();
    let first = text(&f.paper, "id").to_string();
    f.core.call("attachments.set", json!({"paperId":first,"attachmentKey":A,"preferred":true})).unwrap();
    // A second paper with one PDF.
    let second_key = "PAPER002";
    let data_dir = f.temp.path().join("zotero-data");
    fs::create_dir_all(data_dir.join("storage/ATTACHD1")).unwrap();
    fs::write(data_dir.join("storage/ATTACHD1/second.pdf"), super::attachment_tests::pdf("second", 3)).unwrap();
    f.zotero.items.lock().unwrap().extend([
        json!({"key":second_key,"version":1,"data":{"itemType":"journalArticle","title":"Second paper","abstractNote":"Second abstract.","collections":["COLL1234"]}}),
        json!({"key":"ATTACHD1","version":1,"data":{"itemType":"attachment","parentItem":second_key,"title":"second.pdf","filename":"second.pdf","contentType":"application/pdf"}}),
    ]);
    cache(&f.caches, "201", "ATTACHD1", second_key, &paragraphs("SECOND", 8), 3, "2030-01-01T00:00:00Z");
    f.core.mineru_invalidate();
    let second = f.core.save_paper(json!({"key":second_key,"title":"Second paper","abstract":"Second abstract.","source":"zotero-local-api"})).unwrap();
    let ids = json!([first, second["id"], first]);
    let context = f.core.call("context.build", json!({"question":"calibration procedure","scope":{"kind":"papers","items":ids},"perPaper":4})).unwrap();
    assert_eq!(context["scope"]["requested"], 3);
    assert_eq!(context["sources"].as_array().unwrap().len(), 2);
    let items = context["items"].as_array().unwrap();
    assert_eq!(items.len(), 8);
    // Round-robin: the first two passages come from different papers.
    assert_ne!(items[0]["paperId"], items[1]["paperId"]);
    assert_eq!(items[1]["paperTitle"], "Second paper");
    let tight = f.core.call("context.build", json!({"question":"calibration procedure","scope":{"kind":"papers","items":ids},"perPaper":4,"maxCharacters":2000})).unwrap();
    assert!(tight["characters"].as_u64().unwrap() <= 2000);
    assert!(!tight["omitted"].as_array().unwrap().is_empty());
    assert_eq!(tight["partialCoverage"], true);
    let covered: std::collections::HashSet<&str> = tight["items"].as_array().unwrap().iter().map(|i| text(i, "paperId")).collect();
    assert_eq!(covered.len(), 2, "both papers keep at least one passage under a tight budget");
    // Collection scope finds both papers through Zotero; library scope uses existing indexes.
    let collection = f.core.call("context.build", json!({"question":"calibration procedure","scope":{"kind":"collection","collectionKey":"COLL1234"}})).unwrap();
    assert_eq!(collection["coverage"]["sources"], 2);
    assert_eq!(collection["coverage"]["fullText"], 2);
    let library = f.core.call("context.build", json!({"question":"calibration procedure","scope":{"kind":"library"}})).unwrap();
    assert_eq!(library["coverage"]["sources"], 2);
    assert!(text(&library["scope"], "note").contains("未索引的文献不在范围内"));
    assert!(f.core.call("context.build", json!({"question":"x","scope":{"kind":"everything"}})).is_err());
}

#[test]
fn document_context_is_organised_by_section_within_a_budget() {
    let f = fixture();
    let id = &f.paper["id"];
    let dir = f.caches.join("101");
    let long = |word: &str, n: usize| (0..n).map(|i| format!("{word} sentence {i} about the heteroscedastic calibration of composite structures under uncertainty.")).collect::<Vec<_>>().join(" ");
    let blocks = json!([
        {"type":"text","text":"Abstract","text_level":2,"page_idx":0},
        {"type":"text","text":long("ABSTRACT", 3),"page_idx":0},
        {"type":"text","text":"1. Introduction","text_level":2,"page_idx":0},
        {"type":"text","text":long("INTRO", 30),"page_idx":0},
        {"type":"text","text":"2. Methodology","text_level":2,"page_idx":1},
        {"type":"text","text":long("METHOD", 30),"page_idx":1},
        {"type":"equation","text":"$$y = f(x)$$","page_idx":1},
        {"type":"image","image_caption":["Fig. 1. Framework overview."],"page_idx":1},
        {"type":"text","text":"3. Results and discussion","text_level":2,"page_idx":2},
        {"type":"text","text":long("RESULT", 30),"page_idx":2},
        {"type":"text","text":"4. Conclusions","text_level":2,"page_idx":2},
        {"type":"text","text":long("CONCLUSION", 4),"page_idx":2},
        {"type":"text","text":"References","text_level":2,"page_idx":2},
        {"type":"ref_text","text":"[1] A reference.","page_idx":2},
        {"type":"text","text":"Declaration of competing interest","text_level":2,"page_idx":2},
        {"type":"text","text":long("DECLARATION", 2),"page_idx":2}
    ]);
    fs::write(dir.join("content_list.json"), blocks.to_string()).unwrap();
    fs::write(dir.join("full.md"), "# rewritten").unwrap();
    f.core.mineru_invalidate();
    let document = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A,"maxCharacters":4000})).unwrap();
    assert_eq!(document["level"], "fulltext-mineru");
    assert!(document["characters"].as_u64().unwrap() <= 4000 + 400);
    assert_eq!(document["truncated"], true);
    let sections = document["sections"].as_array().unwrap();
    let by_role = |role: &str| sections.iter().find(|s| s["role"] == role).unwrap().clone();
    // Short sections are complete; long ones share what is left; back matter is left out.
    assert_eq!(by_role("abstract")["complete"], true);
    assert_eq!(by_role("conclusion")["complete"], true);
    assert_eq!(by_role("method")["complete"], false);
    assert!(text(&by_role("method"), "text").starts_with("METHOD sentence 0"));
    assert!(text(&by_role("results"), "text").starts_with("RESULT sentence 0"));
    assert_eq!(by_role("results")["pages"], json!([3]));
    assert_eq!(by_role("results")["pagesLinkable"], false);
    assert!(sections.iter().filter(|s| s["role"] == "back-matter").all(|s| s["included"] == false));
    assert!(!document.to_string().contains("DECLARATION sentence"));
    assert_eq!(document["figures"][0]["caption"], "Fig. 1. Framework overview.");
    // Everything fits in a large budget.
    let whole = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A,"maxCharacters":200000})).unwrap();
    assert_eq!(whole["truncated"], false);
    assert_eq!(whole["characters"], whole["totalCharacters"]);
    // An attachment without full text reports the abstract level instead of pretending.
    // (Opening the detail page is what brings the abstract in from Zotero.)
    assert_eq!(f.core.call("context.document", json!({"paperId":id,"attachmentKey":C})).unwrap()["level"], "none");
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let none = f.core.call("context.document", json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(none["level"], "metadata-abstract");
    assert!(none["sections"].as_array().unwrap().is_empty());
    assert!(text(&none, "notice").contains("摘要级"));
}

#[test]
fn what_an_attachment_question_provides_can_be_traced_to_that_attachment() {
    let f = fixture();
    let id = &f.paper["id"];
    // The reader opened attachment A and extracted its text layer, which confirms the parser pages.
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    let texts = paragraphs("ORIGINAL", 8);
    let loaded = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    let pages: Vec<Value> = (0..3).map(|page| json!({"page":page+1,"text":texts.iter().enumerate().filter(|(i,_)| i % 3 == page).map(|(_,t)| t.as_str()).collect::<Vec<_>>().join("\n")})).collect();
    f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    let context = f.core.call("context.build", json!({"question":"How is fatigue of the wing validated?","scope":{"kind":"attachment","paperId":id,"attachmentKey":A}})).unwrap();
    // The source row names the attachment, the index it was read from and how its pages are trusted.
    let source = &context["sources"][0];
    assert_eq!(context["sources"].as_array().unwrap().len(), 1);
    assert_eq!(source["attachmentKey"], A);
    assert_eq!(source["cause"], "");
    assert_eq!(source["listing"], "zotero-local-api");
    assert_eq!(source["index"]["parser"], "mineru-content-list");
    assert_eq!(source["index"]["pageStatus"], "parser-pages-consistent");
    assert_eq!(source["index"]["chunks"], 9);
    assert_eq!((&source["retrieved"], &source["included"], &source["omitted"]), (&json!(4), &json!(4), &json!(0)));
    // Every passage is a stored passage of exactly that attachment and index version.
    let items = context["items"].as_array().unwrap();
    assert_eq!(references(&context), ["E1", "E2", "E3", "E4"]);
    for item in items {
        assert_eq!(item["attachmentKey"], A);
        assert!(text(item, "id").starts_with(&format!("{}:{A}:mineru:", text(&f.paper, "id"))), "{item}");
        assert_eq!(item["cache"]["fingerprint"], source["index"]["fingerprint"]);
        assert_eq!(item["pageStatus"], "pdf-text-verified");
        assert_eq!(item["pageLinkable"], true);
        assert!(text(item, "quote").starts_with("ORIGINAL"), "{item}");
    }
    // The passage about the asked topic leads, on the physical page the PDF text confirmed.
    assert!(text(&items[0], "quote").starts_with("ORIGINAL fatigue study 3"));
    assert_eq!(items[0]["page"], 1);
    assert_eq!(context["zotero"]["offline"], false);
    assert_eq!(context["scope"]["indexedOnDemand"], true);
    assert_eq!(context["partialCoverage"], false);
    // The same question about the translation never borrows a passage or a page from the original.
    let other = f.core.call("context.build", json!({"question":"How is fatigue of the wing validated?","scope":{"kind":"attachment","paperId":id,"attachmentKey":B}})).unwrap();
    assert!(other["items"].as_array().unwrap().iter().all(|i| i["attachmentKey"] == B && i["pageLinkable"] == false && text(i, "quote").starts_with("TRANSLATED")));
    assert_eq!(other["sources"][0]["index"]["pageStatus"], "parser-page-unverified");
    assert_ne!(other["sources"][0]["index"]["fingerprint"], source["index"]["fingerprint"]);
}

#[test]
fn a_pdf_without_a_parser_cache_is_read_through_its_text_layer() {
    let f = fixture();
    let id = &f.paper["id"];
    let scope = json!({"kind":"attachment","paperId":id,"attachmentKey":C});
    let before = f.core.call("context.build", json!({"question":"stiffness","scope":scope})).unwrap();
    assert_eq!(before["sources"][0]["cause"], "no-fulltext-index");
    assert!(before["sources"][0]["index"].is_null());
    // Opening the supplement in the reader stores its text layer.
    let loaded = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":C})).unwrap();
    let texts = paragraphs("SUPPLEMENT", 6);
    let pages: Vec<Value> = (0..3).map(|page| json!({"page":page+1,"text":texts.iter().enumerate().filter(|(i,_)| i % 3 == page).map(|(_,t)| t.as_str()).collect::<Vec<_>>().join("\n")})).collect();
    f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":C,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    let after = f.core.call("context.build", json!({"question":"stiffness","scope":scope})).unwrap();
    let source = &after["sources"][0];
    assert_eq!(source["level"], "fulltext-pdf-text");
    assert!(text(source, "reason").contains("改用 PDF 文本层"));
    assert_eq!(source["index"]["parser"], "pdfjs-text");
    assert_eq!(source["index"]["fingerprint"], loaded["sha256"]);
    assert_eq!(source["index"]["pageStatus"], "pdf-text-layer");
    let items = after["items"].as_array().unwrap();
    assert!(!items.is_empty());
    assert!(items.iter().all(|i| i["attachmentKey"] == C && i["level"] == "fulltext-pdf-text" && i["pageStatus"] == "pdf-text-layer" && i["pageLinkable"] == true && text(i, "quote").contains("SUPPLEMENT")));
    assert_eq!(after["coverage"]["fullTextPdfLayer"], 1);
}

#[test]
fn a_selection_leads_page_by_page_and_can_be_the_whole_context() {
    let f = fixture();
    let id = &f.paper["id"];
    let mut selection = selection_input(&f,B,2,"first part second part");
    selection["title"] = json!("Probabilistic failure prediction");
    selection["endPage"] = json!(3);
    selection["rects"] = json!([{"x":0.1,"y":0.1,"w":0.5,"h":0.02}]);
    selection["segments"] = json!([{"page":2,"quote":"first part","rects":[{"x":0.1,"y":0.1,"w":0.5,"h":0.02}]},{"page":3,"quote":"second part","rects":[]}]);
    // Only the selection: nothing is retrieved, although attachment A could be indexed.
    let only = f.core.call("context.build", json!({"question":"解释这段","scope":{"kind":"selection"},"selection":selection})).unwrap();
    let items = only["items"].as_array().unwrap();
    assert_eq!(references(&only), ["S1", "S2"]);
    assert_eq!((&items[0]["page"], &items[0]["quote"]), (&json!(2), &json!("first part")));
    assert_eq!((&items[1]["page"], &items[1]["quote"]), (&json!(3), &json!("second part")));
    assert!(items.iter().all(|i| i["paperId"] == *id && i["attachmentKey"] == B && i["pageLinkable"] == true && i["pageStatus"] == "user-selection" && i["level"] == "user-selection" && i.get("rects").is_none() && i.get("segments").is_none()));
    assert_eq!(only["coverage"]["sources"], 0);
    assert_eq!(only["coverage"]["selection"], 2);
    assert_eq!(only["scope"]["kind"], "selection");
    assert_eq!(only["scope"]["indexedOnDemand"], false);
    assert_eq!(only["partialCoverage"], false);
    assert_eq!(only["sources"][0]["level"], "user-selection");
    assert_eq!(only["sources"][0]["attachmentKey"], B);
    let chunks: i64 = f.core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0)).unwrap();
    assert_eq!(chunks, 0, "a selection-only context reads no index");
    assert!(f.core.call("context.build", json!({"question":"解释这段","scope":{"kind":"selection"}})).is_err());
    // With an attachment in scope the selection still comes first; the scope's own source keeps its place.
    let mixed = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A},"selection":selection})).unwrap();
    assert_eq!(references(&mixed), ["S1", "S2", "E1", "E2", "E3", "E4"]);
    assert_eq!(mixed["sources"][0]["attachmentKey"], A);
    assert_eq!(mixed["sources"][1]["level"], "user-selection");
    assert_eq!(mixed["coverage"]["sources"], 1);
    // A selection whose page is not known is quoted but never linked.
    let unpaged = f.core.call("context.build", json!({"question":"x","scope":{"kind":"selection"},"selection":{"paperId":id,"quote":"no page"}})).unwrap();
    assert_eq!(unpaged["items"][0]["pageLinkable"], false);
    assert_eq!(unpaged["items"][0]["pageStatus"], "unknown");
    assert!(unpaged["items"][0]["attachmentKey"].is_null());
    let many: Vec<Value> = (1..=33).map(|page| json!({"page":page,"quote":format!("part {page}")})).collect();
    assert!(f.core.call("context.build", json!({"question":"x","scope":{"kind":"selection"},"selection":{"paperId":id,"segments":many}})).unwrap_err().contains("32"));
}

#[test]
fn task_aspects_are_searched_separately_for_every_paper() {
    let f = fixture();
    let first = text(&f.paper, "id").to_string();
    f.core.call("attachments.set", json!({"paperId":first,"attachmentKey":A,"preferred":true})).unwrap();
    let second = second_paper(&f);
    let scope = json!({"kind":"papers","items":[first, second["id"]]});
    let facets = json!([{"id":"fatigue","label":"疲劳","terms":["fatigue"]},{"id":"damping","label":"阻尼","terms":["damping"]},{"id":"absent","label":"未报告的内容","terms":["zebra"]}]);
    let context = f.core.call("context.build", json!({"question":"比较两篇文献","scope":scope,"facets":facets})).unwrap();
    // Each paper contributes its passage on each aspect, aspect by aspect and paper by paper.
    let found = quotes(&context);
    assert_eq!(found.len(), 4, "{found:?}");
    assert!(found[0].starts_with("ORIGINAL fatigue study 3") && found[1].starts_with("SECOND fatigue study 3"), "{found:?}");
    assert!(found[2].starts_with("ORIGINAL damping study 7") && found[3].starts_with("SECOND damping study 7"), "{found:?}");
    assert_eq!(context["items"][0]["facet"], "fatigue");
    assert_eq!(context["items"][0]["facetLabel"], "疲劳");
    assert_eq!(context["items"][3]["facets"], json!(["damping"]));
    for source in context["sources"].as_array().unwrap() {
        assert_eq!(source["retrieval"], "lexical-bm25");
        assert_eq!(source["facetsMatched"], json!(["fatigue", "damping"]));
        assert_eq!(source["facetsMissing"], json!(["absent"]));
    }
    assert_eq!(context["retrieval"]["perPaper"], 3);
    assert_eq!(context["retrieval"]["perFacet"], 1);
    assert_eq!(context["retrieval"]["facetsSearchedSeparately"], true);
    assert_eq!(context["retrieval"]["facets"][0]["terms"], json!(["fatigue"]));
    // An aspect named in Chinese is searched with the English words full texts use for it.
    let named = f.core.call("context.build", json!({"scope":scope,"facets":["标定方法", {"label":"验证","query":"experiment"}]})).unwrap();
    let terms = named["retrieval"]["facets"][0]["terms"].as_array().unwrap();
    assert!(terms.contains(&json!("calibration")) && terms.contains(&json!("method")), "{terms:?}");
    assert_eq!(named["retrieval"]["facets"][0]["id"], "f1");
    assert!(named["retrieval"]["facets"][1]["terms"].as_array().unwrap().contains(&json!("validation")));
    assert!(!named["items"].as_array().unwrap().is_empty());
    // One passage that answers two aspects is provided once and counts for both.
    let shared = f.core.call("context.build", json!({"scope":{"kind":"attachment","paperId":first,"attachmentKey":A},"facets":[{"id":"a","terms":["fatigue"]},{"id":"b","terms":["fatigue","zebra"]}]})).unwrap();
    assert_eq!(shared["items"].as_array().unwrap().len(), 1);
    assert_eq!(shared["items"][0]["facets"], json!(["a", "b"]));
    assert_eq!(shared["sources"][0]["facetsMatched"], json!(["a", "b"]));
    // Aspects that find nothing at all fall back to the structure of the paper, and say so.
    let nothing = f.core.call("context.build", json!({"scope":{"kind":"attachment","paperId":first,"attachmentKey":A},"facets":[{"id":"x","terms":["zebra"]}]})).unwrap();
    assert_eq!(nothing["sources"][0]["retrieval"], "structure-fallback");
    assert_eq!(nothing["sources"][0]["facetsMissing"], json!(["x"]));
    assert!(f.core.call("context.build", json!({"scope":scope,"facets":[{"id":"same","terms":["a"]},{"id":"same","terms":["b"]}]})).is_err());
    assert!(f.core.call("context.build", json!({"scope":scope,"facets":(0..9).map(|n| json!({"terms":[format!("t{n}")]})).collect::<Vec<_>>()})).is_err());
}

#[test]
fn sources_say_why_they_are_degraded_and_who_excluded_them() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let build = |args: Value| f.core.call("context.build", args).unwrap();
    // Several PDFs and no choice: the cause is machine readable, the candidates are listed.
    let ambiguous = build(json!({"question":"calibration","scope":{"kind":"papers","items":[id]}}));
    assert_eq!(ambiguous["sources"][0]["cause"], "attachment-ambiguous");
    assert_eq!(ambiguous["sources"][0]["candidates"].as_array().unwrap().len(), 3);
    assert_eq!(ambiguous["sources"][0]["retrieved"], 1);
    // An attachment that is chosen but has neither a parser cache nor a text index.
    let supplement = build(json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":C}}));
    assert_eq!(supplement["sources"][0]["cause"], "no-fulltext-index");
    assert_eq!(supplement["sources"][0]["level"], "metadata-abstract");
    assert_eq!(supplement["sources"][0]["attachmentKey"], C);
    // An attachment key that is not in the paper.
    let missing = build(json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":"MISSING9"}}));
    assert_eq!(missing["sources"][0]["cause"], "attachment-not-found");
    // Left out for one request only: by reference, by bare key, or the whole paper.
    for excluded in [json!([{"paperId":id,"attachmentKey":A}]), json!([A]), json!([format!("{id}::{A}")])] {
        let once = build(json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A},"excluded":excluded}));
        assert_eq!(once["sources"][0]["level"], "excluded", "{excluded}");
        assert_eq!(once["sources"][0]["cause"], "excluded");
        assert_eq!(once["sources"][0]["excludedBy"], "request");
        assert!(once["items"].as_array().unwrap().is_empty());
        assert_eq!(once["coverage"]["excluded"], 1);
    }
    let second = second_paper(&f);
    let scope = json!({"kind":"papers","items":[{"paperId":id,"attachmentKey":A}, second["id"]]});
    for excluded in [json!([id]), json!([{"paperId":id}])] {
        let paper = build(json!({"question":"calibration","scope":scope,"excluded":excluded}));
        assert_eq!(paper["sources"][0]["level"], "excluded", "{excluded}");
        assert_eq!(paper["sources"][0]["excludedBy"], "request");
        assert_eq!(paper["sources"][1]["level"], "fulltext-mineru");
        assert!(paper["items"].as_array().unwrap().iter().all(|i| i["paperId"] == second["id"]));
    }
    // The next request is not affected, and nothing was stored.
    let again = build(json!({"question":"calibration","scope":scope}));
    assert_eq!(again["sources"][0]["level"], "fulltext-mineru");
    assert!(again["sources"][0]["excludedBy"].is_null());
    // Stored on the attachment by the user: every later request leaves it out.
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"contextExcluded":true})).unwrap();
    let stored = build(json!({"question":"calibration","scope":scope}));
    assert_eq!(stored["sources"][0]["level"], "excluded");
    assert_eq!(stored["sources"][0]["excludedBy"], "setting");
    // A paper the workspace does not know is reported, not skipped.
    let unknown = build(json!({"question":"calibration","scope":{"kind":"papers","items":["zotero-NOPE0000", second["id"]]}}));
    assert_eq!(unknown["sources"][0]["cause"], "paper-not-found");
    assert_eq!(unknown["sources"][0]["level"], "none");
    assert_eq!(unknown["coverage"]["unavailable"], 1);
    assert_eq!(unknown["partialCoverage"], true);
}

#[test]
fn an_unreachable_zotero_is_reported_while_indexed_text_stays_usable() {
    let f = fixture();
    let id = &f.paper["id"];
    // The detail page was opened once, which brought collection membership and abstract in.
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let scope = json!({"kind":"attachment","paperId":id,"attachmentKey":A});
    let online = f.core.call("context.build", json!({"question":"calibration","scope":scope})).unwrap();
    assert_eq!(online["sources"][0]["listing"], "zotero-local-api");
    assert_eq!(online["zotero"]["offline"], false);
    assert!(online["zotero"]["reason"].is_null());
    assert_eq!(online["zotero"]["attachmentListings"]["live"], 1);
    let never_listed = second_paper(&f);
    // Zotero stops answering (here: an error for every request) and the stored attachment
    // list is from an earlier day.
    let down = crate::test_support::serve(|_| (500, "{}".into()));
    let asked = || down.seen.lock().unwrap().len();
    f.core.call("settings.set", json!({"key":"zoteroUrl","value":down.url})).unwrap();
    f.core.db.lock().unwrap().execute("UPDATE attachments SET cached_at='2026-01-01T00:00:00.000Z'", []).unwrap();
    let offline = f.core.call("context.build", json!({"question":"calibration","scope":scope})).unwrap();
    assert_eq!(offline["sources"][0]["listing"], "cache");
    assert_eq!(offline["sources"][0]["listingCachedAt"], "2026-01-01T00:00:00.000Z");
    assert_eq!(offline["zotero"]["offline"], true);
    assert!(text(&offline["zotero"], "reason").contains("Zotero"));
    assert_eq!(offline["zotero"]["attachmentListings"]["cache"], 1);
    assert_eq!(offline["zotero"]["oldestCachedAt"], "2026-01-01T00:00:00.000Z");
    // The evidence itself comes from the workbench index and is unaffected.
    assert_eq!(offline["sources"][0]["level"], "fulltext-mineru");
    assert_eq!(quotes(&offline), quotes(&online));
    assert_eq!(offline["partialCoverage"], false);
    // Zotero was asked once; the stored list and the existing index were used without asking again.
    assert_eq!(asked(), 1);
    // A paper whose attachments were never listed cannot be resolved now, and says why at once.
    let unknown = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"papers","items":[never_listed["id"], {"paperId":id,"attachmentKey":A}]}})).unwrap();
    assert_eq!(unknown["sources"][0]["cause"], "attachment-lookup-failed");
    assert!(text(&unknown["sources"][0], "reason").contains("Zotero 未连接"));
    assert_eq!(unknown["sources"][0]["level"], "metadata-abstract");
    assert_eq!(unknown["sources"][1]["level"], "fulltext-mineru");
    assert_eq!(asked(), 2);
    // A collection can only be listed from the papers already cached; that is a coverage warning.
    let collection = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"collection","collectionKey":"COLL1234"}})).unwrap();
    assert_eq!(collection["zotero"]["offline"], true);
    assert!(!collection["warnings"].as_array().unwrap().is_empty());
    assert_eq!(collection["partialCoverage"], true);
    assert_eq!(collection["sources"][0]["level"], "metadata-abstract");
    assert_eq!(collection["sources"][0]["cause"], "attachment-ambiguous");
    assert_eq!(collection["sources"][0]["listing"], "cache");
    assert_eq!(asked(), 3);
    // Reading the document for a summary works from the index in the same way.
    let document = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(document["level"], "fulltext-mineru");
    assert_eq!(document["listing"], "cache");
    assert_eq!(asked(), 4);
}

#[test]
fn the_library_scope_only_contains_attachments_with_readable_text() {
    let f = fixture();
    let id = &f.paper["id"];
    assert!(f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"library"}})).unwrap_err().contains("还没有任何已建立索引"));
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    // A scanned PDF leaves an index record without any passage.
    let scanned = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":C})).unwrap();
    f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":C,"sha256":scanned["sha256"],"pageCount":3,"pages":[{"page":1,"text":""},{"page":2,"text":" "},{"page":3,"text":""}]})).unwrap();
    let library = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"library"}})).unwrap();
    assert_eq!(library["scope"]["requested"], 1);
    assert_eq!(library["sources"].as_array().unwrap().len(), 1);
    assert_eq!(library["sources"][0]["attachmentKey"], A);
    assert_eq!(library["scope"]["indexedOnDemand"], false);
    assert!(text(&library["scope"], "note").contains("已建立索引的附件 1 个"));
    // B has a cache but was never indexed: a library-wide question does not index it on the side.
    assert!(library["items"].as_array().unwrap().iter().all(|i| i["attachmentKey"] == A));
    let indexed_b: i64 = f.core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM chunks WHERE attachment_key=?1", [B], |r| r.get(0)).unwrap();
    assert_eq!(indexed_b, 0);
}

#[test]
fn a_long_paper_is_never_sent_whole_and_budget_cuts_are_itemised() {
    let f = fixture();
    let id = &f.paper["id"];
    let total = long_document(&f);
    assert!(total > 100_000);
    let scope = json!({"kind":"attachment","paperId":id,"attachmentKey":A});
    // A question: a handful of the most relevant passages, never more than the budget.
    let asked = f.core.call("context.build", json!({"question":"How large is the observed error for case 713?","scope":scope})).unwrap();
    let items = asked["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    assert!(text(&items[0], "quote").contains("case 713"));
    assert_eq!(items[0]["section"], "3. Results and discussion");
    let provided: usize = items.iter().map(|i| text(i, "quote").chars().count()).sum();
    assert!(provided < total / 20, "{provided} of {total}");
    assert!(asked["characters"].as_u64().unwrap() <= 24_000);
    assert!(asked["sources"][0]["index"]["chunks"].as_u64().unwrap() > 100);
    // A tight budget drops passages and says which source lost how many.
    let tight = f.core.call("context.build", json!({"question":"How large is the observed error for case 713?","scope":scope,"perPaper":8,"maxCharacters":2500})).unwrap();
    let kept = tight["items"].as_array().unwrap().len();
    assert!(kept >= 1 && kept < 8);
    assert!(tight["characters"].as_u64().unwrap() <= 2500);
    assert_eq!(tight["sources"][0]["retrieved"], 8);
    assert_eq!(tight["sources"][0]["included"], kept);
    assert_eq!(tight["sources"][0]["omitted"], 8 - kept);
    assert_eq!(tight["omittedSources"][0]["attachmentKey"], A);
    assert_eq!(tight["omittedSources"][0]["omitted"], 8 - kept);
    assert_eq!(tight["omitted"].as_array().unwrap().len(), 8 - kept);
    assert_eq!(tight["omitted"][0]["reason"], "context-budget");
    assert!(tight["omitted"][0]["characters"].as_u64().unwrap() > 0);
    assert_eq!(tight["partialCoverage"], true);
    // Reading the paper for a summary: section by section within the budget, page by page on request.
    let document = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A,"maxCharacters":12000,"includeParts":true})).unwrap();
    assert!(document["totalCharacters"].as_u64().unwrap() > 100_000);
    assert!(document["characters"].as_u64().unwrap() <= 12_000 + 400);
    assert_eq!(document["truncated"], true);
    assert_eq!(document["index"]["parser"], "mineru-content-list");
    assert_eq!(document["figures"][0]["pageLinkable"], false);
    let sections = document["sections"].as_array().unwrap();
    let method = sections.iter().find(|s| s["role"] == "method").unwrap();
    assert_eq!(method["complete"], false);
    for section in sections.iter().filter(|s| s["included"] == true) {
        let parts = section["parts"].as_array().unwrap();
        assert!(!parts.is_empty());
        // The parts are the section text, split where the page changes.
        assert_eq!(parts.iter().map(|p| text(p, "text")).collect::<Vec<_>>().join("\n\n"), text(section, "text"));
        assert_eq!(parts.iter().map(|p| p["characters"].as_u64().unwrap()).sum::<u64>() + 2 * (parts.len() as u64 - 1), text(section, "text").chars().count() as u64);
        assert_eq!(parts.iter().map(|p| p["page"].as_i64().unwrap()).collect::<Vec<_>>(), section["pages"].as_array().unwrap().iter().map(|p| p.as_i64().unwrap()).collect::<Vec<_>>());
        assert!(parts.iter().all(|p| p["pageLinkable"] == false && p["pageStatus"] == "parser-page-unverified"));
    }
    assert!(sections.iter().filter(|s| s["role"] == "back-matter").all(|s| s["included"] == false && s.get("parts").is_none()));
    // Without the request for parts the result keeps its earlier shape.
    let plain = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A,"maxCharacters":12000})).unwrap();
    assert!(plain["sections"].as_array().unwrap().iter().all(|s| s.get("parts").is_none()));
    assert_eq!(plain["characters"], document["characters"]);
}

#[test]
fn section_roles_recognise_letter_spaced_and_chinese_headings() {
    let role = |heading: &str| super::context::section_role(heading).0;
    assert_eq!(role("a b s t r a c t"), "abstract");
    assert_eq!(role("A R T I C L E  I N F O"), "other");
    assert_eq!(role("2. Methodology"), "method");
    assert_eq!(role("4 结果与讨论"), "results");
    assert_eq!(role("References"), "back-matter");
    assert_eq!(super::context::section_role("References").1, 0);
}

#[test]
fn consecutive_equations_keep_shared_definitions_pages_and_budget() {
    let f = fixture();
    let before = "BOUNDARY_SETUP prescribes displacement and traction on the two boundary parts.";
    let after = format!("BOUNDARY_SYMBOLS defines displacement, the normal vector and surface traction. {}", "Each symbol has the same meaning throughout this pair of boundary conditions. ".repeat(28)).trim().to_string();
    let formulas = [r"$$u_M=\hat{u}_M\tag{7}$$", r"$$P_M\cdot N_M=\hat{T}_M\tag{8}$$"];
    let blocks = json!([
        {"type":"text","text":"3. Boundary conditions","text_level":2,"page_idx":0},
        {"type":"text","text":before,"page_idx":0},
        {"type":"equation","text":formulas[0],"page_idx":0},
        {"type":"equation","text":formulas[1],"page_idx":0},
        {"type":"text","text":after,"page_idx":1},
        {"type":"text","text":"4. Unrelated section","text_level":2,"page_idx":1},
        {"type":"text","text":"OTHER_SECTION describes a different experiment and its separate notation.","page_idx":1}
    ]);
    let cache = f.caches.join("101");
    fs::write(cache.join("content_list.json"), blocks.to_string()).unwrap();
    fs::write(cache.join("full.md"), "# synthetic consecutive-equation regression").unwrap();
    f.core.mineru_invalidate();
    let protected = [cache.join("content_list.json"), cache.join("full.md"),
        f.temp.path().join("zotero-data/storage/ATTACHA1/original.pdf")]
        .into_iter().map(|path| { let digest = hash(&fs::read(&path).unwrap()); (path, digest) }).collect::<Vec<_>>();
    let call = |extra: Value| {
        let mut args = json!({"question":"Explain each boundary equation and its symbols.","retrievalIntent":"equations","scope":{"kind":"attachment","paperId":f.paper["id"],"attachmentKey":A},"maxCharacters":48000});
        for (key, value) in extra.as_object().unwrap() { args[key] = value.clone(); }
        f.core.call("context.build", args).unwrap()
    };
    for (index, number) in [7, 8].into_iter().enumerate() {
        let context = call(json!({"equationScope":{"numbers":[number]}}));
        let items = context["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert!(text(item, "quote").contains(before), "equation {number} lost the group's introduction");
        assert!(text(item, "quote").contains(&after), "equation {number} lost the shared symbol definitions");
        assert!(text(item, "quote").contains(formulas[index]));
        assert!(!text(item, "quote").contains(formulas[1 - index]));
        assert!(!text(item, "quote").contains("OTHER_SECTION"));
        assert_eq!(item["equationQuote"], formulas[index]);
        assert_eq!(item["neighbours"].as_array().unwrap().len(), 2);
        assert_eq!(item["equationPage"], 1);
        assert_eq!(item["equationPageLinkable"], false);
        assert!(item["page"].is_null());
        assert_eq!(item["pageLinkable"], false);
        assert_eq!(item["pageStatus"], "equation-neighbourhood-pages-unverified");
        let parts = item["parts"].as_array().unwrap();
        assert_eq!(parts.iter().map(|part| text(part, "quote")).collect::<Vec<_>>().join("\n\n"), text(item, "quote"));
        assert_eq!(parts[0]["page"], 1);
        assert_eq!(parts[2]["page"], 2);
        assert!(parts.iter().all(|part| part["paperId"] == f.paper["id"] && part["attachmentKey"] == A && part["pageLinkable"] == false));
    }
    let tight = call(json!({"maxCharacters":2000}));
    assert!(tight["characters"].as_u64().unwrap() <= 2000);
    assert!(tight["items"].as_array().unwrap().is_empty(), "the shared definitions cannot be silently dropped to fit a formula");
    assert_eq!(tight["sources"][0]["equationCandidates"]["detected"], 2);
    assert_eq!(tight["sources"][0]["equationCandidates"]["omitted"], 2);
    assert_eq!(tight["partialCoverage"], true);
    assert!(tight["warnings"].as_array().unwrap().iter().any(|warning| warning["code"] == "equation-coverage-partial"));
    for (path, expected) in protected { assert_eq!(hash(&fs::read(path).unwrap()), expected); }
}

#[test]
fn equation_neighbours_do_not_borrow_definitions_from_another_section() {
    let f = fixture();
    let own = "OWN_BOUNDARY describes the variables used by the final equation in this section.";
    let blocks = json!([
        {"type":"text","text":"3. Boundary conditions","text_level":2,"page_idx":0},
        {"type":"text","text":own,"page_idx":0},
        {"type":"equation","text":"$$u=0\\tag{9}$$","page_idx":0},
        {"type":"text","text":"4. Unrelated experiment","text_level":2,"page_idx":1},
        {"type":"text","text":"OTHER_DEFINITION belongs only to the next experiment and its different variables.","page_idx":1}
    ]);
    fs::write(f.caches.join("101/content_list.json"), blocks.to_string()).unwrap();
    fs::write(f.caches.join("101/full.md"), "# synthetic section-boundary regression").unwrap();
    f.core.mineru_invalidate();
    let context = f.core.call("context.build", json!({"question":"Explain equation (9).","retrievalIntent":"equations","equationScope":{"numbers":[9]},"scope":{"kind":"attachment","paperId":f.paper["id"],"attachmentKey":A},"maxCharacters":24000})).unwrap();
    let items = context["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert!(text(&items[0], "quote").contains(own));
    assert!(!text(&items[0], "quote").contains("OTHER_DEFINITION"), "next-section text is not a definition of the requested formula");
    assert!(items[0]["neighbours"].as_array().unwrap().iter().all(|part| part["sectionId"] == items[0]["sectionId"]));
}

#[test]
fn a_passage_the_selection_already_covers_is_not_repeated() {
    let f = fixture();
    let id = &f.paper["id"];
    let scope = json!({"kind":"attachment","paperId":id,"attachmentKey":A});
    let passage = paragraphs("ORIGINAL", 8)[3].clone();
    let question = "fatigue calibration procedure";
    let plain = f.core.call("context.build", json!({"question":question,"scope":scope})).unwrap();
    assert_eq!(plain["items"][0]["quote"], passage);
    assert_eq!(plain["retrieval"]["duplicatesDropped"], 0);
    // The user selected exactly that paragraph: it is S1 and is not retrieved a second time.
    let whole = f.core.call("context.build", json!({"question":question,"scope":scope,"selection":selection_input(&f,A,1,&passage)})).unwrap();
    assert_eq!(whole["items"][0]["reference"], "S1");
    assert_eq!(whole["items"].as_array().unwrap().iter().filter(|i| i["quote"] == passage.as_str()).count(), 1);
    assert_eq!(whole["retrieval"]["duplicatesDropped"], 1);
    assert_eq!(whole["sources"][0]["retrieval"], "lexical-bm25");
    assert_eq!(whole["sources"][0]["included"], 4);
    // A selection of a few words keeps the paragraph around it: that is context, not repetition.
    let part = f.core.call("context.build", json!({"question":question,"scope":scope,"selection":selection_input(&f,A,1,"the fatigue heteroscedastic model uses a fatigue Bayesian prior")})).unwrap();
    assert_eq!(part["items"][1]["quote"], passage);
    assert_eq!(part["retrieval"]["duplicatesDropped"], 0);
    // When the selection is the only passage the question matches, the rest of the context
    // comes from the structure of the paper, and is reported as such.
    let only = f.core.call("context.build", json!({"question":"fatigue","scope":scope,"selection":selection_input(&f,A,1,&passage)})).unwrap();
    assert_eq!(only["sources"][0]["retrieval"], "structure-fallback");
    assert_eq!(only["items"].as_array().unwrap().iter().filter(|i| i["quote"] == passage.as_str()).count(), 1);
    assert!(only["sources"][0]["included"].as_u64().unwrap() >= 1);
}

#[test]
fn a_scope_can_be_checked_before_any_question_is_asked() {
    let f = fixture();
    let first = text(&f.paper, "id").to_string();
    f.core.call("paper.detail", json!({"paperId":first})).unwrap();
    let second = second_paper(&f);
    let scope = json!({"kind":"papers","items":[first, second["id"], {"paperId":first,"attachmentKey":C}]});
    // Without a question a normal request is refused; a scope check is not.
    assert!(f.core.call("context.build", json!({"scope":scope})).unwrap_err().contains("请输入问题"));
    let check = f.core.call("context.build", json!({"scope":scope,"sourcesOnly":true})).unwrap();
    assert_eq!(check["sourcesOnly"], true);
    assert!(check["items"].as_array().unwrap().is_empty());
    assert_eq!(check["characters"], 0);
    let sources = check["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 3);
    // Each source is reported at the level a question would read it at, with the reason.
    assert_eq!((&sources[0]["level"], &sources[0]["cause"]), (&json!("metadata-abstract"), &json!("attachment-ambiguous")));
    assert_eq!((&sources[1]["level"], &sources[1]["attachmentKey"]), (&json!("fulltext-mineru"), &json!("ATTACHD1")));
    assert_eq!(sources[1]["index"]["chunks"], 9);
    assert_eq!((&sources[2]["level"], &sources[2]["cause"]), (&json!("metadata-abstract"), &json!("no-fulltext-index")));
    assert!(sources.iter().all(|s| s["included"] == 0 && s["retrieval"] == ""));
    assert_eq!(check["coverage"]["fullText"], 1);
    assert_eq!(check["coverage"]["abstractOnly"], 2);
    assert_eq!(check["coverage"]["withoutEvidence"], 0);
    assert_eq!(check["partialCoverage"], true);
    // The selection is still listed first, and a selection-only scope has nothing to check.
    let with_selection = f.core.call("context.build", json!({"scope":scope,"sourcesOnly":true,"selection":selection_input(&f,A,2,"selected")})).unwrap();
    assert_eq!(references(&with_selection), ["S1"]);
    let selection_only = f.core.call("context.build", json!({"scope":{"kind":"selection"},"sourcesOnly":true,"selection":selection_input(&f,A,2,"selected")})).unwrap();
    assert_eq!(selection_only["sourcesOnly"], false);
    // A full-text scope without problems is not reported as partial by a check.
    let clean = f.core.call("context.build", json!({"scope":{"kind":"attachment","paperId":first,"attachmentKey":A},"sourcesOnly":true})).unwrap();
    assert_eq!(clean["partialCoverage"], false);
    assert_eq!(clean["sources"][0]["level"], "fulltext-mineru");
}

#[test]
fn an_attachment_can_be_chosen_for_one_request_and_duplicates_are_one_source() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let papers = json!({"kind":"papers","items":[id]});
    // Three PDFs and no stored preference: the request itself says which one to read.
    let chosen = f.core.call("context.build", json!({"question":"calibration","scope":papers,"attachmentChoices":[{"paperId":id,"attachmentKey":B}]})).unwrap();
    assert_eq!(chosen["sources"][0]["level"], "fulltext-mineru");
    assert_eq!(chosen["sources"][0]["attachmentKey"], B);
    assert_eq!(chosen["sources"][0]["attachmentChosenBy"], "request");
    assert!(quotes(&chosen).iter().all(|q| q.starts_with("TRANSLATED")));
    // Nothing was stored: the next request is undecided again.
    let again = f.core.call("context.build", json!({"question":"calibration","scope":papers})).unwrap();
    assert_eq!(again["sources"][0]["cause"], "attachment-ambiguous");
    assert!(again["sources"][0]["attachmentChosenBy"].is_null());
    // The choice also applies to papers found through a collection.
    let collection = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"collection","collectionKey":"COLL1234"},"attachmentChoices":[{"paperId":id,"attachmentKey":A}]})).unwrap();
    assert_eq!(collection["sources"][0]["attachmentKey"], A);
    assert_eq!(collection["sources"][0]["level"], "fulltext-mineru");
    // An attachment named by the scope is not overridden by a choice.
    let explicit = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A},"attachmentChoices":[{"paperId":id,"attachmentKey":B}]})).unwrap();
    assert_eq!(explicit["sources"][0]["attachmentKey"], A);
    assert_eq!(explicit["sources"][0]["attachmentChosenBy"], "explicit");
    // Two attachments of one paper without full text are two sources that share one abstract.
    let two = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"papers","items":[{"paperId":id,"attachmentKey":"MISSING9"},{"paperId":id,"attachmentKey":C}]}})).unwrap();
    assert_eq!(two["sources"].as_array().unwrap().len(), 2);
    assert_eq!(two["items"].as_array().unwrap().len(), 1);
    assert_eq!(two["items"][0]["level"], "metadata-abstract");
    assert_eq!((&two["sources"][0]["included"], &two["sources"][1]["included"]), (&json!(1), &json!(0)));
    // A stored preference is reported as such.
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"preferred":true})).unwrap();
    let preferred = f.core.call("context.build", json!({"question":"calibration","scope":papers})).unwrap();
    assert_eq!(preferred["sources"][0]["attachmentChosenBy"], "preferred");
    // The same attachment reached by Zotero key, by paper id and by name is one source.
    let listed = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"papers","items":["PAPER001", id, {"paperId":id,"attachmentKey":A}]}})).unwrap();
    assert_eq!(listed["scope"]["requested"], 3);
    assert_eq!(listed["scope"]["considered"], 1);
    assert_eq!(listed["sources"].as_array().unwrap().len(), 1);
    let found = quotes(&listed);
    assert_eq!(found.len(), 4);
    assert_eq!(found.iter().collect::<std::collections::HashSet<_>>().len(), 4);
}

#[test]
fn chosen_sections_of_a_long_paper_get_the_whole_budget() {
    let f = fixture();
    let id = &f.paper["id"];
    long_document(&f);
    let overview = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A,"maxCharacters":12000})).unwrap();
    let section = |document: &Value, role: &str| document["sections"].as_array().unwrap().iter().find(|s| s["role"] == role).unwrap().clone();
    let method = section(&overview, "method");
    assert_eq!(method["complete"], false);
    assert_eq!(overview["chosenSections"], false);
    assert_eq!(overview["documentCharacters"], overview["totalCharacters"]);
    // Reading only the method section spends the budget there and leaves the rest unread.
    let deep = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A,"maxCharacters":12000,"sectionIds":[method["sectionId"]],"includeParts":true})).unwrap();
    let read = section(&deep, "method");
    assert!(read["characters"].as_u64().unwrap() > method["characters"].as_u64().unwrap() * 2, "{} vs {}", read["characters"], method["characters"]);
    assert!(deep["characters"].as_u64().unwrap() <= 12_000 + 400);
    assert_eq!(deep["chosenSections"], true);
    assert_eq!(deep["totalCharacters"], read["totalCharacters"]);
    assert_eq!(deep["documentCharacters"], overview["documentCharacters"]);
    let others: Vec<&Value> = deep["sections"].as_array().unwrap().iter().filter(|s| s["sectionId"] != method["sectionId"]).collect();
    assert!(others.iter().all(|s| s["included"] == false));
    assert_eq!(section(&deep, "results")["reason"], "not-requested");
    assert_eq!(section(&deep, "back-matter")["reason"], "back-matter");
    assert!(!read["parts"].as_array().unwrap().is_empty());
    // Sections can also be chosen by role; a short one is then read completely.
    let by_role = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A,"maxCharacters":12000,"roles":["conclusion","abstract"]})).unwrap();
    assert_eq!(section(&by_role, "conclusion")["complete"], true);
    assert_eq!(section(&by_role, "abstract")["complete"], true);
    assert_eq!(by_role["truncated"], false);
    assert_eq!(section(&by_role, "method")["included"], false);
    // A choice that matches nothing reads nothing and says what there would have been.
    let nothing = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A,"sectionIds":["no-such-section"]})).unwrap();
    assert_eq!(nothing["characters"], 0);
    assert_eq!(nothing["totalCharacters"], 0);
    assert!(nothing["documentCharacters"].as_u64().unwrap() > 100_000);
}

#[test]
fn body_text_is_provided_before_statements_of_the_back_matter() {
    let f = fixture();
    let id = &f.paper["id"];
    // A paper whose author-contribution statement repeats the words of the question.
    let mut blocks = vec![json!({"type":"text","text":"2. Methodology","text_level":2,"page_idx":0})];
    for body in paragraphs("ORIGINAL", 6) {
        blocks.push(json!({"type":"text","text":body,"page_idx":1}));
    }
    blocks.push(json!({"type":"text","text":"CRediT authorship contribution statement","text_level":2,"page_idx":2}));
    blocks.push(json!({"type":"text","text":"A. Author: Methodology, Validation, Formal analysis. B. Author: Methodology, Validation, Funding acquisition, Writing of the methodology and validation chapters.","page_idx":2}));
    blocks.push(json!({"type":"text","text":"Acknowledgements","text_level":2,"page_idx":2}));
    blocks.push(json!({"type":"text","text":"This work was funded by a doctoral training grant of the research council.","page_idx":2}));
    let dir = f.caches.join("101");
    fs::write(dir.join("content_list.json"), json!(blocks).to_string()).unwrap();
    fs::write(dir.join("full.md"), "# paper").unwrap();
    f.core.mineru_invalidate();
    let scope = json!({"kind":"attachment","paperId":id,"attachmentKey":A});
    let sections = |context: &Value| context["items"].as_array().unwrap().iter().map(|i| text(i, "section").to_string()).collect::<Vec<_>>();
    // The statement matches "methodology validation" best by its wording; the body answers it.
    let asked = f.core.call("context.build", json!({"question":"methodology validation","scope":scope,"perPaper":2})).unwrap();
    assert_eq!(sections(&asked), ["2. Methodology", "2. Methodology"], "{:?}", quotes(&asked));
    // With room left it is still provided, after the body.
    let roomy = f.core.call("context.build", json!({"question":"methodology validation","scope":scope,"perPaper":12})).unwrap();
    let order = sections(&roomy);
    let first_back = order.iter().position(|s| s.starts_with("CRediT")).expect("the statement is not dropped");
    assert!(order[..first_back].iter().all(|s| s == "2. Methodology") && first_back >= 6, "{order:?}");
    // The same holds for an aspect of a task.
    let aspect = f.core.call("context.build", json!({"scope":scope,"facets":[{"id":"method","label":"方法","terms":["methodology","validation"]}],"perFacet":1})).unwrap();
    assert_eq!(sections(&aspect), ["2. Methodology"]);
    // What only the back matter says is found there.
    let funding = f.core.call("context.build", json!({"question":"doctoral training grant","scope":scope})).unwrap();
    assert_eq!(funding["sources"][0]["retrieval"], "lexical-bm25");
    assert_eq!(sections(&funding)[0], "Acknowledgements");
}

fn indexed_original_pdf(f: &Fixture) -> Value {
    let id = &f.paper["id"];
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    let loaded = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    let texts = paragraphs("ORIGINAL", 8);
    let pages: Vec<Value> = (0..3).map(|page| json!({"page":page+1,"text":texts.iter().enumerate().filter(|(i,_)| i % 3 == page).map(|(_,t)| t.as_str()).collect::<Vec<_>>().join("\n")})).collect();
    let indexed = f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    assert_eq!(indexed["pageVerification"]["status"], "pdf-text-verified");
    loaded
}

#[test]
fn a_confirmed_attachment_replacement_uses_current_pdf_text_or_the_abstract() {
    let f = fixture();
    let id = &f.paper["id"];
    let scope = json!({"kind":"attachment","paperId":id,"attachmentKey":A});
    let loaded = indexed_original_pdf(&f);
    // Make the order explicit without relying on a sleep between millisecond timestamps.
    f.core.db.lock().unwrap().execute("UPDATE attachment_index SET indexed_at='2000-01-01T00:00:00.000Z' WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'", params![text(&f.paper, "id"), A]).unwrap();
    fs::write(std::path::Path::new(text(&loaded, "path")), super::attachment_tests::pdf("A different thermal diffusion study", 3)).unwrap();
    let current = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_ne!(current["sha256"], loaded["sha256"]);
    assert!(current["versionChange"].is_object());
    assert_eq!(current["textIndex"]["current"], false);
    // The parser cache has not been regenerated; its unchanged result does not make it
    // current for the new file. The old text layer also belongs to the previous hash.
    assert!(f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap_err().contains("内容哈希"));
    let before = f.core.call("context.build", json!({"question":"thermal diffusion","scope":scope})).unwrap();
    assert_eq!(before["sources"][0]["level"], "metadata-abstract");
    assert_eq!(before["sources"][0]["cause"], "attachment-content-changed");
    assert!(quotes(&before).iter().all(|quote| !quote.contains("ORIGINAL")));
    let document = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(document["level"], "metadata-abstract");
    assert!(document["sections"].as_array().unwrap().is_empty());
    // Explicit section reading can ignore the chat exclusion setting, but cannot ignore
    // the identity of the file the old index was made for.
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"contextExcluded":true})).unwrap();
    let excluded = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(excluded["level"], "metadata-abstract");
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"contextExcluded":false})).unwrap();
    let pages: Vec<Value> = (1..=3).map(|page| json!({"page":page,"text":format!("CURRENT thermal diffusion observation {page} measures heat conduction in a copper slab using infrared sensors. Temperature gradients determine thermal conductivity, while an independent heating cycle confirms the diffusion calculation. The measured heat flux changes with sensor depth and acquisition time.")})).collect();
    f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":current["sha256"],"pageCount":3,"pages":pages})).unwrap();
    let after = f.core.call("context.build", json!({"question":"thermal diffusion","scope":scope})).unwrap();
    assert_eq!(after["sources"][0]["level"], "fulltext-pdf-text");
    assert!(text(&after["sources"][0], "reason").contains("改用 PDF 文本层"));
    let found = quotes(&after);
    assert!(!found.is_empty());
    assert!(found.iter().all(|quote| quote.starts_with("CURRENT") && !quote.contains("ORIGINAL")));
    assert!(after["items"].as_array().unwrap().iter().all(|item| item["pageLinkable"] == true && item["attachmentKey"] == A));
    let reopened = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(reopened["level"], "fulltext-pdf-text");
    assert!(reopened["sections"].as_array().unwrap().iter().all(|section| text(section, "text").starts_with("CURRENT")));
}

#[test]
fn a_refreshed_file_change_does_not_send_the_old_parser_or_pdf_text_index() {
    let f = fixture();
    let id = &f.paper["id"];
    let loaded = indexed_original_pdf(&f);
    fs::write(std::path::Path::new(text(&loaded, "path")), super::attachment_tests::pdf("A replacement file with different and much longer contents", 3)).unwrap();
    let detail = f.core.call("paper.detail", json!({"paperId":id,"refresh":true})).unwrap();
    assert_eq!(detail["attachments"].as_array().unwrap().iter().find(|attachment| attachment["key"] == A).unwrap()["changedSinceLastRead"], true);
    // The reader has not opened the new file yet. Its last-read hash still agrees with
    // the old text index, so checking only textIndex.current would accept the old text.
    assert_eq!(f.core.text_index_state(text(&f.paper, "id"), A)["current"], true);
    let result = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A}})).unwrap();
    assert_eq!(result["sources"][0]["level"], "metadata-abstract");
    assert_eq!(result["sources"][0]["cause"], "attachment-file-changed");
    assert!(quotes(&result).iter().all(|quote| !quote.contains("ORIGINAL")));
    let document = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(document["level"], "metadata-abstract");
}

#[test]
fn shifted_parser_pages_keep_current_text_without_an_attachment_content_change() {
    let f = fixture();
    let id = &f.paper["id"];
    let loaded = indexed_original_pdf(&f);
    let texts = paragraphs("ORIGINAL", 8);
    let pages: Vec<Value> = (0..3).map(|page| json!({"page":page+1,"text":texts.iter().enumerate().filter(|(i,_)| (i + 1) % 3 == page).map(|(_,t)| t.as_str()).collect::<Vec<_>>().join("\n")})).collect();
    let shifted = f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    assert_eq!(shifted["pageVerification"]["status"], "pdf-text-mismatch");
    let result = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A}})).unwrap();
    assert_eq!(result["sources"][0]["level"], "fulltext-mineru");
    assert!(quotes(&result).iter().all(|quote| quote.starts_with("ORIGINAL")));
    assert!(result["items"].as_array().unwrap().iter().all(|item| item["page"].is_null() && item["pageLinkable"] == false && item["pageStatus"] == "pdf-text-mismatch"));
}

#[test]
fn parser_timestamps_and_page_counts_alone_do_not_discard_usable_text() {
    let f = fixture();
    let id = &f.paper["id"];
    cache(&f.caches, "101", A, "PAPER001", &paragraphs("ORIGINAL", 8), 9, "2001-01-01T00:00:00Z");
    f.core.mineru_invalidate();
    let resolved = f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(resolved["freshness"], "attachment-modified-after-parse");
    let result = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A}})).unwrap();
    assert_eq!(result["sources"][0]["level"], "fulltext-mineru");
    assert!(quotes(&result).iter().all(|quote| quote.starts_with("ORIGINAL")));
    assert!(result["items"].as_array().unwrap().iter().all(|item| item["page"].is_null() && item["pageLinkable"] == false));
}

#[test]
fn force_reindex_cannot_revive_a_cache_invalidated_by_attachment_replacement() {
    let f = fixture();
    let id = &f.paper["id"];
    let loaded = indexed_original_pdf(&f);
    let old_fingerprint = f.core.mineru_index_state(text(&f.paper, "id"), A)["fingerprint"].clone();
    fs::write(std::path::Path::new(text(&loaded, "path")), super::attachment_tests::pdf("A different replacement whose former cache is no longer current", 3)).unwrap();
    let current = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert!(current["versionChange"].is_object());
    assert!(f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A,"force":true})).unwrap_err().contains("内容哈希"));
    assert_eq!(f.core.mineru_index_state(text(&f.paper,"id"),A)["fingerprint"],old_fingerprint,"a rejected rebuild leaves the old parser identity intact");
    let result = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A}})).unwrap();
    assert_eq!(result["sources"][0]["level"], "metadata-abstract");
    assert_eq!(result["sources"][0]["cause"], "attachment-content-changed");
    assert!(quotes(&result).iter().all(|quote| !quote.contains("ORIGINAL")));
    let document = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(document["level"], "metadata-abstract");
    assert!(document["sections"].as_array().unwrap().is_empty());
}

#[test]
fn a_reparsed_cache_with_a_new_fingerprint_is_usable_for_current_attachment() {
    let f = fixture();
    let id = &f.paper["id"];
    let loaded = indexed_original_pdf(&f);
    let old_fingerprint = f.core.mineru_index_state(text(&f.paper, "id"), A)["fingerprint"].clone();
    fs::write(std::path::Path::new(text(&loaded, "path")), super::attachment_tests::pdf("Current recalibrated replacement document", 3)).unwrap();
    let current = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert!(current["versionChange"].is_object());
    let texts = paragraphs("CURRENT", 8);
    let pages: Vec<Value> = (0..3).map(|page| json!({"page":page+1,"text":texts.iter().enumerate().filter(|(i,_)| i % 3 == page).map(|(_,t)| t.as_str()).collect::<Vec<_>>().join("\n")})).collect();
    f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":current["sha256"],"pageCount":3,"pages":pages})).unwrap();
    cache(&f.caches, "101", A, "PAPER001", &texts, 3, &now());
    f.core.mineru_invalidate();
    let result = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A}})).unwrap();
    assert_eq!(result["sources"][0]["level"], "fulltext-mineru");
    assert_ne!(result["sources"][0]["index"]["fingerprint"], old_fingerprint);
    assert!(quotes(&result).iter().all(|quote| quote.starts_with("CURRENT") && !quote.contains("ORIGINAL")));
    assert!(result["items"].as_array().unwrap().iter().all(|item| item["pageLinkable"] == true && item["attachmentKey"] == A));
    let document = f.core.call("context.document", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(document["level"], "fulltext-mineru");
    assert!(document["sections"].as_array().unwrap().iter().filter(|section| section["included"] == true).all(|section| text(section, "text").starts_with("CURRENT")));
}

#[test]
fn force_reindex_preserves_invalidation_from_legacy_attachment_change_state() {
    let f = fixture();
    let id = &f.paper["id"];
    let mapping=f.caches.join("101/_llm_source.json");
    let mut legacy:Value=serde_json::from_slice(&fs::read(&mapping).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("contentSha256");
    fs::write(mapping,legacy.to_string()).unwrap();
    let loaded = indexed_original_pdf(&f);
    f.core.db.lock().unwrap().execute("UPDATE attachment_index SET indexed_at='2000-01-01T00:00:00.000Z' WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'", params![text(&f.paper, "id"), A]).unwrap();
    fs::write(std::path::Path::new(text(&loaded, "path")), super::attachment_tests::pdf("An attachment replacement recorded by a previous application version", 3)).unwrap();
    assert!(f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap()["versionChange"].is_object());
    // Older application versions recorded the hash change but had no cache invalidation
    // field. Keep that real change evidence and remove only the newly introduced field.
    let mut state = f.core.attachment_state(text(&f.paper, "id"), A).unwrap();
    state.as_object_mut().unwrap().remove("invalidatedMineruFingerprints");
    f.core.db.lock().unwrap().execute("UPDATE attachment_state SET data=?1 WHERE paper_id=?2 AND attachment_key=?3", params![state.to_string(), text(&f.paper, "id"), A]).unwrap();
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A,"force":true})).unwrap();
    let result = f.core.call("context.build", json!({"question":"calibration","scope":{"kind":"attachment","paperId":id,"attachmentKey":A}})).unwrap();
    assert_eq!(result["sources"][0]["level"], "metadata-abstract");
    assert!(quotes(&result).iter().all(|quote| !quote.contains("ORIGINAL")));
}
