use super::*;
use rusqlite::types::Value as SqlValue;

fn core() -> (tempfile::TempDir, Core) {
    let (temp, core) = crate::test_support::core();
    core.db.lock().unwrap().execute_batch(SCHEMA).unwrap();
    (temp, core)
}

fn project_with(core: &Core, members: Value) -> Value {
    let mut value = json!({"name":"Synthetic project","question":"Research calibration","description":"Human research description"});
    for key in ["paperIds", "noteIds", "sessionIds"] {
        if let Some(field) = members.get(key) {
            value[key] = field.clone();
        }
    }
    core.call("projects.save", value).unwrap()
}
fn note(core: &Core, title: &str, content: &str) -> Value {
    core.call("notes.save", json!({"title":title,"content":content}))
        .unwrap()["note"]
        .clone()
}
fn legacy_session(core: &Core, identity: &str, messages: Value) -> Value {
    let session = json!({"id":identity,"title":"Saved human discussion","messages":messages,"draft":"Unsent original","providerThreadId":"retained-original-thread"});
    core.db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO agent_sessions VALUES(?1,?2,'original-time')",
            params![identity, session.to_string()],
        )
        .unwrap();
    session
}
fn build(core: &Core, project: &Value, mode: &str, question: &str, selected: Value) -> Value {
    core.context_project_build(&json!({"question":question,"scope":{"kind":"project","projectId":project["id"],"mode":mode,"selected":selected}})).unwrap()
}
fn verify(core: &Core, bundle: &Value) -> CoreResult<Value> {
    core.context_project_verify(&json!({"bundle":bundle,"question":bundle["question"]}))
}
fn rehash(bundle: &mut Value) {
    bundle["snapshot"]
        .as_object_mut()
        .unwrap()
        .remove("bundleFingerprint");
    bundle["snapshot"]["bundleFingerprint"] = json!(fingerprint(bundle));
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

fn all_rows(db: &Connection) -> BTreeMap<String, Vec<String>> {
    let mut statement = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap();
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    names
        .into_iter()
        .map(|name| {
            let mut statement = db
                .prepare(&format!("SELECT * FROM \"{}\"", name.replace('"', "\"\"")))
                .unwrap();
            let count = statement.column_count();
            let mut rows = statement
                .query_map([], |row| {
                    Ok(format!(
                        "{:?}",
                        (0..count)
                            .map(|index| row.get::<_, SqlValue>(index))
                            .collect::<Result<Vec<_>, _>>()?
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            rows.sort();
            (name, rows)
        })
        .collect()
}

#[test]
fn additive_project_schema_preserves_every_frozen_schema_two_three_four_table_and_original_file() {
    for (version, ddl) in [
        (
            2,
            include_str!("../tests/fixtures/agent-data-schema-0.1.4.sql"),
        ),
        (
            3,
            include_str!("../tests/fixtures/agent-data-schema-0.1.5.sql"),
        ),
        (
            4,
            include_str!("../tests/fixtures/agent-data-schema-0.1.5-stage-b.sql"),
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("human-original.md");
        fs::write(&original, b"Original human note\r\n$x=5$ MPa").unwrap();
        let expected_file = fs::read(&original).unwrap();
        let db = Connection::open(temp.path().join("workbench.sqlite")).unwrap();
        db.execute_batch(ddl).unwrap();
        if version < 4 {
            db.pragma_update(None, "user_version", version).unwrap();
        }
        // These records are inserted into each frozen schema, never produced by downgrading current data.
        db.execute(
            "INSERT INTO notes VALUES('old-note','','Human original','$x=5$ MPa','old-time')",
            [],
        )
        .unwrap();
        db.execute("INSERT INTO projects VALUES('old-project',?1)",[json!({"id":"old-project","name":"Human project","noteIds":["old-note"],"custom":{"preserved":true}}).to_string()]).unwrap();
        db.execute("INSERT INTO agent_sessions VALUES('old-session',?1,'old-time')",[json!({"id":"old-session","messages":[{"role":"assistant","text":"Old discussion"}],"providerThreadId":"old-retained-thread"}).to_string()]).unwrap();
        let expected = all_rows(&db);
        let sql_version: i64 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(sql_version, version);
        eprintln!(
            "Frozen Schema {version}: {} tables and {} rows retained; fixture SHA256 {}",
            expected.len(),
            expected.values().map(Vec::len).sum::<usize>(),
            hash(ddl.as_bytes())
        );
        for _ in 0..2 {
            db.execute_batch(SCHEMA).unwrap();
            assert!(schema_complete(&db).unwrap());
            let current = all_rows(&db);
            for (table, rows) in &expected {
                assert_eq!(current[table], *rows, "Schema {version}: {table}");
            }
            assert_eq!(
                db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                version
            );
            assert_eq!(fs::read(&original).unwrap(), expected_file);
        }
        assert!(retained_trees(&db).unwrap().is_empty());
        drop(db);
        let reopened = Connection::open(temp.path().join("workbench.sqlite")).unwrap();
        let current = all_rows(&reopened);
        for (table, rows) in &expected {
            assert_eq!(current[table], *rows, "Reopen schema {version}: {table}");
        }
    }
}

#[test]
fn import_preview_is_read_only_and_confirm_keeps_original_with_immutable_reused_and_historical_versions(
) {
    let (temp, core) = core();
    let project = project_with(&core, json!({}));
    let source = temp.path().join("human.md");
    fs::write(&source, "Human $x=5$\r\n").unwrap();
    let before = all_rows(&core.db.lock().unwrap());
    let original = fs::read(&source).unwrap();
    let preview = core
        .project_import_preview(&json!({"projectId":project["id"],"path":source}))
        .unwrap()["preview"]
        .clone();
    assert_eq!(all_rows(&core.db.lock().unwrap()), before);
    assert!(!core.paths.vault_dir.join("projects").exists());
    assert_eq!(fs::read(&source).unwrap(), original);
    assert!(core
        .project_import_confirm(&json!({"preview":preview}))
        .is_err());
    let saved = core
        .project_import_confirm(&json!({"preview":preview,"confirmed":true}))
        .unwrap();
    let first = saved["file"].clone();
    assert_eq!(first["version"], "1");
    assert_eq!(fs::read(&source).unwrap(), original);
    let read = core
        .project_knowledge_read(&json!({"projectId":project["id"],"id":first["id"]}))
        .unwrap();
    assert_eq!(read["text"], "Human $x=5$\r\n");
    let reused_preview = core
        .project_import_preview(&json!({"projectId":project["id"],"path":source}))
        .unwrap()["preview"]
        .clone();
    assert_eq!(
        core.project_import_confirm(&json!({"preview":reused_preview,"confirmed":true}))
            .unwrap()["reused"],
        true
    );
    fs::write(&source, "Human $x=6$\r\n").unwrap();
    let changed = fs::read(&source).unwrap();
    let next = core
        .project_import_preview(&json!({"projectId":project["id"],"path":source}))
        .unwrap()["preview"]
        .clone();
    let second = core
        .project_import_confirm(&json!({"preview":next,"confirmed":true}))
        .unwrap()["file"]
        .clone();
    assert_eq!(second["id"], first["id"]);
    assert_eq!(second["version"], "2");
    assert_eq!(fs::read(&source).unwrap(), changed);
    assert_eq!(
        fs::read(
            core.paths
                .vault_dir
                .join(text(&first, "relativeRoot"))
                .join("human.md")
        )
        .unwrap(),
        original
    );
    assert_eq!(retained_trees(&core.db.lock().unwrap()).unwrap().len(), 2);
}

#[test]
fn import_directory_preserves_binary_empty_subdirectory_and_requires_registered_relative_read_path()
{
    let (temp, core) = core();
    let project = project_with(&core, json!({}));
    let directory = temp.path().join("research-material");
    fs::create_dir_all(directory.join("empty")).unwrap();
    fs::create_dir(directory.join("nested")).unwrap();
    fs::write(directory.join("nested/a.md"), "中文原文\r\n$x=1$").unwrap();
    fs::write(directory.join("plot.pdf"), [0, 255, 7]).unwrap();
    let original = managed_files::scan_tree(&directory, &limits()).unwrap();
    let file = import(&core, &project, &directory);
    let root = core.paths.vault_dir.join(text(&file, "relativeRoot"));
    assert!(root.join("empty").is_dir());
    assert_eq!(
        managed_files::scan_tree(&root, &limits()).unwrap(),
        original
    );
    assert_eq!(
        managed_files::scan_tree(&directory, &limits()).unwrap(),
        original
    );
    assert!(core
        .project_knowledge_read(&json!({"projectId":project["id"],"id":file["id"]}))
        .unwrap()["text"]
        .is_null());
    assert_eq!(
        core.project_knowledge_read(
            &json!({"projectId":project["id"],"id":file["id"],"path":"nested/a.md"})
        )
        .unwrap()["text"],
        "中文原文\r\n$x=1$"
    );
    assert!(core
        .project_knowledge_read(
            &json!({"projectId":project["id"],"id":file["id"],"path":"../a.md"})
        )
        .is_err());
    assert!(core
        .project_knowledge_read(
            &json!({"projectId":project["id"],"id":file["id"],"path":"unregistered.md"})
        )
        .is_err());
    assert!(core
        .project_knowledge_read(
            &json!({"projectId":project["id"],"id":file["id"],"path":"plot.pdf"})
        )
        .unwrap()["text"]
        .is_null());
    let bundle = build(&core, &project, "all", "解释原文", json!({}));
    assert!(bundle["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning["code"] == "not-searchable-text"));
    assert_eq!(verify(&core, &bundle).unwrap()["valid"], true);
}

#[test]
fn stale_source_same_length_project_change_and_duplicate_preview_reject_before_overwrite() {
    let (temp, core) = core();
    let project = project_with(&core, json!({}));
    let source = temp.path().join("human.md");
    fs::write(&source, "Human original 1").unwrap();
    let preview = core
        .project_import_preview(&json!({"projectId":project["id"],"path":source}))
        .unwrap()["preview"]
        .clone();
    fs::write(&source, "Human original 2").unwrap();
    assert!(core
        .project_import_confirm(&json!({"preview":preview,"confirmed":true}))
        .is_err());
    assert!(!core.paths.vault_dir.join("projects/.staging").exists());
    let preview = core
        .project_import_preview(&json!({"projectId":project["id"],"path":source}))
        .unwrap()["preview"]
        .clone();
    core.call("projects.save",json!({"id":project["id"],"expectedUpdatedAt":project["updatedAt"],"description":"Edited by human"})).unwrap();
    assert!(core
        .project_import_confirm(&json!({"preview":preview,"confirmed":true}))
        .is_err());
    let current = core
        .call("projects.get", json!({"id":project["id"]}))
        .unwrap()["project"]
        .clone();
    let first = core
        .project_import_preview(&json!({"projectId":current["id"],"path":source}))
        .unwrap()["preview"]
        .clone();
    let second = core
        .project_import_preview(&json!({"projectId":current["id"],"path":source}))
        .unwrap()["preview"]
        .clone();
    let file = core
        .project_import_confirm(&json!({"preview":first,"confirmed":true}))
        .unwrap()["file"]
        .clone();
    assert!(core
        .project_import_confirm(&json!({"preview":second,"confirmed":true}))
        .is_err());
    assert_eq!(
        core.project_knowledge_read(&json!({"projectId":current["id"],"id":file["id"]}))
            .unwrap()["text"],
        "Human original 2"
    );
}

#[test]
fn invalid_utf8_and_corrupt_managed_file_report_partial_coverage_without_reading_unrelated_files_for_notes(
) {
    let (temp, core) = core();
    let human = note(&core, "可用笔记", "层间剪切实验记录");
    let project = project_with(&core, json!({"noteIds":[human["id"]]}));
    let bad = temp.path().join("invalid.txt");
    fs::write(&bad, [255, 254, 0]).unwrap();
    let invalid = import(&core, &project, &bad);
    let bundle = build(&core, &project, "all", "实验记录", json!({}));
    assert!(bundle["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value["code"] == "file-text-failed"));
    assert_eq!(bundle["stats"]["complete"], false);
    assert!(bundle["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["sourceKind"] == "note"));
    assert!(core
        .project_knowledge_read(&json!({"projectId":project["id"],"id":invalid["id"]}))
        .is_err());
    fs::write(
        core.paths
            .vault_dir
            .join(text(&invalid, "relativeRoot"))
            .join("invalid.txt"),
        [0, 0, 0],
    )
    .unwrap();
    let note_bundle = build(&core, &project, "notes", "实验记录", json!({}));
    assert_eq!(verify(&core, &note_bundle).unwrap()["valid"], true);
    let partial = build(&core, &project, "all", "实验记录", json!({}));
    assert!(partial["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value["code"] == "file-source-failed"));
    assert_eq!(verify(&core, &partial).unwrap()["valid"], true);
}

#[test]
fn project_modes_only_read_current_members_and_empty_selected_never_falls_back() {
    let (_temp, core) = core();
    let inside = note(&core, "Current member", "inside calibration");
    let outside = note(&core, "Outside member", "OUTSIDE SECRET calibration");
    let project = project_with(&core, json!({"noteIds":[inside["id"]]}));
    let other = project_with(&core, json!({"noteIds":[outside["id"]]}));
    let bundle = build(&core, &project, "notes", "calibration", json!({}));
    assert!(bundle["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["sourceKind"] == "note" && item["quote"] != outside["content"]));
    assert_eq!(verify(&core, &bundle).unwrap()["verifiedSources"], 1);
    assert!(
        build(&core, &project, "papers", "calibration", json!({}))["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        build(&core, &project, "selected", "calibration", json!({}))["sources"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(core.context_project_build(&json!({"question":"calibration","scope":{"kind":"project","projectId":project["id"],"mode":"selected","selected":{"noteIds":[outside["id"]]}}})).is_err());
    let source=core.context_project_build(&json!({"question":"calibration","scope":{"kind":"project","projectId":other["id"],"mode":"notes"}})).unwrap();
    assert!(source["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["sourceId"] == outside["id"]));
    assert_eq!(core.call("context.build",json!({"question":"calibration","scope":{"kind":"project","projectId":project["id"],"mode":"notes"}})).unwrap()["bundleKind"],"project");
}

#[test]
fn chinese_bigrams_find_vocabulary_not_in_glossary_and_query_does_not_replace_bound_question() {
    let (_temp, core) = core();
    let human = note(&core, "层间剪切", "层间剪切的载荷记录。\n保留原始测量。");
    let project = project_with(&core, json!({"noteIds":[human["id"]]}));
    let question = "请整理这份记录";
    let bundle=core.context_project_build(&json!({"question":question,"scope":{"kind":"project","projectId":project["id"],"mode":"auto","query":"层间剪切"}})).unwrap();
    assert!(bundle["retrieval"]["terms"]
        .as_array()
        .unwrap()
        .contains(&json!("层间")));
    assert!(bundle["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["sourceId"] == human["id"]));
    assert_eq!(bundle["question"], question);
    assert_eq!(verify(&core, &bundle).unwrap()["valid"], true);
    assert!(core
        .context_project_verify(&json!({"bundle":bundle,"question":"层间剪切"}))
        .is_err());
    let none = build(&core, &project, "auto", "unrelated-only-term", json!({}));
    assert!(none["items"].as_array().unwrap().is_empty());
}

#[test]
fn saved_discussion_is_local_evidence_and_legacy_rows_remain_exactly_unchanged() {
    let (_temp, core) = core();
    let session = legacy_session(
        &core,
        "saved-session",
        json!([{"role":"user","text":"Human calibration question"},{"role":"assistant","text":"Historical AI calibration answer"},{"role":"assistant","text":"Failed AI draft","status":"failed"}]),
    );
    let project = project_with(&core, json!({"sessionIds":[session["id"]]}));
    let before = all_rows(&core.db.lock().unwrap());
    let bundle = build(&core, &project, "all", "calibration", json!({}));
    let discussions: Vec<_> = bundle["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["sourceKind"] == "discussion")
        .collect();
    assert_eq!(discussions.len(), 2);
    for item in discussions {
        assert_eq!(item["level"], "saved-discussion");
        assert!(item["paperId"].is_null());
        assert!(item["page"].is_null());
        assert_eq!(item["pageLinkable"], false);
    }
    assert_eq!(verify(&core, &bundle).unwrap()["valid"], true);
    assert_eq!(all_rows(&core.db.lock().unwrap()), before);
    let chosen = build(
        &core,
        &project,
        "selected",
        "calibration",
        json!({"messageIds":["legacy-saved-session-1"]}),
    );
    assert_eq!(chosen["items"].as_array().unwrap().len(), 1);
    assert!(chosen["items"][0]["quote"]
        .as_str()
        .unwrap()
        .starts_with("Historical AI"));
    assert_eq!(verify(&core, &chosen).unwrap()["valid"], true);
}

#[test]
fn note_and_discussion_same_length_mutations_invalidate_prepared_bundle_without_timestamp_changes()
{
    let (_temp, core) = core();
    let human = note(&core, "Human note", "calibration value 1");
    let session = legacy_session(
        &core,
        "saved-session",
        json!([{"role":"assistant","text":"Historical value 1"}]),
    );
    let project = project_with(
        &core,
        json!({"noteIds":[human["id"]],"sessionIds":[session["id"]]}),
    );
    let notes = build(&core, &project, "notes", "calibration", json!({}));
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE notes SET content='calibration value 2' WHERE id=?1",
            [text(&human, "id")],
        )
        .unwrap();
    assert!(verify(&core, &notes).is_err());
    let discussion = build(
        &core,
        &project,
        "selected",
        "Historical",
        json!({"sessionIds":[session["id"]]}),
    );
    let mut changed = session.clone();
    changed["messages"][0]["text"] = json!("Historical value 2");
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE agent_sessions SET data=?1 WHERE id=?2",
            params![changed.to_string(), text(&session, "id")],
        )
        .unwrap();
    assert!(verify(&core, &discussion).is_err());
}

#[test]
fn note_recycle_and_restore_changes_lifecycle_and_does_not_revalidate_old_bundle() {
    let (_temp, core) = core();
    let human = note(&core, "Human", "Original content");
    let project = project_with(&core, json!({"noteIds":[human["id"]]}));
    let old = build(&core, &project, "notes", "Original", json!({}));
    let removed = core
        .call(
            "notes.delete",
            json!({"id":human["id"],"expectedUpdatedAt":human["updatedAt"],"confirmed":true}),
        )
        .unwrap();
    assert!(verify(&core, &old).is_err());
    assert!(
        build(&core, &project, "notes", "Original", json!({}))["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(core.context_project_build(&json!({"question":"Original","scope":{"kind":"project","projectId":project["id"],"mode":"selected","selected":{"noteIds":[human["id"]]}}})).is_err());
    core.call(
        "local.trash.restore",
        json!({"trashId":removed["trash"]["id"],"confirmed":true}),
    )
    .unwrap();
    assert!(verify(&core, &old).is_err());
    assert_eq!(
        verify(
            &core,
            &build(&core, &project, "notes", "Original", json!({}))
        )
        .unwrap()["valid"],
        true
    );
}

#[test]
fn bundle_verification_rejects_quote_identity_page_line_and_scope_locator_tampering_after_rehash() {
    let (_temp, core) = core();
    let human = note(&core, "Human", "First line\nSecond line calibration");
    let project = project_with(&core, json!({"noteIds":[human["id"]]}));
    let bundle = build(&core, &project, "notes", "calibration", json!({}));
    for (field, value) in [
        ("quote", json!("Fake quote")),
        ("text", json!("Fake quote")),
        ("sourceKind", json!("paper")),
        ("paperId", json!("fake-paper")),
        ("page", json!(1)),
        ("pageLinkable", json!(true)),
        ("level", json!("fulltext-pdf-text")),
        ("sourceId", json!("other-note")),
    ] {
        let mut changed = bundle.clone();
        changed["items"][0][field] = value;
        rehash(&mut changed);
        assert!(verify(&core, &changed).is_err(), "{field}");
    }
    for (field, value) in [
        ("lineStart", json!(99)),
        ("lineEnd", json!(99)),
        ("noteId", json!("other-note")),
    ] {
        let mut changed = bundle.clone();
        changed["items"][0]["locator"][field] = value;
        rehash(&mut changed);
        assert!(verify(&core, &changed).is_err(), "locator {field}");
    }
    let mut changed = bundle.clone();
    changed["scope"]["mode"] = json!("selected");
    changed["scope"]["selected"] = json!({});
    changed["snapshot"]["scopeFingerprint"] = json!(fingerprint(&changed["scope"]));
    rehash(&mut changed);
    assert!(verify(&core, &changed).is_err());
}

#[test]
fn malformed_scope_unknown_selection_groups_and_wrong_types_reject_without_global_fallback() {
    let (_temp, core) = core();
    let project = project_with(&core, json!({}));
    for change in [
        json!({"mode":7}),
        json!({"query":[]}),
        json!({"selected":[]}),
        json!({"selected":{"unknownIds":[]}}),
        json!({"selected":{"noteIds":7}}),
        json!({"maxCharacters":"2000"}),
        json!({"unknownScope":true}),
    ] {
        let mut scope = json!({"kind":"project","projectId":project["id"],"mode":"all"});
        for (key, value) in change.as_object().unwrap() {
            scope[key] = value.clone();
        }
        assert!(
            core.context_project_build(&json!({"question":"question","scope":scope}))
                .is_err(),
            "{change}"
        );
    }
}

#[test]
fn long_unicode_sources_share_budget_and_preserve_exact_scalar_ranges() {
    let (_temp, core) = core();
    let first = note(&core, "First", &"测量🧪 calibration。\n".repeat(500));
    let second = note(&core, "Second", &"实验🌿 validation。\n".repeat(500));
    let project = project_with(&core, json!({"noteIds":[first["id"],second["id"]]}));
    let bundle=core.context_project_build(&json!({"question":"calibration validation","scope":{"kind":"project","projectId":project["id"],"mode":"notes"},"maxCharacters":3000})).unwrap();
    assert!(bundle["stats"]["used"].as_u64().unwrap() <= 3000);
    assert_eq!(
        bundle["sources"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|source| source["included"].as_u64().unwrap() > 0)
            .count(),
        2
    );
    assert!(bundle["sources"]
        .as_array()
        .unwrap()
        .iter()
        .all(|source| source["truncated"] == true));
    assert_eq!(verify(&core, &bundle).unwrap()["valid"], true);
}

#[test]
fn project_question_keeps_late_code_notebook_cells_and_both_papers_within_existing_limits() {
    let (temp, core) = core();
    let mut papers = Vec::new();
    for index in 0..2 {
        let body = format!("Bayes by Backprop posterior predictive calibration paper {index}");
        let pdf = temp.path().join(format!("paper-{index}.pdf"));
        fs::write(&pdf, crate::attachment_tests::pdf(&body, 1)).unwrap();
        let paper = core.save_paper(json!({"id":format!("local-pdf-balanced-{index}"),"title":format!("Paper {index}"),"source":"local-pdf","pdfPath":pdf})).unwrap();
        let loaded = core.call("reader.load",json!({"paperId":paper["id"],"attachmentKey":"local"})).unwrap();
        core.call("fulltext.index.pages",json!({"paperId":paper["id"],"attachmentKey":"local","sha256":loaded["sha256"],"pageCount":1,"pages":[{"page":1,"text":body}]})).unwrap();
        papers.push(paper["id"].clone());
    }
    let project = project_with(&core, json!({"paperIds":papers}));
    let mut files = Vec::new();
    for index in 0..2 {
        let folder = temp.path().join(format!("repository-{index}"));
        fs::create_dir(&folder).unwrap();
        let mut cells: Vec<_> = (0..350).map(|_|json!({"cell_type":"code","source":"unrelated_configuration = 0\n"})).collect();
        cells.push(json!({"cell_type":"code","source":"posterior_predictive_calibration = 7\n"}));
        fs::write(folder.join("a_notebook.ipynb"),json!({"cells":cells}).to_string()).unwrap();
        fs::write(folder.join("z_model.py"),"posterior predictive calibration model\n").unwrap();
        files.push(import(&core,&project,&folder));
    }
    for mode in ["auto", "all"] {
        let bundle = core.context_project_build(&json!({"question":"Bayes by Backprop posterior predictive calibration z_model.py","scope":{"kind":"project","projectId":project["id"],"mode":mode},"maxCharacters":4000})).unwrap();
        assert!(bundle["stats"]["sources"].as_u64().unwrap() <= MAX_DOCUMENTS as u64);
        assert!(bundle["stats"]["used"].as_u64().unwrap() <= 4000);
        let items = bundle["items"].as_array().unwrap();
        for paper in &papers { assert!(items.iter().any(|item| item["paperId"] == *paper && item["page"] == 1),"{mode}: missing paper"); }
        for file in &files {
            assert!(items.iter().any(|item|item["locator"]["fileId"]==file["id"] && item["locator"]["relativePath"]=="z_model.py"),"{mode}: missing late file");
            assert!(items.iter().any(|item|item["locator"]["fileId"]==file["id"] && item["locator"]["cellIndex"]==351),"{mode}: missing late cell");
        }
        if mode == "auto" { assert!(items.iter().all(|item| item["score"].as_u64().unwrap() > 0)); }
        assert_eq!(verify(&core,&bundle).unwrap()["valid"],true);
        if mode == "all" {
            let target = core.paths.vault_dir.join(text(&files[0],"relativeRoot")).join("z_model.py");
            fs::write(target,"posterior predictive calibration modeX\n").unwrap();
            assert!(verify(&core,&bundle).is_err());
        }
    }
}

#[test]
fn imported_content_same_length_change_invalidates_bundle_and_new_version_keeps_old_version() {
    let (temp, core) = core();
    let project = project_with(&core, json!({}));
    let source = temp.path().join("human.md");
    fs::write(&source, "Original calibration 1").unwrap();
    let first = import(&core, &project, &source);
    let old = build(
        &core,
        &project,
        "selected",
        "calibration",
        json!({"fileIds":[first["id"]]}),
    );
    assert_eq!(verify(&core, &old).unwrap()["valid"], true);
    fs::write(&source, "Original calibration 2").unwrap();
    let second = import(&core, &project, &source);
    assert_eq!(second["version"], "2");
    assert!(verify(&core, &old).is_err());
    assert_eq!(
        fs::read(
            core.paths
                .vault_dir
                .join(text(&first, "relativeRoot"))
                .join("human.md")
        )
        .unwrap(),
        b"Original calibration 1"
    );
    let current = build(
        &core,
        &project,
        "selected",
        "calibration",
        json!({"fileIds":[second["id"]]}),
    );
    fs::write(
        core.paths
            .vault_dir
            .join(text(&second, "relativeRoot"))
            .join("human.md"),
        "Original calibration 3",
    )
    .unwrap();
    assert!(verify(&core, &current).is_err());
}

#[test]
fn retained_versions_fail_closed_on_incomplete_or_corrupt_identity_and_legacy_absence_is_empty() {
    let db = Connection::open_in_memory().unwrap();
    assert!(retained_trees(&db).unwrap().is_empty());
    db.execute_batch(SCHEMA).unwrap();
    assert!(retained_trees(&db).unwrap().is_empty());
    db.execute("INSERT INTO project_knowledge_versions VALUES('bad','0','owner','outside/path','hash','{}','{}','old-time')",[]).unwrap();
    assert!(retained_trees(&db).is_err());
    db.execute_batch("DROP TABLE project_knowledge_versions")
        .unwrap();
    assert!(retained_trees(&db).is_err());
}

#[test]
fn paper_abstract_subset_and_metadata_version_changes_remain_traceable() {
    let (_temp, core) = core();
    let inside=core.save_paper(json!({"id":"inside-paper","title":"Inside original paper","abstract":"Calibration original abstract","version":1})).unwrap();
    let outside=core.save_paper(json!({"id":"outside-paper","title":"Outside paper","abstract":"OUTSIDE SECRET calibration","version":1})).unwrap();
    let project = project_with(&core, json!({"paperIds":[inside["id"]]}));
    let bundle = build(&core, &project, "papers", "calibration", json!({}));
    assert!(!bundle["items"].as_array().unwrap().is_empty());
    for item in bundle["items"].as_array().unwrap() {
        assert_eq!(item["paperId"], inside["id"]);
        assert_ne!(item["paperId"], outside["id"]);
        assert_eq!(item["level"], "metadata-abstract");
        assert!(item["page"].is_null());
        assert_eq!(item["pageLinkable"], false);
    }
    assert_eq!(verify(&core, &bundle).unwrap()["valid"], true);
    let mut changed = inside.clone();
    changed["version"] = json!(2);
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE papers SET metadata=?1 WHERE id=?2",
            params![changed.to_string(), text(&inside, "id")],
        )
        .unwrap();
    assert!(verify(&core, &bundle).is_err());
}

#[test]
fn unverified_project_parser_is_not_supplied_and_current_pdf_text_restores_physical_pages() {
    let f = crate::attachment_tests::fixture();
    f.core.db.lock().unwrap().execute_batch(SCHEMA).unwrap();
    let mut paper = f.paper.clone();
    paper["abstract"] = json!("Synthetic Bayesian calibration abstract.");
    f.core.save_paper(paper).unwrap();
    f.core.call("paper.detail", json!({"paperId":f.paper["id"]})).unwrap();
    let mapping_path = f.caches.join("101/_llm_source.json");
    let mut mapping: Value = serde_json::from_slice(&fs::read(&mapping_path).unwrap()).unwrap();
    mapping.as_object_mut().unwrap().remove("contentSha256");
    fs::write(&mapping_path, mapping.to_string()).unwrap();
    f.core.call("attachments.set", json!({"paperId":f.paper["id"],"attachmentKey":"ATTACHA1","role":"original","preferred":true})).unwrap();
    f.core.call("mineru.index", json!({"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"})).unwrap();
    let project = project_with(&f.core, json!({"paperIds":[f.paper["id"]]}));
    let before = build(&f.core, &project, "papers", "Bayesian calibration", json!({}));
    assert_eq!(before["preparationSources"][0]["level"], "metadata-abstract");
    assert_eq!(before["preparationSources"][0]["attachmentKey"], "ATTACHA1", "{}", before["preparationSources"]);
    assert!(before["items"].as_array().unwrap().iter().all(|item| item["level"] != "fulltext-mineru"));
    assert_eq!(verify(&f.core, &before).unwrap()["valid"], true);
    let loaded = f.core.call("reader.load", json!({"paperId":f.paper["id"],"attachmentKey":"ATTACHA1"})).unwrap();
    assert_eq!(before["preparationSources"][0]["sourceSnapshot"]["currentPdfSha256"], loaded["sha256"]);
    f.core.call("fulltext.index.pages", json!({"paperId":f.paper["id"],"attachmentKey":"ATTACHA1","sha256":loaded["sha256"],"pageCount":3,"pages":[{"page":1,"text":"English original"},{"page":2,"text":"English original"},{"page":3,"text":"English original"}]})).unwrap();
    let after = build(&f.core, &project, "papers", "English original", json!({}));
    assert_eq!(after["preparationSources"][0]["level"], "fulltext-pdf-text");
    assert!(!after["items"].as_array().unwrap().is_empty());
    assert!(after["items"].as_array().unwrap().iter().all(|item| item["level"] == "fulltext-pdf-text" && item["pageLinkable"] == true && item["page"].as_u64().is_some() && item["quote"] == "English original"));
    assert_eq!(verify(&f.core, &after).unwrap()["valid"], true);
}

#[test]
fn current_pdf_text_layer_has_real_page_provenance_and_same_length_pdf_or_index_change_invalidates_bundle(
) {
    let (temp, core) = core();
    let original_text = "Original calibration value 1.";
    let pdf = temp.path().join("synthetic.pdf");
    fs::write(&pdf, crate::attachment_tests::pdf(original_text, 1)).unwrap();
    let original = fs::read(&pdf).unwrap();
    let paper=core.save_paper(json!({"id":"local-pdf-project-test","title":"Synthetic original PDF","source":"local-pdf","pdfPath":pdf,"abstract":"Synthetic calibration abstract"})).unwrap();
    let loaded = core
        .call(
            "reader.load",
            json!({"paperId":paper["id"],"attachmentKey":"local"}),
        )
        .unwrap();
    core.call("fulltext.index.pages",json!({"paperId":paper["id"],"attachmentKey":"local","sha256":loaded["sha256"],"pageCount":1,"pages":[{"page":1,"text":original_text}]})).unwrap();
    let project = project_with(&core, json!({"paperIds":[paper["id"]]}));
    let bundle = build(&core, &project, "papers", "calibration", json!({}));
    assert!(!bundle["items"].as_array().unwrap().is_empty());
    for item in bundle["items"].as_array().unwrap() {
        assert_eq!(item["level"], "fulltext-pdf-text");
        assert_eq!(item["page"], 1);
        assert_eq!(item["pageLinkable"], true);
        assert_eq!(item["quote"], original_text);
    }
    assert_eq!(verify(&core, &bundle).unwrap()["valid"], true);
    core.db.lock().unwrap().execute("UPDATE attachment_index SET indexed_at='new-extraction-revision' WHERE paper_id=?1 AND attachment_key='local' AND parser='pdf-text'",[text(&paper,"id")]).unwrap();
    assert!(verify(&core, &bundle).is_err());
    let current = build(&core, &project, "papers", "calibration", json!({}));
    assert_eq!(verify(&core, &current).unwrap()["valid"], true);
    fs::write(
        &pdf,
        crate::attachment_tests::pdf("Original calibration value 2.", 1),
    )
    .unwrap();
    assert_eq!(fs::metadata(&pdf).unwrap().len(), original.len() as u64);
    assert!(verify(&core, &current).is_err());
    assert_eq!(
        fs::read(&pdf).unwrap(),
        crate::attachment_tests::pdf("Original calibration value 2.", 1)
    );
}

#[test]
fn shared_managed_backup_roundtrip_keeps_all_project_versions_and_refuses_existing_conflicts() {
    let (temp, core) = core();
    let project = project_with(&core, json!({}));
    let source = temp.path().join("human.md");
    fs::write(&source, "Original 1").unwrap();
    let first = import(&core, &project, &source);
    fs::write(&source, "Original 2").unwrap();
    let second = import(&core, &project, &source);
    let refs = retained_trees(&core.db.lock().unwrap()).unwrap();
    let backup = temp.path().join("project-backup");
    let manifest = managed_files::backup_trees(&core.paths.vault_dir, &backup, &refs).unwrap();
    let target = temp.path().join("restored-vault");
    assert_eq!(
        managed_files::restore_trees_verified(&target, &backup, &refs, &manifest).unwrap()
            ["installed"],
        2
    );
    assert_eq!(
        fs::read(target.join(text(&first, "relativeRoot")).join("human.md")).unwrap(),
        b"Original 1"
    );
    assert_eq!(
        fs::read(target.join(text(&second, "relativeRoot")).join("human.md")).unwrap(),
        b"Original 2"
    );
    fs::write(
        target.join(text(&first, "relativeRoot")).join("human.md"),
        "Conflict 1",
    )
    .unwrap();
    assert!(managed_files::restore_trees_verified(&target, &backup, &refs, &manifest).is_err());
    assert_eq!(
        fs::read(target.join(text(&first, "relativeRoot")).join("human.md")).unwrap(),
        b"Conflict 1"
    );
}

#[cfg(windows)]
#[test]
fn source_and_managed_staging_junctions_are_refused_without_modifying_target() {
    use std::process::Command;
    let (temp, core) = core();
    let project = project_with(&core, json!({}));
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("human.md"), "Human original").unwrap();
    let linked = temp.path().join("linked");
    let make_link = |link: &Path, target: &Path| {
        let script=format!("$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path '{}' -Target '{}' | Out-Null",link.display().to_string().replace('\'',"''"),target.display().to_string().replace('\'',"''"));
        assert!(Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &script])
            .status()
            .unwrap()
            .success());
    };
    make_link(&linked, &outside);
    assert!(core
        .project_import_preview(&json!({"projectId":project["id"],"path":linked}))
        .is_err());
    let preview = core
        .project_import_preview(&json!({"projectId":project["id"],"path":outside}))
        .unwrap()["preview"]
        .clone();
    fs::create_dir_all(core.paths.vault_dir.join("projects")).unwrap();
    make_link(&core.paths.vault_dir.join("projects/.staging"), &outside);
    assert!(core
        .project_import_confirm(&json!({"preview":preview,"confirmed":true}))
        .is_err());
    assert_eq!(
        fs::read(outside.join("human.md")).unwrap(),
        b"Human original"
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    fs::remove_dir(&linked).unwrap();
    fs::remove_dir(core.paths.vault_dir.join("projects/.staging")).unwrap();
}

#[test]
fn all_and_selected_paper_modes_cover_tail_beyond_lexical_top_twelve_and_keep_budget_receipt() {
    let (temp, core) = core();
    let body = format!(
        "{}\nFINAL_SOURCE_TAIL calibration",
        (0..25)
            .map(|index| format!(
                "calibration block {index} {}\n",
                "Human study description. ".repeat(90)
            ))
            .collect::<String>()
    );
    let pdf = temp.path().join("long-synthetic.pdf");
    fs::write(&pdf, crate::attachment_tests::pdf(&body, 1)).unwrap();
    let paper=core.save_paper(json!({"id":"local-pdf-long-project","title":"Long indexed synthetic paper","source":"local-pdf","pdfPath":pdf})).unwrap();
    let loaded = core
        .call(
            "reader.load",
            json!({"paperId":paper["id"],"attachmentKey":"local"}),
        )
        .unwrap();
    core.call("fulltext.index.pages",json!({"paperId":paper["id"],"attachmentKey":"local","sha256":loaded["sha256"],"pageCount":1,"pages":[{"page":1,"text":body}]})).unwrap();
    let project = project_with(&core, json!({"paperIds":[paper["id"]]}));
    for mode in ["all", "selected", "papers"] {
        let bundle=core.context_project_build(&json!({"question":"calibration","scope":{"kind":"project","projectId":project["id"],"mode":mode,"selected":{"paperIds":[paper["id"]]}},"maxCharacters":120_000})).unwrap();
        assert!(
            bundle["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| text(item, "quote").contains("FINAL_SOURCE_TAIL")),
            "{mode}"
        );
        assert_eq!(verify(&core, &bundle).unwrap()["valid"], true);
        assert!(bundle["stats"]["used"].as_u64().unwrap() <= 120_000);
    }
}

#[test]
fn failed_sql_registration_keeps_complete_immutable_copy_and_original_then_retries_without_overwrite(
) {
    let (temp, core) = core();
    let project = project_with(&core, json!({}));
    let source = temp.path().join("human.md");
    fs::write(&source, "Human original calibration").unwrap();
    let original = fs::read(&source).unwrap();
    let preview = core
        .project_import_preview(&json!({"projectId":project["id"],"path":source}))
        .unwrap()["preview"]
        .clone();
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER reject_project_import BEFORE INSERT ON project_knowledge_versions BEGIN SELECT RAISE(ABORT,'synthetic registration failure'); END;").unwrap();
    let before = all_rows(&core.db.lock().unwrap());
    assert!(core
        .project_import_confirm(&json!({"preview":preview,"confirmed":true}))
        .unwrap_err()
        .contains("synthetic registration failure"));
    assert_eq!(all_rows(&core.db.lock().unwrap()), before);
    assert_eq!(fs::read(&source).unwrap(), original);
    let stored = core.paths.vault_dir.join(format!(
        "projects/{}/knowledge/{}/1/content/human.md",
        text(&project, "id"),
        text(&preview, "id")
    ));
    assert_eq!(fs::read(&stored).unwrap(), original);
    core.db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_project_import;")
        .unwrap();
    let saved = core
        .project_import_confirm(&json!({"preview":preview,"confirmed":true}))
        .unwrap();
    assert_eq!(saved["publication"]["reused"], true);
    assert_eq!(fs::read(&stored).unwrap(), original);
}

#[test]
fn custom_vault_storage_and_project_recycle_reopen_keep_imported_files_and_foreign_reads_are_refused(
) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let chosen = temp.path().join("chosen-data-disk");
    crate::create_workspace(
        &json!({"path":root,"name":"Synthetic custom vault","paths":{"vaultDir":chosen}}),
    )
    .unwrap();
    let core = Core::open(&root).unwrap();
    core.put_setting("zoteroUrl", &json!("http://127.0.0.1:1"))
        .unwrap();
    core.put_setting("zoteroProfileDiscovery", &json!(false))
        .unwrap();
    core.db.lock().unwrap().execute_batch(SCHEMA).unwrap();
    let project = project_with(&core, json!({}));
    let other = project_with(&core, json!({}));
    let source = temp.path().join("human.md");
    fs::write(&source, "Human original").unwrap();
    let file = import(&core, &project, &source);
    assert!(chosen
        .join(text(&file, "relativeRoot"))
        .join("human.md")
        .is_file());
    assert!(!root.join("vault/projects").exists());
    assert!(core
        .project_knowledge_read(&json!({"projectId":other["id"],"id":file["id"]}))
        .is_err());
    let old = build(&core, &project, "all", "Human", json!({}));
    let removed = core
        .call(
            "projects.delete",
            json!({"id":project["id"],"expectedUpdatedAt":project["updatedAt"],"confirmed":true}),
        )
        .unwrap();
    assert!(verify(&core, &old).is_err());
    assert!(core
        .project_knowledge_read(&json!({"projectId":project["id"],"id":file["id"]}))
        .is_err());
    core.call(
        "local.trash.restore",
        json!({"trashId":removed["trash"]["id"],"confirmed":true}),
    )
    .unwrap();
    assert!(verify(&core, &old).is_err());
    assert_eq!(
        core.project_knowledge_read(&json!({"projectId":project["id"],"id":file["id"]}))
            .unwrap()["text"],
        "Human original"
    );
    drop(core);
    let reopened = Core::open(&root).unwrap();
    assert_eq!(reopened.paths.vault_dir, chosen);
    assert_eq!(
        reopened
            .project_knowledge_read(&json!({"projectId":project["id"],"id":file["id"]}))
            .unwrap()["text"],
        "Human original"
    );
    assert_eq!(fs::read(&source).unwrap(), b"Human original");
}

#[test]
fn project_code_and_config_files_keep_original_text_lines_and_binary_exclusion() {
    let (temp, core) = core();
    let project = project_with(&core, json!({}));
    let directory = temp.path().join("code-material");
    fs::create_dir(&directory).unwrap();
    let extensions = [
        "py",
        "pyi",
        "m",
        "c",
        "h",
        "cc",
        "cpp",
        "cxx",
        "hpp",
        "hxx",
        "ini",
        "cfg",
        "conf",
        "toml",
        "config",
        "properties",
        "json",
        "yaml",
        "yml",
    ];
    let body = "calibration 原始代码🧪\nvalue = 1";
    for extension in extensions {
        fs::write(directory.join(format!("source.{extension}")), body).unwrap();
    }
    fs::write(directory.join("opaque.bin"), "BINARY_MARKER calibration").unwrap();
    let file = import(&core, &project, &directory);
    for extension in extensions {
        let path = format!("source.{extension}");
        let read = core
            .project_knowledge_read(&json!({"projectId":project["id"],"id":file["id"],"path":path}))
            .unwrap();
        assert_eq!(read["text"], body, "{extension}");
        assert_eq!(read["locator"]["lineStart"], 1);
        assert_eq!(read["locator"]["lineEnd"], 2);
        assert!(read["locator"].get("cellIndex").is_none());
        assert_eq!(fs::read(directory.join(&path)).unwrap(), body.as_bytes());
    }
    let binary = core
        .project_knowledge_read(
            &json!({"projectId":project["id"],"id":file["id"],"path":"opaque.bin"}),
        )
        .unwrap();
    assert!(binary["text"].is_null());
    let bundle = build(
        &core,
        &project,
        "selected",
        "calibration",
        json!({"fileIds":[file["id"]]}),
    );
    let items = bundle["items"].as_array().unwrap();
    assert_eq!(items.len(), extensions.len());
    for extension in extensions {
        let path = format!("source.{extension}");
        let item = items
            .iter()
            .find(|item| item["locator"]["relativePath"] == path)
            .unwrap();
        assert_eq!(item["quote"], body);
        assert_eq!(item["locator"]["lineStart"], 1);
        assert_eq!(item["locator"]["lineEnd"], 2);
        assert!(item["page"].is_null());
    }
    assert!(!bundle.to_string().contains("BINARY_MARKER"));
    assert_eq!(verify(&core, &bundle).unwrap()["valid"], true);
}

#[test]
fn project_notebook_reads_only_cell_sources_and_verifies_cell_lines_and_raw_version() {
    let (temp, core) = core();
    let project = project_with(&core, json!({}));
    let path = temp.path().join("calibration.ipynb");
    let mut notebook = json!({
        "nbformat":4,"nbformat_minor":5,"metadata":{"note":"METADATA_MARKER"},
        "cells":[
            {"cell_type":"markdown","source":"# calibration\nMarkdown🧪"},
            {"cell_type":"raw","source":"RAW_MARKER calibration"},
            {"cell_type":"code","source":["alpha=","1\n","print(alpha)"],"execution_count":7,
             "outputs":[{"output_type":"display_data","data":{"text/plain":["OUTPUT_MARKER calibration"]}}]}
        ]
    });
    let original = serde_json::to_vec_pretty(&notebook).unwrap();
    fs::write(&path, &original).unwrap();
    let first = import(&core, &project, &path);
    let read = core
        .project_knowledge_read(&json!({"projectId":project["id"],"id":first["id"]}))
        .unwrap();
    assert_eq!(read["locator"]["lineBasis"], "notebook-cell");
    assert!(read["locator"].get("lineStart").is_none());
    assert!(read["locator"].get("lineEnd").is_none());
    assert_eq!(read["totalCells"], 2);
    assert_eq!(read["cells"][0]["text"], "# calibration\nMarkdown🧪");
    assert_eq!(read["cells"][0]["locator"]["cellIndex"], 1);
    assert_eq!(read["cells"][1]["text"], "alpha=1\nprint(alpha)");
    assert_eq!(read["cells"][1]["locator"]["cellIndex"], 3);
    assert_eq!(read["cells"][1]["locator"]["cellType"], "code");
    for cell in read["cells"].as_array().unwrap() {
        assert_eq!(cell["locator"]["lineStart"], 1);
        assert_eq!(cell["locator"]["lineEnd"], 2);
    }
    assert_eq!(read["truncated"], false);
    assert_eq!(
        read["totalCharacters"].as_u64().unwrap() as usize,
        text(&read, "text").chars().count()
    );
    let limited = core
        .project_knowledge_read(
            &json!({"projectId":project["id"],"id":first["id"],"maxCharacters":20}),
        )
        .unwrap();
    assert_eq!(limited["characters"], 20);
    assert_eq!(limited["truncated"], true);
    assert_eq!(limited["cells"].as_array().unwrap().len(), 1);
    assert_eq!(limited["cells"][0]["truncated"], true);
    let bundle = build(
        &core,
        &project,
        "selected",
        "calibration alpha",
        json!({"fileIds":[first["id"]]}),
    );
    let items = bundle["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    for (index, kind, body) in [
        (1, "markdown", "# calibration\nMarkdown🧪"),
        (3, "code", "alpha=1\nprint(alpha)"),
    ] {
        let item = items
            .iter()
            .find(|item| item["locator"]["cellIndex"] == index)
            .unwrap();
        assert_eq!(item["quote"], body);
        assert_eq!(item["locator"]["cellType"], kind);
        assert_eq!(item["locator"]["lineBasis"], "notebook-cell");
        assert_eq!(item["locator"]["lineStart"], 1);
        assert_eq!(item["locator"]["lineEnd"], 2);
        assert_eq!(item["quoteRange"]["start"], 0);
        assert_eq!(item["quoteRange"]["end"], body.chars().count());
        assert!(item["page"].is_null());
        assert_eq!(item["pageLinkable"], false);
    }
    for result in [&read, &bundle] {
        for marker in ["OUTPUT_MARKER", "RAW_MARKER", "METADATA_MARKER"] {
            assert!(!result.to_string().contains(marker));
        }
    }
    assert_eq!(verify(&core, &bundle).unwrap()["valid"], true);
    for (field, value) in [
        ("cellIndex", json!(2)),
        ("cellType", json!("raw")),
        ("lineBasis", json!("file")),
        ("lineEnd", json!(99)),
    ] {
        let mut changed = bundle.clone();
        changed["items"][0]["locator"][field] = value;
        rehash(&mut changed);
        assert!(verify(&core, &changed).is_err(), "{field}");
    }
    notebook["cells"][2]["outputs"][0]["data"]["text/plain"] = json!(["NEW_OUTPUT_MARKER"]);
    fs::write(&path, serde_json::to_vec_pretty(&notebook).unwrap()).unwrap();
    let second = import(&core, &project, &path);
    assert_eq!(second["id"], first["id"]);
    assert_eq!(second["version"], "2");
    assert!(verify(&core, &bundle).is_err());
    assert_eq!(
        fs::read(
            core.paths
                .vault_dir
                .join(text(&first, "relativeRoot"))
                .join("calibration.ipynb")
        )
        .unwrap(),
        original
    );
    let current = build(
        &core,
        &project,
        "selected",
        "alpha",
        json!({"fileIds":[second["id"]]}),
    );
    assert!(!current.to_string().contains("NEW_OUTPUT_MARKER"));
    assert_eq!(verify(&core, &current).unwrap()["valid"], true);
}

#[test]
fn project_invalid_and_output_only_notebooks_keep_bytes_and_report_partial_with_valid_code() {
    let (temp, core) = core();
    let project = project_with(&core, json!({}));
    let directory = temp.path().join("notebook-material");
    fs::create_dir(&directory).unwrap();
    let fixtures = [
        ("broken.ipynb", "{invalid-json"),
        (
            "wrong-source.ipynb",
            r#"{"cells":[{"cell_type":"code","source":42}]}"#,
        ),
        (
            "outputs-only.ipynb",
            r#"{"cells":[{"cell_type":"code","source":[],"outputs":[{"text":"OUTPUT_ONLY_MARKER"}]}]}"#,
        ),
        ("good.py", "calibration = 1\nprint(calibration)"),
    ];
    for (path, body) in fixtures {
        fs::write(directory.join(path), body).unwrap();
    }
    let file = import(&core, &project, &directory);
    for path in ["broken.ipynb", "wrong-source.ipynb"] {
        let error = core
            .project_knowledge_read(&json!({"projectId":project["id"],"id":file["id"],"path":path}))
            .unwrap_err();
        assert!(error.contains("Notebook 单元 source 格式无效"), "{error}");
    }
    let empty = core
        .project_knowledge_read(
            &json!({"projectId":project["id"],"id":file["id"],"path":"outputs-only.ipynb"}),
        )
        .unwrap();
    assert_eq!(empty["text"], "");
    assert!(text(&empty, "reason").contains("没有可读取"));
    let bundle = build(
        &core,
        &project,
        "selected",
        "calibration",
        json!({"fileIds":[file["id"]]}),
    );
    assert_eq!(bundle["items"].as_array().unwrap().len(), 1);
    assert_eq!(bundle["items"][0]["locator"]["relativePath"], "good.py");
    assert_eq!(bundle["stats"]["complete"], false);
    let warnings = bundle["warnings"].as_array().unwrap();
    assert_eq!(
        warnings
            .iter()
            .filter(|warning| warning["code"] == "file-text-failed")
            .count(),
        2
    );
    assert!(warnings
        .iter()
        .any(|warning| warning["relativePath"] == "outputs-only.ipynb"));
    assert!(!bundle.to_string().contains("OUTPUT_ONLY_MARKER"));
    assert_eq!(verify(&core, &bundle).unwrap()["valid"], true);
    for (path, body) in fixtures {
        assert_eq!(fs::read(directory.join(path)).unwrap(), body.as_bytes());
    }
}
