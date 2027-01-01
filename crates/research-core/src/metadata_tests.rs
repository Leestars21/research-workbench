use super::*;

#[test]
fn offline_zotero_catalog_does_not_include_unimported_external_candidates() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1"))
        .unwrap();
    core.save_paper(json!({"key":"TEST1234","doi":"10.1234/library","title":"Existing Zotero record","source":"zotero-local-api"})).unwrap();
    core.save_paper(json!({"doi":"10.1234/external","title":"Unimported external candidate","source":"OpenAlex"})).unwrap();
    let library = core.call("library.search", json!({})).unwrap();
    assert_eq!(library["source"], "cache");
    assert_eq!(library["libraryScope"], "personal-users-0");
    assert_eq!(library["items"].as_array().unwrap().len(), 1);
    assert_eq!(library["items"][0]["key"], "TEST1234");
    assert_eq!(
        core.call("papers", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn external_enrichment_preserves_zotero_pdf_and_authoritative_memberships() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1"))
        .unwrap();
    let zotero = json!({"key":"TEST1234","doi":"10.1234/shared","title":"用户整理的原始论文题目","abstract":"Zotero abstract","authors":["Original Author"],"year":2024,"venue":"Original Journal","collections":["COLL1234"],"tags":["Important"],"version":1,"source":"zotero-local-api"});
    let first = core.save_paper(zotero.clone()).unwrap();
    let paper_id = text(&first, "id");
    core.call(
        "triage.set",
        json!({"paperId":paper_id,"status":"Important"}),
    )
    .unwrap();
    let pdf = temp.path().join("attachment.pdf");
    fs::write(&pdf, b"%PDF-1.7\nfixture source").unwrap();
    let library = core.source_library(&first).unwrap();
    let attachment = json!({"key":"ATTA1234","paperId":paper_id,"parentKey":first["key"],"libraryIdentity":library,"itemType":"attachment","contentType":"application/pdf","path":pdf,"filename":"attachment.pdf","available":true});
    core.db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO attachments(key,paper_id,data,cached_at) VALUES(?1,?2,?3,?4)",
            params!["ATTA1234", paper_id, attachment.to_string(), now()],
        )
        .unwrap();
    let external = json!({"key":"","doi":"https://doi.org/10.1234/SHARED","title":"Publisher title variant","authors":["External Author"],"year":2025,"venue":"External Journal","collections":[],"tags":[],"openalexId":"https://openalex.org/W123","source":"OpenAlex"});
    let merged = core.save_paper(external.clone()).unwrap();
    assert_eq!(merged["id"], first["id"]);
    assert_eq!(merged["key"], "TEST1234");
    assert_eq!(merged["title"], zotero["title"]);
    assert_eq!(merged["source"], "zotero-local-api");
    assert_eq!(merged["authors"], zotero["authors"]);
    assert_eq!(merged["collections"], zotero["collections"]);
    assert_eq!(merged["status"], "Important");
    assert_eq!(
        merged["sourceMetadata"]["OpenAlex"]["title"],
        "Publisher title variant"
    );
    assert!(merged["metadataConflicts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["field"] == "title"));
    let conflict_count = merged["metadataConflicts"].as_array().unwrap().len();
    assert_eq!(
        core.save_paper(external).unwrap()["metadataConflicts"]
            .as_array()
            .unwrap()
            .len(),
        conflict_count
    );
    assert_eq!(
        core.call("reader.load", json!({"paperId":paper_id}))
            .unwrap()["attachmentKey"],
        "ATTA1234"
    );
    let mut refreshed = zotero;
    refreshed["collections"] = json!([]);
    refreshed["tags"] = json!([]);
    refreshed["version"] = json!(2);
    let clean = core.save_paper(refreshed).unwrap();
    assert_eq!(clean["collections"], json!([]));
    assert_eq!(clean["tags"], json!([]));
    let enriched=core.save_paper(json!({"doi":"10.1234/shared","title":"Another external title","collections":["REMOTE01"],"tags":["external"],"source":"Crossref"})).unwrap();
    assert_eq!(enriched["collections"], json!([]));
    assert_eq!(enriched["tags"], json!([]));
    assert_eq!(enriched["key"], "TEST1234");
    assert_eq!(enriched["source"], "zotero-local-api");
    assert_eq!(enriched["openalexId"], "https://openalex.org/W123");
}
#[test]
fn external_first_merge_and_legacy_json_key_recover_without_changing_internal_id() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    let external = core
        .save_paper(
            json!({"doi":"10.1234/order","title":"External original title","source":"Crossref"}),
        )
        .unwrap();
    let merged=core.save_paper(json!({"key":"TEST1234","doi":"10.1234/order","title":"Zotero curated title","collections":["COLL1234"],"tags":[],"source":"zotero-local-api"})).unwrap();
    assert_eq!(merged["id"], external["id"]);
    assert_eq!(merged["source"], "zotero-local-api");
    assert_eq!(
        merged["sourceMetadata"]["Crossref"]["title"],
        "External original title"
    );
    assert!(!merged["metadataConflicts"].as_array().unwrap().is_empty());
    let mut broken = merged.clone();
    broken.as_object_mut().unwrap().remove("key");
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE papers SET metadata=?1 WHERE id=?2",
            params![broken.to_string(), text(&merged, "id")],
        )
        .unwrap();
    let repaired=core.save_paper(json!({"doi":"10.1234/order","title":"New external metadata","key":"","collections":[],"source":"OpenAlex"})).unwrap();
    assert_eq!(repaired["key"], "TEST1234");
    assert_eq!(repaired["id"], external["id"]);
    assert_eq!(repaired["collections"], json!(["COLL1234"]));
}
