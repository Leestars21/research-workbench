use super::*;

fn setup() -> (tempfile::TempDir, Core, Value, Value) {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    let source = core
        .save_paper(
            json!({"title":"Citing paper fixture","doi":"10.1234/citing","source":"fixture"}),
        )
        .unwrap();
    let target = core
        .save_paper(json!({"title":"Cited paper fixture","doi":"10.1234/cited","source":"fixture"}))
        .unwrap();
    (temp, core, source, target)
}
fn context(source: &Value, target: &Value) -> Value {
    json!({"sourcePaperId":source["id"],"targetPaperId":target["id"],"quote":"The reproduced results agree with the reported calibration [7].","page":5,"source":"fixture.pdf","sourceParser":"PDF.js/test-fixture","verification":"pending"})
}

#[test]
fn citation_count_cannot_supply_semantics_and_context_edits_invalidate_review() {
    let (_temp, core, source, target) = setup();
    let edge = json!({"source":source["id"],"target":target["id"],"citationCount":500,"sourceName":"fixture-count"});
    core.db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO citations(source_id,target_id,data) VALUES(?1,?2,?3)",
            params![text(&source, "id"), text(&target, "id"), edge.to_string()],
        )
        .unwrap();
    let args = json!({"sourcePaperId":source["id"],"targetPaperId":target["id"]});
    assert_eq!(
        core.call("citations.classification", args.clone()).unwrap()["classification"],
        "unknown"
    );
    let mut request = context(&source, &target);
    request["quote"] = json!("");
    assert!(core
        .call("citations.context.save", request.clone())
        .is_err());
    request = context(&source, &target);
    let saved = core
        .call("citations.context.save", request.clone())
        .unwrap();
    let context_id = saved["context"]["id"].clone();
    assert!(core
        .call(
            "citations.context.classify",
            json!({"id":context_id,"classification":"supporting","confirmed":true})
        )
        .is_err());
    request["id"] = context_id.clone();
    request["verification"] = json!("verified");
    assert!(core
        .call("citations.context.save", request.clone())
        .is_err());
    request["confirmed"] = json!(true);
    core.call("citations.context.save", request.clone())
        .unwrap();
    assert!(core
        .call(
            "citations.context.classify",
            json!({"id":context_id,"classification":"supporting"})
        )
        .is_err());
    let classified = core
        .call(
            "citations.context.classify",
            json!({"id":context_id,"classification":"supporting","confirmed":true}),
        )
        .unwrap();
    assert_eq!(
        classified["context"]["classificationMethod"],
        "human-context-review"
    );
    assert_eq!(
        core.call("citations.classification", args.clone()).unwrap()["classification"],
        "supporting"
    );
    request["quote"] = json!("Changed excerpt requires a new review.");
    request["verification"] = json!("pending");
    core.call("citations.context.save", request).unwrap();
    assert_eq!(
        core.call("citations.classification", args).unwrap()["classification"],
        "unknown"
    );
    let stored: String = core
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT data FROM citations WHERE source_id=?1 AND target_id=?2",
            params![text(&source, "id"), text(&target, "id")],
            |r| r.get(0),
        )
        .unwrap();
    let edge: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(edge["citationCount"], 500);
    assert_eq!(edge["classification"], "unknown");
}
#[test]
fn citation_summary_retains_conflicting_human_contexts() {
    let (_temp, core, source, target) = setup();
    for class in ["supporting", "contrasting"] {
        let mut request = context(&source, &target);
        request["verification"] = json!("verified");
        request["confirmed"] = json!(true);
        let saved = core.call("citations.context.save", request).unwrap();
        core.call(
            "citations.context.classify",
            json!({"id":saved["context"]["id"],"classification":class,"confirmed":true}),
        )
        .unwrap();
    }
    let summary = core
        .call(
            "citations.classification",
            json!({"sourcePaperId":source["id"],"targetPaperId":target["id"]}),
        )
        .unwrap();
    assert_eq!(summary["classification"], "mixed");
    assert_eq!(summary["classifiedContexts"], 2);
    assert_eq!(
        core.call(
            "citations.context.list",
            json!({"targetPaperId":target["id"]})
        )
        .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
#[test]
fn notes_fulltext_updates_and_backlinks_are_traceable() {
    let (_temp, core, _source, target) = setup();
    let a = core
        .call(
            "notes.save",
            json!({"title":"标定方法","content":"Bayesian prior distributions"}),
        )
        .unwrap()["note"]
        .clone();
    let b=core.call("notes.save",json!({"title":"阅读问题","content":format!("[[标定方法]] [[note:{}|方法]] [来源](rwb://paper/{}?page=5)",text(&a,"id"),text(&target,"id"))})).unwrap()["note"].clone();
    assert_eq!(
        core.call("notes.search", json!({"query":"Bayesian"}))
            .unwrap()["items"][0]["id"],
        a["id"]
    );
    let backlinks = core
        .call("notes.backlinks", json!({"noteId":a["id"]}))
        .unwrap();
    assert_eq!(backlinks["items"][0]["id"], b["id"]);
    assert!(backlinks["items"][0]["matchTypes"]
        .as_array()
        .unwrap()
        .contains(&json!("note-id")));
    assert_eq!(
        core.call("notes.backlinks", json!({"paperId":target["id"]}))
            .unwrap()["items"][0]["id"],
        b["id"]
    );
    core.call(
        "notes.save",
        json!({"id":a["id"],"title":"标定方法","content":"Likelihood measurement model"}),
    )
    .unwrap();
    assert!(core
        .call("notes.search", json!({"query":"Bayesian"}))
        .unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        core.call("notes.search", json!({"query":"likelihood"}))
            .unwrap()["items"][0]["id"],
        a["id"]
    );
    core.call(
        "notes.save",
        json!({"title":"标定方法","content":"同名笔记"}),
    )
    .unwrap();
    let outgoing = core
        .call("notes.backlinks", json!({"noteId":b["id"]}))
        .unwrap();
    assert!(outgoing["outgoing"]
        .as_array()
        .unwrap()
        .iter()
        .any(|link| link["target"] == "标定方法" && link["ambiguous"] == true));
}
#[test]
fn schema_one_migration_indexes_existing_notes() {
    let temp = tempfile::tempdir().unwrap();
    let db = Connection::open(temp.path().join("workbench.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE notes(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL DEFAULT '',title TEXT NOT NULL,content TEXT NOT NULL,updated_at TEXT NOT NULL); INSERT INTO notes VALUES('legacy-note','','旧笔记','posterior predictive evidence','2026-11-01T00:00:00Z'); PRAGMA user_version=1;").unwrap();
    drop(db);
    let core = Core::open(temp.path()).unwrap();
    assert_eq!(core.call("status", json!({})).unwrap()["schemaVersion"], crate::SCHEMA_VERSION);
    assert_eq!(
        core.call("notes.search", json!({"query":"posterior"}))
            .unwrap()["items"][0]["id"],
        "legacy-note"
    );
}
