//! MinerU cache discovery, strict attachment matching, index validity and page verification.

use super::attachment_tests::{cache, fixture, paragraphs, pdf};
use super::*;

const PARENT: &str = "PAPER001";
const A: &str = "ATTACHA1";
const B: &str = "ATTACHB1";
const C: &str = "ATTACHC1";

#[test]
fn feedback_047_unchanged_cache_rechecks_obsolete_internal_comparison() {
    let f = fixture(); let id = text(&f.paper,"id"); let body = paragraphs("ORIGINAL",9);
    let path = f.caches.join("legacy-comparison.md");
    fs::write(&path,body.join("\n\n")).unwrap();
    f.core.call("mineru.map",json!({"paperId":id,"attachmentKey":A,"cacheDir":path,"confirmed":true})).unwrap();
    let loaded = f.core.call("reader.load",json!({"paperId":id,"attachmentKey":A})).unwrap();
    let pages:Vec<_> = (0..3).map(|page|json!({"page":page+1,"text":body[page*3..page*3+3].join("\n")})).collect();
    f.core.call("fulltext.index.pages",json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    let initial = f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(initial["usable"],true);
    let original_bytes = fs::read(&path).unwrap();
    let original_index = f.core.mineru_index_state(id,A);
    let mut record:Value = {
        let db = f.core.db.lock().unwrap();
        let raw:String = db.query_row("SELECT data FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'",rusqlite::params![id,A],|row|row.get(0)).unwrap();
        serde_json::from_str(&raw).unwrap()
    };
    record["contentComparison"] = json!({"status":"insufficient-evidence","sampledPassages":40,"matchedPassages":22,"pdfSha256":loaded["sha256"],"verifiedAt":"2026-01-01T00:00:00Z"});
    record["contentVerification"] = json!("unverified");
    f.core.db.lock().unwrap().execute("UPDATE attachment_index SET data=?1 WHERE paper_id=?2 AND attachment_key=?3 AND parser='mineru'",rusqlite::params![record.to_string(),id,A]).unwrap();
    // Leave the already-current outer receipt intact: its stamp alone must not authorize reuse.
    let checked = f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(checked["reused"],false); assert_eq!(checked["usable"],true);
    let comparison = &checked["index"]["contentComparison"];
    assert_eq!(comparison["revision"],crate::fulltext::CONTENT_COMPARISON_REVISION);
    assert_eq!(comparison["matchedPassages"],9); assert_eq!(comparison["matchedPhysicalPages"],json!([1,2,3]));
    assert_ne!(comparison["verifiedAt"],"2026-01-01T00:00:00Z");
    let repeated = f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(repeated["reused"],true); assert_eq!(repeated["verifiedAt"],checked["verifiedAt"]);
    assert_eq!(repeated["index"]["fingerprint"],original_index["fingerprint"]);
    assert_eq!(repeated["index"]["indexedAt"],original_index["indexedAt"]);
    assert_eq!(fs::read(&path).unwrap(),original_bytes);
    // A current comparison cannot make missing rows, or an obsolete index schema, reusable.
    for missing_rows in [true,false] {
        let db = f.core.db.lock().unwrap();
        if missing_rows {
            db.execute("DELETE FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version LIKE 'mineru%'",rusqlite::params![id,A]).unwrap();
        } else {
            let raw:String = db.query_row("SELECT data FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'",rusqlite::params![id,A],|row|row.get(0)).unwrap();
            let mut old:Value = serde_json::from_str(&raw).unwrap(); old["indexRevision"] = json!("obsolete-index");
            db.execute("UPDATE attachment_index SET data=?1 WHERE paper_id=?2 AND attachment_key=?3 AND parser='mineru'",rusqlite::params![old.to_string(),id,A]).unwrap();
        }
        drop(db);
        let restored = f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap();
        assert_eq!(restored["reused"],false); assert_eq!(restored["usable"],true);
        assert_eq!(restored["index"]["current"],true); assert!(restored["chunks"].as_u64().unwrap()>0);
        assert_eq!(f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap()["reused"],true);
    }
}

#[test]
fn feedback_047_narrative_identity_ignores_math_layout_and_shared_boilerplate() {
    let f=fixture(); let id=&f.paper["id"];
    let body=paragraphs("ORIGINAL",9);
    let path=f.caches.join("narrative.md");
    let formulas=(0..24).map(|i|format!("$$\\frac{{a_{i}}}{{b_{i}}}+\\sum_{{k=1}}^{{99}}x_k^2=0$$\n\n<table><tr><td>unrelated layout {i}</td></tr></table>\n\n![layout](images/{i}.png) Figure {i} layout caption")).collect::<Vec<_>>().join("\n\n");
    fs::write(&path,format!("# 1. Methods\n\n{}\n\n{}",body.join("\n\n"),formulas)).unwrap();
    f.core.call("mineru.map",json!({"paperId":id,"attachmentKey":A,"cacheDir":path,"confirmed":true})).unwrap();
    let loaded=f.core.call("reader.load",json!({"paperId":id,"attachmentKey":A})).unwrap();
    let pages:Vec<_>=(0..3).map(|page|json!({"page":page+1,"text":body[page*3..page*3+3].join("\n")})).collect();
    f.core.call("fulltext.index.pages",json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    let verified=f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(verified["usable"],true); assert_eq!(verified["index"]["contentComparison"]["matchedPassages"],9);
    assert_eq!(verified["index"]["contentComparison"]["matchedPhysicalPages"],json!([1,2,3]));
    assert!(verified["index"]["contentComparison"]["excludedPassages"].as_u64().unwrap()>20);
    assert_ne!(verified["pageVerification"]["verification"]["status"],"pdf-text-verified","identity does not confirm Markdown page numbers");
    // Matching abstract, acknowledgments and CRediT cannot lend identity to another body.
    let mut wrong=String::new();
    for heading in ["1. Abstract","2. Acknowledgments","3. CRediT authorship contribution statement","4. References"] { wrong.push_str(&format!("# {heading}\n\n{}\n\n",body.join("\n\n"))); }
    let unrelated:Vec<_>=(0..9).map(|i|format!("Field station {i} records sedimentary strata and marine fossil abundance. The geological survey measures ancient coastline migration using mineral composition and stratigraphic correlations between regional outcrops.")).collect();
    wrong.push_str(&format!("# 5. Results\n\n{}",unrelated.join("\n\n")));
    fs::write(&path,wrong).unwrap();
    let rejected=f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(rejected["usable"],false);
    assert_eq!(rejected["index"]["contentComparison"]["status"],"insufficient-evidence");
    let fallback=f.core.call("context.build",json!({"scope":{"kind":"papers","items":[{"paperId":id,"attachmentKey":A}]},"question":"ORIGINAL Bayesian calibration"})).unwrap();
    assert_eq!(fallback["sources"][0]["level"],"fulltext-pdf-text");
}

#[test]
fn feedback_047_identity_needs_distributed_body_and_uses_raw_parser_text() {
    let f=fixture(); let id=&f.paper["id"]; let body=paragraphs("ORIGINAL",9);
    let path=f.caches.join("shared-method.md");
    fs::write(&path,body[..5].join("\n\n")).unwrap();
    f.core.call("mineru.map",json!({"paperId":id,"attachmentKey":A,"cacheDir":path,"confirmed":true})).unwrap();
    let loaded=f.core.call("reader.load",json!({"paperId":id,"attachmentKey":A})).unwrap();
    f.core.call("fulltext.index.pages",json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":[{"page":1,"text":body[..5].join("\n")},{"page":2,"text":body[5..7].join("\n")},{"page":3,"text":body[7..].join("\n")}]})).unwrap();
    assert_eq!(f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap()["usable"],false,"shared material from one page cannot prove the whole PDF");
    fs::write(&path,body.join("\n\n")).unwrap();
    assert_eq!(f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap()["usable"],true);
    // A previous wording correction must not replace original parser identity evidence.
    f.core.db.lock().unwrap().execute("UPDATE chunks SET raw='Different parser body with different numbers 999 and unrelated experiment details. This source describes a different method and a different material with a different set of observations and independent validation results.',quote_source='pdf-text-layer' WHERE paper_id=?1 AND attachment_key=?2 AND parser_version LIKE 'mineru%'",rusqlite::params![text(&f.paper,"id"),A]).unwrap();
    for _ in 0..2 {
        f.core.verify_parser_pages(text(&f.paper,"id"),A).unwrap();
        let stored:String=f.core.db.lock().unwrap().query_row("SELECT data FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'",rusqlite::params![text(&f.paper,"id"),A],|row|row.get(0)).unwrap();
        let index:Value=serde_json::from_str(&stored).unwrap();
        assert_eq!(index["contentComparison"]["status"],"insufficient-evidence");
        assert_eq!(index["contentVerification"],"unverified");
    }
}

#[test]
fn feedback_047_shared_references_do_not_verify_wrong_body() {
    let f=fixture(); let id=&f.paper["id"];
    let dir=f.caches.join("101");
    let mut mapping:Value=serde_json::from_slice(&fs::read(dir.join("_llm_source.json")).unwrap()).unwrap();
    mapping.as_object_mut().unwrap().remove("contentSha256");
    fs::write(dir.join("_llm_source.json"),mapping.to_string()).unwrap();
    let refs=paragraphs("SHARED REFERENCES",6);
    fs::write(dir.join("content_list.json"),json!(refs.iter().map(|body|json!({"type":"ref_text","text":body,"page_idx":0})).collect::<Vec<_>>()).to_string()).unwrap();
    fs::write(dir.join("full.md"),paragraphs("UNRELATED BODY",9).join("\n\n")).unwrap();
    f.core.call("mineru.index",json!({"paperId":id,"attachmentKey":A})).unwrap();
    let loaded=f.core.call("reader.load",json!({"paperId":id,"attachmentKey":A})).unwrap();
    let indexed=f.core.call("fulltext.index.pages",json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":[{"page":1,"text":refs.join("\n")},{"page":2,"text":""},{"page":3,"text":""}]})).unwrap();
    assert_eq!(indexed["pageVerification"]["status"],"pdf-text-verified");
    assert_eq!(f.core.page_trust(text(&f.paper,"id"),A)["contentVerified"],false);
    let verified=f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(verified["usable"],false); assert_eq!(verified["pdfAvailable"],true);
    assert_eq!(verified["index"]["contentComparison"]["status"],"insufficient-evidence");
    let mut legacy=f.core.attachment_state(text(&f.paper,"id"),A).unwrap()["mineruAutoVerification"].clone();
    legacy["result"]["usable"]=json!(true); legacy["result"]["status"]=json!("verified");
    legacy["result"].as_object_mut().unwrap().remove("verificationRevision");
    f.core.merge_attachment_state(text(&f.paper,"id"),A,&json!({"mineruAutoVerification":legacy})).unwrap();
    let rechecked=f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(rechecked["usable"],false); assert_eq!(rechecked["reused"],false);
    assert!(rechecked["verificationRevision"].is_string());
}

#[test]
fn feedback_047_same_time_parse_selection_matches_details_and_verification() {
    let f=fixture(); let id=text(&f.paper,"id");
    let alternative=cache(&f.caches,"100",A,PARENT,&paragraphs("ORIGINAL",8),3,"2030-01-01T00:00:00Z");
    fs::copy(f.caches.join("101/_llm_source.json"),alternative.join("_llm_source.json")).unwrap();
    let resolved=f.core.call("mineru.resolve",json!({"paperId":id,"attachmentKey":A})).unwrap();
    let detail=f.core.mineru_attachment_status(id,PARENT,&json!({"key":A}));
    let verified=f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(resolved["cacheDir"],json!(alternative)); assert_eq!(detail["cacheDir"],resolved["cacheDir"]);
    assert_eq!(verified["cacheDir"],resolved["cacheDir"]); assert_eq!(verified["usable"],true);
}

#[test]
fn feedback_047_unmapped_parse_requires_a_unique_current_pdf_match() {
    let f=fixture(); let id=&f.paper["id"];
    let path=f.temp.path().join("zotero-data/storage/PARSEMD1/parse.md"); fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body=paragraphs("SUPPLEMENT",9); fs::write(&path,body.join("\n\n")).unwrap();
    f.zotero.items.lock().unwrap().push(json!({"key":"PARSEMD1","version":1,"data":{"itemType":"attachment","parentItem":PARENT,"title":"MinerU 解析结果","filename":"parse.md","contentType":"text/markdown","linkMode":"imported_file"}}));
    f.core.call("paper.detail",json!({"paperId":id,"refresh":true})).unwrap();
    f.core.call("attachments.set",json!({"paperId":id,"attachmentKey":"PARSEMD1","role":"mineru"})).unwrap();
    for (key,prefix) in [(A,"ORIGINAL"),(B,"TRANSLATED"),(C,"SUPPLEMENT")] {
        let loaded=f.core.call("reader.load",json!({"paperId":id,"attachmentKey":key})).unwrap();
        let text=if key==C { paragraphs(prefix,9) } else { (0..9).map(|n|format!("{prefix} unrelated experiment {n}: independent spectroscopy observes chemical reaction kinetics, optical emissions, molecular composition, temperature gradients and laboratory equipment under controlled conditions.")).collect() };
        let pages:Vec<_>=(0..3).map(|p|json!({"page":p+1,"text":text[p*3..p*3+3].join("\n")})).collect();
        f.core.call("fulltext.index.pages",json!({"paperId":id,"attachmentKey":key,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    }
    assert!(f.core.parse_body_matches_current_pdf(text(&f.paper,"id"),C,&body).unwrap());
    assert!(!f.core.parse_body_matches_current_pdf(text(&f.paper,"id"),A,&body).unwrap());
    let automatic=f.core.call("mineru.resolve",json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(automatic["status"],"matched"); assert_eq!(automatic["matchedBy"],"auto-pdf-text"); assert_eq!(automatic["cache"]["attachmentKey"],"");
    assert_eq!(f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":C})).unwrap()["usable"],true);
    // A second PDF with the same body makes attribution ambiguous, even with one selected PDF.
    let loaded=f.core.call("reader.load",json!({"paperId":id,"attachmentKey":A})).unwrap();
    let pages:Vec<_>=(0..3).map(|p|json!({"page":p+1,"text":body[p*3..p*3+3].join("\n")})).collect();
    f.core.call("fulltext.index.pages",json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    let ambiguous=f.core.call("mineru.resolve",json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(ambiguous["status"],"association-ambiguous");
    let targets=ambiguous["associationCandidates"][0]["attachmentKeys"].as_array().unwrap();
    assert!(targets.contains(&json!(A))); assert!(targets.contains(&json!(C)));
    let blocked=f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(blocked["usable"],false); assert_eq!(blocked["stage"],"association-ambiguous"); assert_eq!(blocked["pdfAvailable"],true);
    f.core.call("mineru.map",json!({"paperId":id,"attachmentKey":C,"sourceAttachmentKey":"PARSEMD1","confirmed":true})).unwrap();
    assert_eq!(f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":C})).unwrap()["usable"],true);
    assert_eq!(fs::read_to_string(path).unwrap(),body.join("\n\n"));
}

#[test]
fn feedback_047_hash_without_attachment_key_associates_only_unique_pdf() {
    let f=fixture(); let id=&f.paper["id"];
    let loaded=f.core.call("reader.load",json!({"paperId":id,"attachmentKey":C})).unwrap();
    let dir=cache(&f.caches,"103","",PARENT,&paragraphs("SUPPLEMENT",9),3,"2030-01-01T00:00:00Z");
    let mapping=dir.join("_llm_source.json"); let mut value:Value=serde_json::from_slice(&fs::read(&mapping).unwrap()).unwrap(); value["contentSha256"]=loaded["sha256"].clone(); fs::write(mapping,value.to_string()).unwrap();
    let automatic=f.core.call("mineru.resolve",json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(automatic["matchedBy"],"auto-sha256"); assert_eq!(automatic["cache"]["attachmentKey"],"");
    assert_eq!(f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":C})).unwrap()["usable"],true);
    let other=f.core.call("reader.load",json!({"paperId":id,"attachmentKey":A})).unwrap(); fs::copy(text(&loaded,"path"),text(&other,"path")).unwrap();
    assert_eq!(f.core.call("mineru.resolve",json!({"paperId":id,"attachmentKey":C})).unwrap()["status"],"association-ambiguous");
}

#[test]
fn feedback_047_hashless_markdown_is_checked_against_pdf_body_and_keeps_parser_pages_unknown() {
    let f = fixture(); let id = &f.paper["id"];
    let texts = paragraphs("ORIGINAL",9);
    let path = f.caches.join("legacy.md"); fs::write(&path,texts.join("\n\n")).unwrap();
    f.core.call("mineru.map",json!({"paperId":id,"attachmentKey":A,"cacheDir":path,"confirmed":true})).unwrap();
    let loaded = f.core.call("reader.load",json!({"paperId":id,"attachmentKey":A})).unwrap();
    let pages:Vec<_> = (0..3).map(|page|json!({"page":page+1,"text":texts[page*3..page*3+3].join("\n")})).collect();
    f.core.call("fulltext.index.pages",json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    let result=f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(result["usable"],true); assert_eq!(result["cacheDir"],json!(path));
    assert!(!result["warnings"].as_array().unwrap().iter().any(|warning|warning["code"]=="content-version-unverified"));
    let index=f.core.call("mineru.resolve",json!({"paperId":id,"attachmentKey":A})).unwrap(); assert_eq!(index["cacheDir"],json!(path));
    let context=f.core.call("context.build",json!({"scope":{"kind":"papers","items":[{"paperId":id,"attachmentKey":A}]},"question":"ORIGINAL Bayesian calibration"})).unwrap();
    assert_eq!(context["sources"][0]["level"],"fulltext-mineru");
    assert!(context["items"].as_array().unwrap().iter().all(|item|item["parserPage"].is_null()));
    // A tiny shared fragment cannot prove an entire parse corresponds to this file.
    fs::write(&path,&texts[0]).unwrap();
    let failed=f.core.call("mineru.auto-verify",json!({"paperId":id,"attachmentKey":A})).unwrap(); assert_eq!(failed["usable"],false);
    let fallback=f.core.call("context.build",json!({"scope":{"kind":"papers","items":[{"paperId":id,"attachmentKey":A}]},"question":"ORIGINAL"})).unwrap();
    assert_eq!(fallback["sources"][0]["level"],"fulltext-pdf-text");
}

fn status(value: &Value) -> &str {
    text(value, "status")
}

#[test]
fn auto_047_selects_only_or_preferred_and_reuses_unchanged_receipt_without_a_reader() {
    let f = fixture();
    let id = &f.paper["id"];
    let ambiguous = f.core.call("mineru.auto-verify", json!({"paperId":id})).unwrap();
    assert_eq!(ambiguous["status"], "needs-choice");
    assert_eq!(ambiguous["usable"], false);
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"preferred":true})).unwrap();
    let original = fs::read(f.caches.join("101/full.md")).unwrap();
    let verified = f.core.call("mineru.auto-verify", json!({"paperId":id})).unwrap();
    assert_eq!(verified["status"], "verified");
    assert_eq!(verified["attachmentKey"], A);
    assert_eq!(verified["usable"], true);
    assert!(f.core.attachment_state(text(&f.paper,"id"), A).unwrap()["lastReadAt"].is_null());
    let repeated = f.core.call("mineru.auto-verify", json!({"paperId":id})).unwrap();
    assert_eq!(repeated["reused"], true);
    assert_eq!(repeated["verifiedAt"], verified["verifiedAt"]);
    assert_eq!(fs::read(f.caches.join("101/full.md")).unwrap(), original);
    let file = PathBuf::from(text(&verified["source"]["snapshot"], "path"));
    fs::write(file, pdf("A changed current PDF with a different version", 4)).unwrap();
    let changed = f.core.call("mineru.auto-verify", json!({"paperId":id})).unwrap();
    assert_eq!(changed["usable"], false);
    assert_eq!(changed["stage"], "content-mismatch");
}

#[test]
fn auto_047_unverifiable_cache_stays_summary_only_without_pdf_reparse() {
    let f = fixture();
    let id = &f.paper["id"];
    let mapping_path = f.caches.join("101/_llm_source.json");
    let mut mapping: Value = serde_json::from_slice(&fs::read(&mapping_path).unwrap()).unwrap();
    mapping.as_object_mut().unwrap().remove("contentSha256");
    fs::write(&mapping_path, mapping.to_string()).unwrap();
    let response = f.core.call("mineru.auto-verify", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(response["status"], "unverified");
    assert_eq!(response["usable"], false);
    assert!(text(&response,"message").contains("PDF 正文也尚不可用"));
    assert_eq!(f.core.text_index_state(text(&f.paper,"id"), A)["indexed"], false);
    assert!(f.core.attachment_state(text(&f.paper,"id"), A).unwrap()["lastReadAt"].is_null());
    assert_eq!(fs::read(&mapping_path).unwrap(), mapping.to_string().as_bytes());
}

#[test]
fn auto_047_same_session_next_question_uses_body_and_preserves_first_source_record() {
    let f = fixture();
    let id = &f.paper["id"];
    // Opening details refreshes the fixture's initial stub with actual Zotero metadata.
    let detail = f.core.call("paper.detail", json!({"paperId":id,"refresh":true})).unwrap();
    let abstract_text = text(&detail["paper"], "abstract");
    assert!(!abstract_text.trim().is_empty());
    let mapping_path = f.caches.join("101/_llm_source.json");
    let original = fs::read(&mapping_path).unwrap();
    let mut unverified: Value = serde_json::from_slice(&original).unwrap();
    unverified.as_object_mut().unwrap().remove("contentSha256");
    fs::write(&mapping_path, unverified.to_string()).unwrap();
    // Paper scope may fall back to its abstract; an explicit PDF-only scope intentionally cannot.
    f.core.call("attachments.set", json!({"paperId":id,"attachmentKey":A,"preferred":true})).unwrap();
    let scope = json!({"kind":"papers","items":[id]});
    let first = f.core.call("context.build", json!({"scope":scope,"question":"calibration procedure"})).unwrap();
    assert_eq!(first["sources"][0]["level"], "metadata-abstract");
    assert_eq!(first["items"][0]["quote"], abstract_text);
    f.core.call("reading.create", json!({"id":"auto047-session","title":"Same session","paperId":id})).unwrap();
    // The UI records metadata inside context; the attachment snapshot list contains
    // only PDF sources that actually contributed verified body evidence.
    assert_eq!(first["sources"][0]["snapshot"]["extractionMethod"], "metadata-abstract");
    let first_sources: Vec<Value> = Vec::new();
    f.core.call("reading.begin", json!({"sessionId":"auto047-session","attemptId":"auto047-first","question":"calibration procedure","context":first,"sources":first_sources})).unwrap();
    f.core.call("reading.event", json!({"sessionId":"auto047-session","attemptId":"auto047-first","sequence":1,"status":"completed","text":"The first response used an abstract [E1]."})).unwrap();
    let before = f.core.call("reading.get", json!({"sessionId":"auto047-session"})).unwrap();
    // A trusted cache source mapping becomes available; automatic verification reads it only.
    fs::write(&mapping_path, original).unwrap();
    assert_eq!(f.core.call("mineru.auto-verify", json!({"paperId":id,"attachmentKey":A})).unwrap()["usable"], true);
    let second = f.core.call("context.build", json!({"scope":scope,"question":"calibration procedure details"})).unwrap();
    assert_eq!(second["sources"][0]["level"], "fulltext-mineru");
    assert_eq!(second["sources"][0]["attachmentKey"], A);
    assert!(second["items"].as_array().unwrap().iter().any(|item| text(item,"quote").contains("ORIGINAL")));
    let second_sources = second["sources"].as_array().unwrap().iter().map(|source| source["snapshot"].clone()).collect::<Vec<_>>();
    assert!(!text(&second_sources[0],"contentSha256").is_empty());
    f.core.call("reading.begin", json!({"sessionId":"auto047-session","attemptId":"auto047-second","question":"calibration procedure details","context":second,"sources":second_sources})).unwrap();
    f.core.call("reading.event", json!({"sessionId":"auto047-session","attemptId":"auto047-second","sequence":1,"status":"completed","text":"The next response used body text [E1]."})).unwrap();
    let after = f.core.call("reading.get", json!({"sessionId":"auto047-session"})).unwrap();
    assert_eq!(after["session"]["id"], "auto047-session");
    assert_eq!(after["attempts"][0], before["attempts"][0]);
    assert_eq!(after["messages"][1], before["messages"][1]);
    assert!(text(&after["note"],"content").contains("body text [E1]"));
    assert!(!text(&after["note"],"content").contains("**对应证据**"));
}

#[test]
fn each_attachment_only_ever_gets_its_own_cache() {
    let f = fixture();
    let id = &f.paper["id"];
    // No attachment chosen for a paper with three PDFs: nothing is picked at random.
    let unresolved = f.core.call("mineru.resolve", json!({"paperId":id})).unwrap();
    assert_eq!(status(&unresolved), "ambiguous-attachment");
    assert!(text(&unresolved, "message").contains("附件缓存归属不明确"));
    let flags: Vec<(String, bool)> = unresolved["candidates"].as_array().unwrap().iter().map(|c| (text(c, "key").to_string(), c["mineruCache"] == true)).collect();
    assert!(flags.contains(&(A.to_string(), true)) && flags.contains(&(C.to_string(), false)));
    assert!(f.core.call("mineru.index", json!({"paperId":id})).unwrap_err().contains("附件缓存归属不明确"));
    assert!(f.core.call("mineru.read", json!({"paperId":id})).is_err());

    let a = f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(status(&a), "matched");
    assert_eq!(a["matchedBy"], "attachment-key");
    assert!(text(&a, "cacheDir").replace('\\', "/").ends_with("/101"));
    let b = f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":B})).unwrap();
    assert!(text(&b, "cacheDir").replace('\\', "/").ends_with("/102"));
    // The supplement shares the parent item with two caches and still gets none of them.
    let c = f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(status(&c), "no-cache");
    assert_eq!(c["siblingCaches"].as_array().unwrap().len(), 2);
    assert!(f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":C})).unwrap_err().contains("不属于当前附件"));

    for key in [A, B] {
        let indexed = f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":key})).unwrap();
        assert_eq!(status(&indexed), "indexed");
        assert_eq!(indexed["stats"]["kinds"]["text"], 8);
        assert_eq!(indexed["stats"]["kinds"]["reference"], 1);
        assert_eq!(indexed["stats"]["skippedBlocks"], 1);
    }
    let search = |scope: Value| f.core.call("evidence.search", scope).unwrap()["items"].as_array().unwrap().clone();
    let only_a = search(json!({"query":"calibration procedure","attachments":[{"paperId":id,"attachmentKey":A}],"limit":50}));
    assert_eq!(only_a.len(), 8);
    assert!(only_a.iter().all(|item| item["attachmentKey"] == A && text(item, "quote").starts_with("ORIGINAL")));
    assert!(only_a.iter().all(|item| item["section"] == "Methods" && item["kind"] == "text"));
    let only_b = search(json!({"query":"calibration procedure","attachments":[{"paperId":id,"attachmentKey":B}],"limit":50}));
    assert!(only_b.iter().all(|item| text(item, "quote").starts_with("TRANSLATED")));
    assert!(search(json!({"query":"calibration procedure","attachments":[{"paperId":id,"attachmentKey":C}],"limit":50})).is_empty());
    // References are indexed but stay out of evidence unless asked for.
    assert_eq!(search(json!({"query":"Reference","attachments":[{"paperId":id,"attachmentKey":A}],"includeReferences":true})).len(), 1);
    assert!(search(json!({"query":"Reference","attachments":[{"paperId":id,"attachmentKey":A}]})).is_empty());
}

#[test]
fn manual_root_wins_and_an_invalid_one_is_not_silently_replaced() {
    let f = fixture();
    let id = &f.paper["id"];
    let inspect = f.core.call("mineru.inspect", json!({})).unwrap();
    assert_eq!(inspect["roots"]["mode"], "manual");
    assert_eq!(inspect["roots"]["status"], "ready");
    assert_eq!(inspect["caches"], 2);
    assert_eq!(inspect["mappedCaches"], 2);
    let workspace_cache = f.temp.path().join("workspace/cache");
    cache(&workspace_cache, "900", A, PARENT, &paragraphs("WORKSPACE", 6), 3, "2031-01-01T00:00:00Z");
    // A valid manual directory is the only one used, even though another candidate holds a cache.
    let roots = f.core.call("mineru.inspect", json!({"rescan":true})).unwrap()["roots"].clone();
    let unused = roots["candidates"].as_array().unwrap().iter().find(|c| c["origin"] == "workspace-cache").unwrap().clone();
    assert_eq!(unused["used"], false);
    assert!(text(&unused, "reason").contains("已设置手动目录"));
    assert!(text(&f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":A})).unwrap(), "cacheDir").replace('\\', "/").ends_with("/101"));

    f.core.call("settings.set", json!({"key":"mineruRoot","value":f.temp.path().join("does-not-exist")})).unwrap();
    let broken = f.core.call("mineru.inspect", json!({})).unwrap();
    assert_eq!(broken["roots"]["status"], "manual-invalid");
    assert!(broken["roots"]["effectiveRoots"].as_array().unwrap().is_empty());
    assert!(text(&broken["roots"], "message").contains("未自动改用其他目录"));
    assert_eq!(broken["caches"], 0);
    let resolved = f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(status(&resolved), "root-invalid");
    assert_eq!(f.core.call("mineru.validate", json!({"paperId":id,"attachmentKey":A})).unwrap()["usable"], false);
    assert_eq!(f.core.call("doctor", json!({})).unwrap()["mineru"]["rootsFound"], false);

    // Clearing the manual path enables discovery, which now finds the workspace cache.
    f.core.call("settings.set", json!({"key":"mineruRoot","value":""})).unwrap();
    let auto = f.core.call("mineru.inspect", json!({})).unwrap();
    assert_eq!(auto["roots"]["mode"], "auto");
    assert_eq!(auto["caches"], 1);
    assert!(text(&f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":A})).unwrap(), "cacheDir").replace('\\', "/").ends_with("/900"));

    let empty = f.temp.path().join("empty-root");
    fs::create_dir_all(&empty).unwrap();
    f.core.call("settings.set", json!({"key":"mineruRoot","value":empty})).unwrap();
    let nothing = f.core.call("mineru.inspect", json!({})).unwrap();
    assert_eq!(nothing["roots"]["status"], "ready");
    assert_eq!(nothing["caches"], 0);
    assert_eq!(status(&f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":A})).unwrap()), "no-cache");
}

#[test]
fn broken_incomplete_and_unmapped_caches_are_reported_not_guessed() {
    let f = fixture();
    let id = &f.paper["id"];
    fs::remove_file(f.caches.join("102/full.md")).unwrap();
    let corrupt = f.caches.join("103");
    fs::create_dir_all(&corrupt).unwrap();
    fs::write(corrupt.join("_llm_source.json"), "{ not json").unwrap();
    fs::write(corrupt.join("full.md"), "# Something").unwrap();
    // A cache from an older plugin version: content but no source mapping. Its directory is
    // deliberately named after nothing that identifies the attachment.
    let legacy = f.caches.join("6394");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("full.md"), "# Legacy\n\nLEGACY paragraph about the calibration procedure of an unknown paper.").unwrap();
    fs::create_dir_all(f.caches.join("not-a-cache")).unwrap();

    let inspect = f.core.call("mineru.inspect", json!({"rescan":true})).unwrap();
    assert_eq!(inspect["scannedDirectories"], 5);
    assert_eq!(inspect["ignoredDirectories"], 1);
    assert_eq!(inspect["caches"], 4);
    assert_eq!(inspect["mappedCaches"], 2);
    assert_eq!(inspect["unmappedCaches"], 1);
    assert_eq!(inspect["corruptMappings"], 1);
    assert_eq!(inspect["missingFullMarkdown"], 1);
    assert_eq!(inspect["readVerifiedAttachments"], 0);

    let incomplete = f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":B})).unwrap();
    assert_eq!(status(&incomplete), "incomplete-cache");
    let report = f.core.call("mineru.validate", json!({"paperId":id,"attachmentKey":B})).unwrap();
    assert_eq!(report["usable"], false);
    assert_eq!(report["stage"], "incomplete-cache");

    // The unmapped cache is not attributed to the supplement although nothing else matches it.
    assert_eq!(status(&f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":C})).unwrap()), "no-cache");
    assert!(f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"cacheDir":legacy})).is_err());
    assert!(f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"cacheDir":f.temp.path(),"confirmed":true})).is_err());
    f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"cacheDir":legacy,"confirmed":true})).unwrap();
    let mapped = f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(status(&mapped), "matched");
    assert_eq!(mapped["matchedBy"], "manual-override");
    assert_eq!(mapped["warnings"][0]["code"], "user-asserted-mapping");
    let indexed = f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(indexed["stats"]["method"], "markdown-paragraphs");
    // Without a block list no page is known, and none is invented.
    let hit = f.core.call("evidence.search", json!({"query":"LEGACY","attachments":[{"paperId":id,"attachmentKey":C}]})).unwrap()["items"][0].clone();
    assert!(hit["page"].is_null());
    assert_eq!(hit["pageStatus"], "unknown");
    assert_eq!(hit["pageLinkable"], false);
    f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"clear":true})).unwrap();
    assert_eq!(status(&f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":C})).unwrap()), "no-cache");

    // An empty document parses to nothing and is therefore not "available".
    fs::write(f.caches.join("101/full.md"), "   ").unwrap();
    let empty = f.core.call("mineru.validate", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(empty["usable"], false);
    assert_eq!(empty["stage"], "read");
}

#[test]
fn validation_reads_real_content_and_a_changed_cache_invalidates_the_index() {
    let f = fixture();
    let id = &f.paper["id"];
    let before = f.core.call("mineru.validate", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(status(&before), "verified");
    assert_eq!(before["chunks"], 9);
    assert_eq!(before["indexCurrent"], false);
    assert!(text(&before["samples"][0], "excerpt").starts_with("ORIGINAL aerodynamic study 0"));
    assert_eq!(before["pageMapping"]["status"], "unchecked");

    let indexed = f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(status(&indexed), "indexed");
    // The PDF fixture has three pages, as does the parse.
    assert_eq!(indexed["pageMapping"]["status"], "page-count-consistent");
    assert_eq!(status(&f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap()), "unchanged");
    assert_eq!(f.core.call("mineru.validate", json!({"paperId":id,"attachmentKey":A})).unwrap()["indexCurrent"], true);
    assert_eq!(f.core.call("mineru.inspect", json!({})).unwrap()["readVerifiedAttachments"], 1);

    // The plugin re-parses: content changes, so the stored passages are no longer current.
    cache(&f.caches, "101", A, PARENT, &paragraphs("REPARSED", 5), 3, "2030-02-01T00:00:00Z");
    let stale = f.core.call("mineru.validate", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(stale["indexCurrent"], false);
    let again = f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(status(&again), "reindexed");
    let quotes = f.core.call("evidence.search", json!({"query":"calibration","attachments":[{"paperId":id,"attachmentKey":A}],"limit":50})).unwrap();
    assert_eq!(quotes["items"].as_array().unwrap().len(), 5);
    assert!(quotes["items"].as_array().unwrap().iter().all(|i| text(i, "quote").starts_with("REPARSED")));

    // Only the source mapping changes (same text): the index is still rebuilt.
    let mapping = f.caches.join("101/_llm_source.json");
    let mut source: Value = serde_json::from_slice(&fs::read(&mapping).unwrap()).unwrap();
    source["sourceFilename"] = json!("renamed.pdf");
    fs::write(&mapping, source.to_string()).unwrap();
    f.core.mineru_invalidate();
    let remapped = f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(status(&remapped), "reindexed");
    assert!(remapped["warnings"].as_array().unwrap().iter().any(|warning|warning["code"]=="source-filename-differs"));

    // The mapping now names another parent item: the cache is refused for this paper.
    source["parentItemKey"] = json!("OTHERPAR");
    fs::write(&mapping, source.to_string()).unwrap();
    f.core.mineru_invalidate();
    assert_eq!(status(&f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":A})).unwrap()), "parent-mismatch");
}

#[test]
fn legacy_passages_without_attachment_are_flagged_and_replaced_on_reindex() {
    let f = fixture();
    let id = text(&f.paper, "id").to_string();
    // A row as written by 0.1.3: paper only, no attachment.
    f.core.db.lock().unwrap().execute("INSERT INTO chunks(id,paper_id,text,page,source,section,parser_version,fingerprint) VALUES(?1,?2,'legacy calibration passage',4,'full.md','text','mineru-content-list','old')", params![format!("{id}-0"), id]).unwrap();
    f.core.db.lock().unwrap().execute("INSERT INTO index_state(paper_id,fingerprint,path,indexed_at) VALUES(?1,'old','full.md','2026-01-01T00:00:00Z')", [&id]).unwrap();
    let by_paper = f.core.call("evidence.search", json!({"query":"legacy","paperIds":[id]})).unwrap()["items"][0].clone();
    assert!(by_paper["attachmentKey"].is_null());
    assert_eq!(by_paper["pageStatus"], "legacy-index-attachment-unconfirmed");
    assert_eq!(by_paper["pageLinkable"], false);
    // An attachment-scoped question never receives passages of unknown origin.
    assert!(f.core.call("evidence.search", json!({"query":"legacy","attachments":[{"paperId":id,"attachmentKey":A}]})).unwrap()["items"].as_array().unwrap().is_empty());
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert!(f.core.call("evidence.search", json!({"query":"legacy","paperIds":[id]})).unwrap()["items"].as_array().unwrap().is_empty());
    let leftover: i64 = f.core.db.lock().unwrap().query_row("SELECT COUNT(*) FROM index_state WHERE paper_id=?1", [&id], |r| r.get(0)).unwrap();
    assert_eq!(leftover, 0);
}

#[test]
fn parser_pages_become_links_only_after_matching_the_pdf_text_layer() {
    let f = fixture();
    let id = &f.paper["id"];
    let texts = paragraphs("ORIGINAL", 8);
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    let first = |query: &str| f.core.call("evidence.search", json!({"query":query,"attachments":[{"paperId":id,"attachmentKey":A}],"parser":"mineru","limit":1})).unwrap()["items"][0].clone();
    let unverified = first("ORIGINAL");
    assert_eq!(unverified["pageStatus"], "parser-page-unverified");
    assert_eq!(unverified["pageLinkable"], false);
    assert!(unverified["parserPage"].is_number());

    // The text index is only accepted for the file that was actually read.
    let pages = |shift: usize| (0..3).map(|page| json!({"page":page+1,"text":texts.iter().enumerate().filter(|(i,_)| (i + shift) % 3 == page).map(|(_,t)| t.replace(' ', "  ")).collect::<Vec<_>>().join("\n")})).collect::<Vec<_>>();
    assert!(f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":"0".repeat(64),"pageCount":3,"pages":pages(0)})).is_err());
    let loaded = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    let result = f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages(0)})).unwrap();
    assert_eq!(result["pageVerification"]["status"], "pdf-text-verified");
    // Loading tells the reader whether the text of exactly this file is indexed already.
    assert_eq!(loaded["textIndex"]["current"], false);
    let again = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(again["textIndex"]["current"], true);
    assert_eq!(again["textIndex"]["sha256"], loaded["sha256"]);
    assert_eq!(f.core.call("reader.load", json!({"paperId":id,"attachmentKey":B})).unwrap()["textIndex"]["current"], false);
    assert_eq!(result["pageVerification"]["alignedToPdfText"], 8);
    assert_eq!(result["pageVerification"]["locatedOnStatedPage"], 8);
    let verified = first("ORIGINAL");
    assert_eq!(verified["pageStatus"], "pdf-text-verified");
    assert_eq!(verified["pageLinkable"], true);
    assert_eq!(verified["page"], verified["parserPage"]);
    // The quote is now the PDF's own wording (the fixture's text layer uses double spaces,
    // which are tidied); the parser's wording stays available.
    assert_eq!(verified["quoteSource"], "pdf-text-layer");
    assert!(texts.contains(&text(&verified, "quote").to_string()));
    // Parser and PDF agree word for word here, so there is no second wording to keep.
    assert!(verified["parserText"].is_null());
    // Text-layer passages carry physical pages by construction.
    let layer = f.core.call("evidence.search", json!({"query":"ORIGINAL","attachments":[{"paperId":id,"attachmentKey":A}],"parser":"pdf-text","limit":1})).unwrap()["items"][0].clone();
    assert_eq!(layer["pageStatus"], "pdf-text-layer");
    assert_eq!(layer["pageLinkable"], true);

    // The same passages sit on other pages of this PDF: the parser pages are withheld.
    let shifted = f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages(1)})).unwrap();
    assert_eq!(shifted["pageVerification"]["status"], "pdf-text-mismatch");
    assert_eq!(shifted["pageVerification"]["alignedToPdfText"], 0);
    assert_eq!(shifted["pageVerification"]["locatedOnStatedPage"], 0);
    assert!(shifted["pageVerification"]["locatedOnOtherPage"].as_u64().unwrap() >= 6, "{}", shifted["pageVerification"]);
    let withheld = first("ORIGINAL");
    assert!(withheld["page"].is_null());
    assert!(withheld["parserPage"].is_number());
    assert_eq!(withheld["pageStatus"], "pdf-text-mismatch");
    assert_eq!(withheld["pageLinkable"], false);
    // No longer aligned: the parser's own wording is back and marked as such.
    assert_eq!(withheld["quoteSource"], "parser");
    assert!(texts.contains(&text(&withheld, "quote").to_string()));

    // Back to a matching text layer, then the file is replaced: verification no longer applies.
    f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages(0)})).unwrap();
    assert_eq!(first("ORIGINAL")["pageLinkable"], true);
    fs::write(PathBuf::from(text(&loaded, "path")), pdf("replaced edition", 3)).unwrap();
    let reloaded = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert!(reloaded["versionChange"].is_object());
    let after = first("ORIGINAL");
    assert!(after.is_null(), "new evidence searches withhold the old content version");
    let historical=f.core.passages_of(text(&f.paper,"id"),A,"mineru").unwrap().into_iter().find(|passage|text(passage,"quote").contains("ORIGINAL")).unwrap();
    assert_eq!(historical["pageLinkable"],false);
    assert_eq!(historical["quoteSource"],"pdf-text-layer-previous-file");
    assert_eq!(f.core.call("paper.detail", json!({"paperId":id})).unwrap()["attachments"].as_array().unwrap().iter().find(|a| a["key"] == A).unwrap()["textIndex"]["current"], false);

    // A scanned PDF has no text layer; that is reported instead of an empty "index".
    let scanned = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":B})).unwrap();
    let none = f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":B,"sha256":scanned["sha256"],"pageCount":3,"pages":[{"page":1,"text":""},{"page":2,"text":"  "},{"page":3,"text":""}]})).unwrap();
    assert_eq!(status(&none), "no-text-layer");
}

#[test]
fn page_count_mismatch_and_newer_attachment_withhold_parser_pages() {
    let f = fixture();
    let id = &f.paper["id"];
    // The parse claims 9 pages; the PDF has 3.
    cache(&f.caches, "101", A, PARENT, &paragraphs("ORIGINAL", 9), 9, "2030-01-01T00:00:00Z");
    let indexed = f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(indexed["pageMapping"]["status"], "page-count-mismatch");
    let hit = f.core.call("evidence.search", json!({"query":"ORIGINAL","attachments":[{"paperId":id,"attachmentKey":A}],"limit":1})).unwrap()["items"][0].clone();
    assert!(hit["page"].is_null());
    assert_eq!(hit["pageStatus"], "page-count-mismatch");
    let validation = f.core.call("mineru.validate", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert!(validation["checks"].as_array().unwrap().iter().any(|c| c["name"] == "页码映射" && c["ok"] == false));

    // B was parsed long before the file on disk was last written.
    cache(&f.caches, "102", B, PARENT, &paragraphs("TRANSLATED", 6), 3, "2001-01-01T00:00:00Z");
    let resolved = f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":B})).unwrap();
    assert_eq!(resolved["freshness"], "attachment-modified-after-parse");
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":B})).unwrap();
    let old = f.core.call("evidence.search", json!({"query":"TRANSLATED","attachments":[{"paperId":id,"attachmentKey":B}],"limit":1})).unwrap()["items"][0].clone();
    assert!(old["page"].is_null());
    assert_eq!(old["pageStatus"], "cache-older-than-attachment");
}

#[test]
fn sections_are_read_by_utf16_offsets_and_inline_markup_is_cleaned() {
    assert_eq!(mineru::slice_utf16("a😀bc中文", 1, 4), "😀b");
    assert_eq!(mineru::clean_inline("Probabilistic failure <sub>p</sub>rediction for earl<sub>y</sub>-sta<sub>g</sub>e  design"), "Probabilistic failure prediction for early-stage design");
    assert_eq!(mineru::clean_inline("a < b and x<sup>2</sup>"), "a < b and x2");
    let f = fixture();
    let id = &f.paper["id"];
    let dir = f.caches.join("101");
    let markdown = "# 标题😀\n\nIntro text.\n\n## Methods\n\nMethod body with prior.\n";
    let split = markdown.find("## Methods").unwrap();
    let units = |s: &str| s.encode_utf16().count();
    fs::write(dir.join("full.md"), markdown).unwrap();
    fs::write(dir.join("manifest.json"), json!({"sections":[{"heading":"标题😀","level":1,"page":0,"charStart":0,"charEnd":units(&markdown[..split]),"sectionId":"s0"},{"heading":"Methods","level":2,"page":1,"charStart":units(&markdown[..split]),"charEnd":units(markdown),"sectionId":"s1"}],"allFigures":[{"label":"Fig. 1","page":1}],"allTables":[],"totalPages":3}).to_string()).unwrap();
    let outline = f.core.call("mineru.read", json!({"paperId":id,"attachmentKey":A,"includeMarkdown":false})).unwrap();
    assert!(outline.get("markdown").is_none());
    assert_eq!(outline["figures"].as_array().unwrap().len(), 1);
    assert_eq!(outline["sections"][1]["parserPage"], 2);
    let section = f.core.call("mineru.sections", json!({"paperId":id,"attachmentKey":A,"sectionIds":["s1"]})).unwrap();
    assert_eq!(section["items"].as_array().unwrap().len(), 1);
    assert_eq!(section["items"][0]["text"], "## Methods\n\nMethod body with prior.\n");
    let limited = f.core.call("mineru.sections", json!({"paperId":id,"attachmentKey":A,"maxCharacters":500})).unwrap();
    assert!(limited["characters"].as_u64().unwrap() <= 500);
}

#[test]
fn lossy_parser_text_is_located_and_replaced_by_the_pdf_wording() {
    let f = fixture();
    let id = &f.paper["id"];
    // What the PDF says, and what a parser that loses descender letters made of it.
    let truth = [
        "There are two major challenges in incorporating failure constraints into the optimi-\nsation design of composite wings. The first is the curse of dimensionality arising from stacking sequence.",
        "Uncertainty quantification of the ply-level response requires a heteroscedastic surrogate, which captures both the mean response and the input-dependent variance (see Section 3).",
        "The proposed framework is intended for early-stage design assessment, where it serves as a rapid screening tool before high-fidelity failure analysis at later stages.",
        "Bayesian neural networks provide calibrated predictive distributions; however, their training cost grows quickly with the dimensionality of the design space considered here.",
        "Finally, the posterior predictive checks confirm that the estimated probability of failure agrees with Monte Carlo reference solutions within the reported credible intervals.",
        "Typography matters: the ﬁnal conﬁguration uses ﬂexible stiffeners whose efﬁciency was veriﬁed experimentally by the original authors of the benchmark.",
        "The calibrated strength parameter is 𝜎𝑦 = 250 MPa with a coefficient of variation of 8 percent, as reported for the reference laminate configuration in the benchmark.",
    ];
    let mut lossy: Vec<String> = truth.iter().map(|t| t.replace("-\n", "").replace('\n', " ").replace("ﬁ", "fi").replace("ﬂ", "fl").replace("g", "").replace("y ", " ").replace("p", "<sub>p</sub>")).collect();
    assert!(lossy[0].contains("challenes in incor<sub>p</sub>oratin"));
    // The parser writes the formula as LaTeX, which the PDF text layer cannot express.
    lossy[6] = "The calibrated strength parameter is $\\sigma_y = 250$ MPa with a coefficient of variation of 8 percent, as reported for the reference laminate configuration in the benchmark.".to_string();
    cache(&f.caches, "101", A, PARENT, &lossy, 3, "2030-01-01T00:00:00Z");
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    let loaded = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    // Page 1 also carries a running header and other text around the passages.
    let pages: Vec<Value> = (0..3).map(|page| json!({"page":page+1,"text":format!("Aerospace Science and Technology 180 (2027) 113816\n{}\nUnrelated closing sentence of page {}.", truth.iter().enumerate().filter(|(i,_)| i % 3 == page).map(|(_,t)| *t).collect::<Vec<_>>().join("\n"), page+1)})).collect();
    let result = f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    let verdict = &result["pageVerification"];
    assert_eq!(verdict["status"], "pdf-text-verified", "{verdict}");
    assert_eq!(verdict["alignedToPdfText"], 7, "{verdict}");
    assert_eq!(verdict["wordingCorrectedFromPdf"], 7, "{verdict}");
    assert_eq!(verdict["alignedPassagesWithParserFormulas"], 1);
    assert_eq!(verdict["locatedOnOtherPage"], 0);
    // Prose from the PDF, formula from the parser: the text layer cannot express LaTeX.
    let formula = f.core.call("evidence.search", json!({"query":"calibrated strength parameter","attachments":[{"paperId":id,"attachmentKey":A}],"parser":"mineru","limit":1})).unwrap()["items"][0].clone();
    assert!(text(&formula, "quote").contains("is 𝜎𝑦 = 250 MPa with a coefficient"));
    assert_eq!(formula["formulas"], json!(["$\\sigma_y = 250$"]));
    assert_eq!(formula["quoteSource"], "pdf-text-layer");
    assert_eq!(formula["pageStatus"], "pdf-text-verified");
    assert_eq!(formula["page"], 1);
    // Searching for a word the parser had mangled now works, and the quote is the PDF's wording.
    let hit = f.core.call("evidence.search", json!({"query":"challenges incorporating","attachments":[{"paperId":id,"attachmentKey":A}],"parser":"mineru","limit":1})).unwrap()["items"][0].clone();
    assert_eq!(hit["quote"], "There are two major challenges in incorporating failure constraints into the optimisation design of composite wings. The first is the curse of dimensionality arising from stacking sequence.");
    assert_eq!(hit["quoteSource"], "pdf-text-layer");
    assert_eq!(hit["pageStatus"], "pdf-text-verified");
    assert_eq!(hit["page"], 1);
    assert!(text(&hit, "parserText").contains("challenes in incor<sub>p</sub>oratin"));
    let ligature = f.core.call("evidence.search", json!({"query":"stiffeners","attachments":[{"paperId":id,"attachmentKey":A}],"parser":"mineru","limit":1})).unwrap()["items"][0].clone();
    assert!(text(&ligature, "quote").starts_with("Typography matters: the ﬁnal conﬁguration"));
    assert!(text(&ligature, "quote").ends_with("benchmark."));
    assert_eq!(ligature["page"], 3);
    // Re-running the comparison is stable and does not stack changes.
    let again = f.core.verify_parser_pages(text(&f.paper, "id"), A).unwrap();
    assert_eq!(again["alignedToPdfText"], 7);
    let repeated = f.core.call("evidence.search", json!({"query":"challenges incorporating","attachments":[{"paperId":id,"attachmentKey":A}],"parser":"mineru","limit":1})).unwrap()["items"][0].clone();
    assert_eq!(repeated["quote"], hit["quote"]);
    assert_eq!(repeated["parserText"], hit["parserText"]);
}

#[test]
fn a_look_alike_passage_never_lends_its_wording_or_numbers() {
    let f = fixture();
    let id = &f.paper["id"];
    // The parser says page 1; the passage is really on page 2. Page 1 holds a paragraph that
    // differs only in its numbers and specimen name.
    let passage = "Specimen B was loaded in tension at 6 mm per minute until final failure, and the measured strength of 912 MPa was recorded together with the full strain field.".to_string();
    let look_alike = "Specimen A was loaded in tension at 5 mm per minute until final failure, and the measured strength of 845 MPa was recorded together with the full strain field.";
    let mut texts = vec![passage.clone()];
    texts.extend(paragraphs("FILLER", 7));
    cache(&f.caches, "101", A, PARENT, &texts, 1, "2030-01-01T00:00:00Z");
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    let loaded = f.core.call("reader.load", json!({"paperId":id,"attachmentKey":A})).unwrap();
    let fillers = texts[1..].join("\n");
    let pages = json!([{"page":1,"text":format!("{look_alike}\n{fillers}")},{"page":2,"text":passage},{"page":3,"text":"Acknowledgements and funding statement."}]);
    f.core.call("fulltext.index.pages", json!({"paperId":id,"attachmentKey":A,"sha256":loaded["sha256"],"pageCount":3,"pages":pages})).unwrap();
    let hit = f.core.call("evidence.search", json!({"query":"Specimen strength","attachments":[{"paperId":id,"attachmentKey":A}],"parser":"mineru","limit":1})).unwrap()["items"][0].clone();
    assert_eq!(hit["quote"], passage);
    assert_eq!(hit["quoteSource"], "parser");
    assert_ne!(hit["pageStatus"], "pdf-text-verified");
    assert!(!text(&hit, "quote").contains("845"));
}

#[test]
fn legacy_layouts_and_caches_being_written_are_recognised_but_never_auto_attributed() {
    let f = fixture();
    let id = &f.paper["id"];
    // Older plugin layouts and a title-named folder from another tool carry no source mapping.
    fs::create_dir_all(f.caches.join("7001")).unwrap();
    fs::write(f.caches.join("7001/_content.md"), "# Old\n\nOLDDIR paragraph about the calibration procedure.").unwrap();
    fs::write(f.caches.join("7002.md"), "# Older\n\nOLDFILE paragraph about the calibration procedure.").unwrap();
    let titled = f.caches.join("Probabilistic failure prediction");
    fs::create_dir_all(titled.join("images")).unwrap();
    fs::write(titled.join("Probabilistic failure prediction.md"), "# Title\n\nTITLED paragraph about the calibration procedure.").unwrap();
    fs::write(f.caches.join("notes.txt"), "not a cache").unwrap();
    let inspect = f.core.call("mineru.inspect", json!({"rescan":true})).unwrap();
    assert_eq!(inspect["layouts"], json!({"legacy-directory":1,"legacy-file":1,"markdown-directory":1,"plugin":2}));
    assert_eq!(inspect["unmappedCaches"], 3);
    assert_eq!(inspect["mappedCaches"], 2);
    // The folder is named exactly like the paper and is still not used for any attachment.
    assert_eq!(status(&f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":C})).unwrap()), "no-cache");
    // Each can be assigned explicitly and is then read from its own Markdown file.
    for (location, word) in [(f.caches.join("7001"), "OLDDIR"), (f.caches.join("7002.md"), "OLDFILE"), (titled.clone(), "TITLED")] {
        f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"cacheDir":location,"confirmed":true})).unwrap();
        let indexed = f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":C})).unwrap();
        assert!(matches!(status(&indexed), "indexed" | "reindexed"), "{indexed}");
        let hit = f.core.call("evidence.search", json!({"query":word,"attachments":[{"paperId":id,"attachmentKey":C}]})).unwrap();
        assert_eq!(hit["items"].as_array().unwrap().len(), 1, "{word}");
        assert!(hit["items"][0]["page"].is_null());
    }
    // While the plugin rewrites a cache it is left alone.
    fs::write(f.caches.join("101/_llm_write_pending.json"), "{}").unwrap();
    f.core.mineru_invalidate();
    let pending = f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":A})).unwrap();
    assert_eq!(status(&pending), "cache-being-written");
    assert!(f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap_err().contains("正在写入"));
    assert_eq!(f.core.call("mineru.inspect", json!({})).unwrap()["beingWritten"], 1);
    fs::remove_file(f.caches.join("101/_llm_write_pending.json")).unwrap();
    f.core.mineru_invalidate();
    assert_eq!(status(&f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":A})).unwrap()), "matched");
}

#[test]
fn inspection_lists_what_a_person_needs_to_assign_or_release_a_cache() {
    let f = fixture();
    let id = &f.paper["id"];
    f.core.call("paper.detail", json!({"paperId":id})).unwrap();
    // An unlabelled cache, a damaged mapping, a cache of another library, a second parse of
    // one attachment and a cache that lost its text.
    let legacy = f.caches.join("6394");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("full.md"), "\u{feff}\n# Legacy <sub>p</sub>aper title\n\nBody text.").unwrap();
    fs::create_dir_all(f.caches.join("103")).unwrap();
    fs::write(f.caches.join("103/_llm_source.json"), "{ not json").unwrap();
    fs::write(f.caches.join("103/full.md"), "# Something").unwrap();
    cache(&f.caches, "104", "FOREIGN1", "FOREIGNP", &paragraphs("FOREIGN", 3), 2, "2031-05-01T00:00:00Z");
    cache(&f.caches, "105", A, PARENT, &paragraphs("REPARSE", 3), 3, "2029-01-01T00:00:00Z");
    fs::remove_file(f.caches.join("102/full.md")).unwrap();

    let inspect = f.core.call("mineru.inspect", json!({"rescan":true})).unwrap();
    let unmapped = inspect["unmappedItems"].as_array().unwrap();
    assert_eq!(unmapped.len(), 1);
    assert_eq!(unmapped[0]["name"], "6394");
    assert_eq!(unmapped[0]["layout"], "legacy-directory");
    // A line of the content helps a person recognise the cache; it attributes nothing.
    assert_eq!(unmapped[0]["preview"], "Legacy paper title");
    assert!(unmapped[0]["bytes"].as_u64().unwrap() > 0);
    assert_eq!(unmapped[0]["mappedTo"], json!([]));
    assert_eq!(inspect["unmappedItemsTruncated"], false);
    let problems: Vec<(&str, &str)> = inspect["problemItems"].as_array().unwrap().iter().map(|item| (text(item, "name"), text(item, "problem"))).collect();
    assert!(problems.contains(&("103", "mapping-corrupt")) && problems.contains(&("102", "markdown-missing")), "{problems:?}");
    assert!(inspect["problemItems"].as_array().unwrap().iter().all(|item| !text(item, "reason").is_empty()));
    assert_eq!(inspect["unmatchedMappedCaches"], 1);
    assert_eq!(inspect["duplicateAttachmentCaches"], 1);
    assert_eq!(inspect["newestParsedAt"], "2031-05-01T00:00:00Z");
    assert_eq!(inspect["mappingVersions"], json!({"2":4}));
    assert_eq!(inspect["rootStats"], json!([{"root":f.caches,"caches":6,"mappedCaches":4,"unmappedCaches":1}]));
    assert!(!text(&inspect, "scannedAt").is_empty());
    assert_eq!(inspect["staleIndexes"], 0);
    assert_eq!(inspect["indexParsers"], json!({}));
    // The counts published earlier describe the same scan.
    assert_eq!(inspect["caches"], 6);
    assert_eq!(inspect["unmappedCaches"], 1);
    assert_eq!(inspect["knownPdfAttachments"], 3);
    assert_eq!(inspect["knownAttachmentsWithCache"], 2);

    // A mapping the user asserted is listed with its paper and attachment, and can be released.
    f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"cacheDir":legacy,"confirmed":true})).unwrap();
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":C})).unwrap();
    let mapped = f.core.call("mineru.inspect", json!({})).unwrap();
    assert_eq!(mapped["userMappingItems"].as_array().unwrap().len(), 1);
    let mapping = &mapped["userMappingItems"][0];
    assert_eq!(mapping["paperId"], *id);
    assert_eq!(mapping["paperTitle"], "Probabilistic failure prediction");
    assert_eq!(mapping["attachmentKey"], C);
    assert_eq!(mapping["attachmentFilename"], "supplement.pdf");
    assert_eq!(mapping["cacheFound"], true);
    assert!(!text(mapping, "mappedAt").is_empty());
    assert_eq!(mapped["unmappedItems"][0]["mappedTo"], json!([{"paperId":id,"attachmentKey":C}]));
    assert_eq!(mapped["indexParsers"], json!({"mineru-markdown":1}));
    f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"clear":true})).unwrap();
    assert!(f.core.call("mineru.inspect", json!({})).unwrap()["userMappingItems"].as_array().unwrap().is_empty());
    // Listing and previewing never attribute a cache: the supplement is back to having none.
    assert_eq!(status(&f.core.call("mineru.resolve", json!({"paperId":id,"attachmentKey":C})).unwrap()), "no-cache");
}

#[test]
fn a_directory_can_be_checked_as_a_cache_root_before_it_is_saved() {
    let f = fixture();
    let probe = |path: Value| f.core.call("mineru.root.probe", json!({"path":path})).unwrap();
    let current = probe(json!(f.caches));
    assert_eq!(current["usable"], true);
    assert_eq!(current["caches"], 2);
    assert_eq!(current["mappedCaches"], 2);
    assert_eq!(current["isEffective"], true);
    assert!(text(&current, "message").contains("验证实际读取"));
    let missing = probe(json!(f.temp.path().join("nowhere")));
    assert_eq!(missing["usable"], false);
    assert_eq!(missing["exists"], false);
    assert_eq!(missing["reason"], "目录不存在");
    assert!(text(&missing, "message").contains("不会自动改用其他目录"));
    assert_eq!(probe(json!(f.caches.join("101/full.md")))["reason"], "路径不是文件夹");
    let empty = f.temp.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    let nothing = probe(json!(empty));
    assert_eq!(nothing["usable"], true);
    assert_eq!(nothing["caches"], 0);
    assert_eq!(nothing["isEffective"], false);
    assert!(f.core.call("mineru.root.probe", json!({})).is_err());
    // Checking changes nothing: the saved root is still the one in use.
    assert_eq!(f.core.call("mineru.inspect", json!({})).unwrap()["roots"]["manualPath"], json!(f.caches));
}

#[test]
fn releasing_a_user_mapping_withdraws_the_passages_indexed_through_it() {
    let f = fixture();
    let id = &f.paper["id"];
    let legacy = f.caches.join("6394");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("full.md"), "# Legacy\n\nLEGACY paragraph about the calibration procedure of an unknown paper.").unwrap();
    let search = |word: &str, key: &str| f.core.call("evidence.search", json!({"query":word,"attachments":[{"paperId":id,"attachmentKey":key}]})).unwrap()["items"].as_array().unwrap().len();
    // A is indexed from the cache the plugin recorded for it; C through the user's mapping.
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":A})).unwrap();
    f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"cacheDir":legacy,"confirmed":true})).unwrap();
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(search("LEGACY", C), 1);
    assert_eq!(f.core.call("mineru.inspect", json!({})).unwrap()["readVerifiedAttachments"], 2);

    let released = f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"clear":true})).unwrap();
    assert_eq!(released["cleared"], true);
    assert_eq!(released["mappingRemoved"], true);
    assert_eq!(released["indexRemoved"], true);
    assert_eq!(released["removedChunks"], 1);
    // Nothing of the released cache is still offered as evidence of the supplement.
    assert_eq!(search("LEGACY", C), 0);
    assert_eq!(f.core.call("mineru.validate", json!({"paperId":id,"attachmentKey":C})).unwrap()["usable"], false);
    let after = f.core.call("mineru.inspect", json!({})).unwrap();
    assert_eq!(after["readVerifiedAttachments"], 1);
    assert_eq!(after["userMappings"], 0);
    // The index built from a cache the plugin recorded is untouched, also when "released".
    assert_eq!(search("calibration", A), 8);
    let nothing = f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":A,"clear":true})).unwrap();
    assert_eq!(nothing["mappingRemoved"], false);
    assert_eq!(nothing["indexRemoved"], false);
    assert_eq!(search("calibration", A), 8);

    // Assigning another cache instead withdraws what was indexed from the first one.
    let other = f.caches.join("7001");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("_content.md"), "# Other\n\nOTHER paragraph about the calibration procedure.").unwrap();
    f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"cacheDir":legacy,"confirmed":true})).unwrap();
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(search("LEGACY", C), 1);
    // Confirming the same cache again keeps its index.
    assert_eq!(f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"cacheDir":legacy,"confirmed":true})).unwrap()["previousIndexRemoved"], false);
    assert_eq!(search("LEGACY", C), 1);
    let replaced = f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":C,"cacheDir":other,"confirmed":true})).unwrap();
    assert_eq!(replaced["previousIndexRemoved"], true);
    assert_eq!(search("LEGACY", C), 0);
    assert_eq!(search("OTHER", C), 0, "the new cache is not indexed until the user asks");
    f.core.call("mineru.index", json!({"paperId":id,"attachmentKey":C})).unwrap();
    assert_eq!(search("OTHER", C), 1);
    // A hand-assigned cache over an attachment that has a recorded one: the recorded index
    // stays until it is rebuilt, because it truly is that attachment's earlier parse.
    assert_eq!(f.core.call("mineru.map", json!({"paperId":id,"attachmentKey":A,"cacheDir":other,"confirmed":true})).unwrap()["previousIndexRemoved"], false);
    assert_eq!(search("calibration", A), 8);
}
