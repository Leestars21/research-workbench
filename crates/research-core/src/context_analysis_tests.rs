use super::*;
use rusqlite::types::Value as SqlValue;
use std::fs;
use std::{collections::BTreeMap, path::Path};

fn rows(db: &Connection) -> BTreeMap<String, Vec<String>> {
    let mut query=db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '%fts%' ORDER BY name").unwrap();
    let names = query
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    names
        .into_iter()
        .map(|name| {
            let mut query = db
                .prepare(&format!("SELECT * FROM \"{}\"", name.replace('"', "\"\"")))
                .unwrap();
            let columns = query.column_count();
            let derivative = if name == "note_projections" {
                query
                    .column_names()
                    .iter()
                    .position(|column| *column == "updated_at")
            } else {
                None
            };
            let mut values = query
                .query_map([], |row| {
                    Ok(format!(
                        "{:?}",
                        (0..columns)
                            .map(|index| if Some(index) == derivative {
                                Ok(SqlValue::Null)
                            } else {
                                row.get::<_, SqlValue>(index)
                            })
                            .collect::<Result<Vec<_>, _>>()?
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            values.sort();
            (name, values)
        })
        .collect()
}
fn files(root: &Path) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().to_string();
        if entry.file_type().unwrap().is_dir() {
            for (path, sha) in files(&entry.path()) {
                result.insert(format!("{name}/{path}"), sha);
            }
        } else if !name.starts_with("workbench.sqlite") && name != ".research-workbench.json" {
            result.insert(name, crate::hash(&fs::read(entry.path()).unwrap()));
        }
    }
    result
}
fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let destination = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &destination);
        } else {
            fs::copy(entry.path(), destination).unwrap();
        }
    }
}
fn assert_originals(
    core: &Core,
    before: &BTreeMap<String, Vec<String>>,
    original_files: &BTreeMap<String, String>,
) {
    let after = rows(&core.db.lock().unwrap());
    for (table, values) in before {
        let actual = after.get(table).unwrap();
        for value in values {
            assert!(actual.contains(value), "original {table} row lost: {value}");
        }
    }
    let after_files = files(&core.root);
    for (path, sha) in original_files {
        assert_eq!(
            after_files.get(path),
            Some(sha),
            "original file {path} changed"
        );
    }
}
fn exercise_storage(core: &Core) {
    let prepared = prepare(
        core,
        json!({"kind":"selection"}),
        "旧数据兼容",
        selection("原选择资料校验"),
    );
    let run = start(core, prepared, "compat-analysis");
    let claimed = claim(core, &run, "read-1");
    finish(core, &claimed, "新分析原结果");
    let final_claim = claim(core, &run, "synthesis");
    finish(core, &final_claim, "整合保留原数据");
    let retry_run = start(
        core,
        prepare(
            core,
            json!({"kind":"selection"}),
            "失败后重试",
            selection("RETRY-SOURCE"),
        ),
        "compat-retry",
    );
    let retry_claim = claim(core, &retry_run, "read-1");
    begin(core, &retry_claim);
    core.call(
        "model.runs.finish",
        packet(core, &retry_claim, "failed", ""),
    )
    .unwrap();
    record(core, &retry_claim);
    let retried=core.call("context-analysis.step.retry",json!({"workspaceId":crate::workspace_id(&core.root),"runId":retry_run["id"],"stepId":"read-1","confirmed":true})).unwrap();
    assert_eq!(retried["step"]["attempt"], 2);
    let claimed = claim(core, &retry_run, "read-1");
    finish(core, &claimed, "重试原结果");
    core.call(
        "context-analysis.run.cancel",
        json!({"workspaceId":crate::workspace_id(&core.root),"runId":retry_run["id"]}),
    )
    .unwrap();
    validate_records(&core.db.lock().unwrap()).unwrap();
}

#[test]
fn context_analysis_storage_preserves_frozen_schema_two_three_four_rows_files_and_reopens() {
    for version in [2, 3, 4] {
        let temp = tempfile::tempdir().unwrap();
        let old =
            crate::agent_data_compatibility_tests::old_workspace_at_schema(temp.path(), version);
        let legacy = crate::agent_data_compatibility_tests::legacy_rows(&old);
        drop(old);
        let original_files = files(temp.path());
        let core = Core::open(temp.path()).unwrap();
        assert_originals(&core, &legacy, &original_files);
        exercise_storage(&core);
        assert_originals(&core, &legacy, &original_files);
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        assert_eq!(
            get(&reopened, "compat-analysis")["result"]["text"],
            "整合保留原数据"
        );
        assert_eq!(
            get(&reopened, "compat-retry")["steps"][0]["attempts"][0]["state"],
            "failed"
        );
        assert_originals(&reopened, &legacy, &original_files);
        println!("Schema {version}: all original settings/notes/projects/sessions/cache rows and files retained through analysis, retry, cancel and reopen.");
    }
}

#[test]
#[ignore = "Requires the genuine Stage C Schema5 replay; never relabel the current schema."]
fn context_analysis_actual_stage_c5_storage_preserves_all_business_rows_files_and_versions() {
    let source = std::path::PathBuf::from(
        std::env::var("RWB_C_FREEZE_REPLAY").expect("RWB_C_FREEZE_REPLAY required"),
    );
    let freeze_path = std::env::var("RWB_C_FREEZE_MANIFEST")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            let token = source.parent().expect("freeze token directory");
            let repository = token
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                .expect("freeze repository");
            repository
                .join("test-results/agent-schema-freeze")
                .join(token.file_name().unwrap())
                .join("manifest.json")
        });
    let freeze_bytes = fs::read(&freeze_path).expect("genuine C freeze manifest required");
    let freeze: Value = serde_json::from_slice(&freeze_bytes).unwrap();
    assert_eq!(freeze["status"], "passed");
    assert_eq!(freeze["sourceSchema"], 5);
    assert_eq!(freeze["sourcePreserved"], true);
    assert_eq!(
        Path::new(text(&freeze, "replay")).canonicalize().unwrap(),
        source.canonicalize().unwrap()
    );
    let accepted_backup = Path::new(text(&freeze, "sourceCopy")).join("workbench.sqlite");
    let accepted_sha = crate::hash(&fs::read(&accepted_backup).unwrap());
    let frozen_sha = freeze["after"]["backup"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "workbench.sqlite")
        .expect("freeze source backup database");
    assert_eq!(accepted_sha, text(frozen_sha, "sha256"));
    assert_eq!(freeze["identity"]["sourceHead"].as_str().unwrap().len(), 40);
    let source_files = files(&source);
    let source_sha = crate::hash(&fs::read(source.join("workbench.sqlite")).unwrap());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("replay");
    copy_tree(&source, &root);
    let db = Connection::open(root.join("workbench.sqlite")).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        5
    );
    let original = rows(&db);
    drop(db);
    let original_files = files(&root);
    let manifest_path = root.join(".research-workbench.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest["paths"] = crate::CorePaths::defaults(&root).describe();
    fs::write(manifest_path, manifest.to_string()).unwrap();
    let core = Core::open(&root).unwrap();
    assert_originals(&core, &original, &original_files);
    exercise_storage(&core);
    assert_originals(&core, &original, &original_files);
    let (versions, projects) = {
        let db = core.db.lock().unwrap();
        let mut query = db
            .prepare("SELECT skill_id,revision FROM skill_versions ORDER BY skill_id,revision")
            .unwrap();
        let versions = query
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let mut query = db.prepare("SELECT id FROM projects ORDER BY id").unwrap();
        let projects = query
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        (versions, projects)
    };
    for (id, revision) in &versions {
        assert_eq!(
            core.call(
                "skills.read",
                json!({"workspaceId":crate::workspace_id(&core.root),"id":id,"revision":revision})
            )
            .unwrap()["skill"]["revision"],
            *revision
        );
    }
    for id in &projects {
        assert_eq!(
            core.call("projects.get", json!({"id":id})).unwrap()["project"]["id"],
            id.as_str()
        );
    }
    assert_originals(&core, &original, &original_files);
    drop(core);
    for _ in 0..2 {
        let reopened = Core::open(&root).unwrap();
        assert_eq!(
            get(&reopened, "compat-analysis")["result"]["text"],
            "整合保留原数据"
        );
        assert_originals(&reopened, &original, &original_files);
    }
    assert_eq!(files(&source), source_files);
    assert_eq!(
        crate::hash(&fs::read(source.join("workbench.sqlite")).unwrap()),
        source_sha
    );
    assert_eq!(
        crate::hash(&fs::read(accepted_backup).unwrap()),
        accepted_sha
    );
    assert_eq!(fs::read(&freeze_path).unwrap(), freeze_bytes);
    println!(
        "Actual C5 manifest {} bound to source head {} and source-backup SHA {}.",
        freeze_path.display(),
        text(&freeze["identity"], "sourceHead"),
        accepted_sha
    );
    println!("Actual C5: {} original business tables, {} files, {} Skill versions and {} projects preserved; source SHA {} unchanged.",original.len(),original_files.len(),versions.len(),projects.len(),source_sha);
}

#[test]
fn context_analysis_backup_restore_retains_parent_attempt_history_and_original_model_results() {
    let (temp, core) = crate::test_support::core();
    let note = core
        .call(
            "notes.save",
            json!({"title":"原笔记","content":"原文与公式 $x=5$"}),
        )
        .unwrap()["note"]
        .clone();
    let markdown = fs::read(core.paths.notes().join(format!("{}.md", text(&note, "id")))).unwrap();
    exercise_storage(&core);
    let expected_analysis = get(&core, "compat-analysis");
    let expected_retry = get(&core, "compat-retry");
    let mut expected_rows = rows(&core.db.lock().unwrap());
    expected_rows.remove("note_projections");
    let backup = core.call("backup", json!({})).unwrap();
    let backup_db = Path::new(text(&backup, "path")).join("workbench.sqlite");
    let backup_bytes = fs::read(&backup_db).unwrap();
    core.call(
        "notes.save",
        json!({"id":note["id"],"title":"稍后修改","content":"新内容"}),
    )
    .unwrap();
    let restored = core
        .call(
            "backup.restore",
            json!({"path":backup["path"],"confirmed":true}),
        )
        .unwrap();
    assert_eq!(restored["databaseRestored"], true);
    assert_eq!(get(&core, "compat-analysis"), expected_analysis);
    assert_eq!(get(&core, "compat-retry"), expected_retry);
    let mut restored_rows = rows(&core.db.lock().unwrap());
    restored_rows.remove("note_projections");
    assert_eq!(restored_rows, expected_rows);
    let projection: (String, String) = core.db.lock().unwrap().query_row("SELECT state,target_hash FROM note_projections WHERE note_id=?1", [text(&note,"id")], |row| Ok((row.get(0)?,row.get(1)?))).unwrap();
    assert_eq!(projection, ("saved".into(), crate::hash(markdown.as_slice())));
    assert_eq!(fs::read(&backup_db).unwrap(), backup_bytes);
    assert_eq!(
        fs::read(core.paths.notes().join(format!("{}.md", text(&note, "id")))).unwrap(),
        markdown
    );
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(get(&reopened, "compat-analysis"), expected_analysis);
    assert_eq!(get(&reopened, "compat-retry"), expected_retry);
    assert_eq!(
        claim(&reopened, &expected_retry, "synthesis")["nextAction"],
        "none"
    );
    let mut reopened_rows = rows(&reopened.db.lock().unwrap());
    reopened_rows.remove("note_projections");
    assert_eq!(reopened_rows, expected_rows);
    validate_records(&reopened.db.lock().unwrap()).unwrap();
}

fn prepare(core: &Core, scope: Value, question: &str, selection: Value) -> Value {
    core.call("context-analysis.prepare",json!({"workspaceId":crate::workspace_id(&core.root),"scope":scope,"question":question,"selection":selection,"maxStepCharacters":2000})).unwrap()["prepared"].clone()
}
fn start(core: &Core, prepared: Value, id: &str) -> Value {
    let project = prepared["scope"]["projectId"].clone();
    core.call("context-analysis.run.start",json!({"workspaceId":crate::workspace_id(&core.root),"id":id,"origin":{"module":if project.is_string(){"projects"}else{"agent"},"objectId":if project.is_string(){project.clone()}else{json!("task-entry")},"projectId":project},"prepared":prepared,"route":{"kind":"agent","agentKind":"codex","adapter":"app-server","backendInstance":"fixture"},"cwd":core.root.to_string_lossy(),"cwdAudit":{"requestedCwd":core.root.to_string_lossy(),"cwd":core.root.to_string_lossy(),"cwdSource":"fixture"},"generation":{"model":"fixture-model"},"generationSelection":{"modelMode":"explicit","model":"fixture-model"},"configurationSource":"fixture"})).unwrap()["run"].clone()
}
fn claim(core: &Core, run: &Value, id: &str) -> Value {
    core.call(
        "context-analysis.step.claim",
        json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":id}),
    )
    .unwrap()
}
fn begin(core: &Core, claim: &Value) -> Value {
    begin_result(core, claim).unwrap()
}
fn begin_result(core: &Core, claim: &Value) -> CoreResult<Value> {
    let request = &claim["request"];
    core.call("model.runs.begin",json!({"workspaceId":crate::workspace_id(&core.root),"id":claim["modelRunId"],"purpose":request["purpose"],"origin":request["origin"],"request":{"prompt":request["prompt"],"context":request["context"],"contextQuestion":request["contextQuestion"],"route":request["route"],"cwd":request["cwd"],"cwdAudit":request["cwdAudit"],"generation":{"model":"fixture-model"},"configurationSource":request["configurationSource"],"conversation":{"mode":"fresh"}}}))
}
fn packet(core: &Core, claim: &Value, state: &str, text_result: &str) -> Value {
    let items = claim["step"]["context"]["items"].as_array().unwrap();
    let references = items
        .iter()
        .map(|item| item["reference"].clone())
        .collect::<Vec<_>>();
    let chars = items
        .iter()
        .map(|item| text(item, "quote").chars().count())
        .sum::<usize>();
    json!({"workspaceId":crate::workspace_id(&core.root),"id":claim["modelRunId"],"expectedRevision":1,"state":state,"inferenceStarted":false,"result":if state=="completed"{json!({"text":text_result,"evidenceReceipt":{"readingBudget":{"scientificCharacters":chars,"omittedCharacters":0,"providedReferences":references,"omittedReferences":[],"omittedPassageReferences":[]}}})}else{Value::Null},"error":if state=="failed"{json!({"category":"unknown","message":"fixture failure","retryable":true})}else{Value::Null}})
}
fn record(core: &Core, claim: &Value) -> Value {
    core.call("context-analysis.step.record",json!({"workspaceId":crate::workspace_id(&core.root),"runId":claim["runId"],"stepId":claim["step"]["id"],"modelRunId":claim["modelRunId"]})).unwrap()
}
fn finish(core: &Core, claim: &Value, answer: &str) -> Value {
    begin(core, claim);
    core.call(
        "model.runs.finish",
        packet(core, claim, "completed", answer),
    )
    .unwrap();
    record(core, claim)
}
fn get(core: &Core, id: &str) -> Value {
    core.call(
        "context-analysis.run.get",
        json!({"workspaceId":crate::workspace_id(&core.root),"id":id}),
    )
    .unwrap()["run"]
        .clone()
}
fn selection(body: &str) -> Value {
    json!({"paperTitle":"Synthetic selection","segments":[{"page":1,"quote":body}],"quote":body})
}

fn indexed_pdf_fixture() -> (crate::attachment_tests::Fixture, Value) {
    let fixture = crate::attachment_tests::fixture();
    let read = fixture.core.call("reader.load", json!({"paperId":fixture.paper["id"],"attachmentKey":"ATTACHA1"})).unwrap();
    let paragraphs = crate::attachment_tests::paragraphs("LONG-ORIGINAL", 8).into_iter().map(|paragraph| paragraph.repeat(24)).collect::<Vec<_>>();
    let cache = crate::attachment_tests::cache(&fixture.caches, "101", "ATTACHA1", "PAPER001", &paragraphs, 3, "2030-01-01T00:00:00Z");
    let mapping_path = cache.join("_llm_source.json");
    let mut mapping: Value = serde_json::from_slice(&fs::read(&mapping_path).unwrap()).unwrap();
    mapping["contentSha256"] = read["sha256"].clone();
    fs::write(mapping_path, mapping.to_string()).unwrap();
    let indexed = fixture.core.call("mineru.index", json!({"paperId":fixture.paper["id"],"attachmentKey":"ATTACHA1"})).unwrap();
    assert!(indexed["chunks"].as_u64().unwrap() > 2);
    (fixture, read)
}

fn pdf_plan(core: &Core, paper: &Value, id: &str) -> Value {
    let prepared = prepare(core, json!({"kind":"attachment","paperId":paper["id"],"attachmentKey":"ATTACHA1"}), "核验同一全文来源", Value::Null);
    assert!(prepared["steps"].as_array().unwrap().iter().filter(|step| step["kind"] == "read").count() > 1);
    assert!(prepared["issues"].as_array().unwrap().is_empty());
    start(core, prepared, id)
}

#[test]
fn context_analysis_source_check_preserves_original_pdf_plan_models_and_reopens() {
    let (fixture, read) = indexed_pdf_fixture();
    let core = &fixture.core;
    let original_files = files(fixture.temp.path());
    let prepared = core.call("context-analysis.prepare",json!({"workspaceId":crate::workspace_id(&core.root),"scope":{"kind":"attachment","paperId":fixture.paper["id"],"attachmentKey":"ATTACHA1"},"question":"核验同一长全文来源","maxStepCharacters":16000})).unwrap()["prepared"].clone();
    assert!(prepared["steps"].as_array().unwrap().iter().filter(|step| step["kind"] == "read").count() > 1);
    assert!(prepared["issues"].as_array().unwrap().is_empty());
    let total_characters = prepared["coverage"]["totalCharacters"].as_u64().unwrap();
    assert!(total_characters > 32000);
    let run = start(core, prepared, "pdf-source-check-stable");
    let frozen = run["frozenInput"].clone();
    let original_sources = run["sources"].clone();
    assert!(original_sources.as_array().unwrap().iter().all(|source| source["nativeSourceSnapshot"]["metadataComplete"].is_null()));
    let read_ids = run["steps"].as_array().unwrap().iter().filter(|step| step["kind"] == "read").map(|step| text(step,"id").to_string()).collect::<Vec<_>>();
    let read_count = read_ids.len();
    let mut models = Vec::new();
    for id in read_ids {
        let claimed = claim(core, &run, &id);
        let original_context = claimed["request"]["context"].clone();
        begin(core, &claimed);
        let checked = core.call("sources.check", json!({"paperId":fixture.paper["id"],"attachmentKey":"ATTACHA1","expectedSha256":read["sha256"],"forceHash":true,"refresh":false})).unwrap();
        assert_eq!(checked["usable"], true);
        assert_eq!(checked["changed"], false);
        assert_eq!(checked["snapshot"]["metadataSource"], "zotero-local-api");
        assert_eq!(checked["snapshot"]["metadataComplete"], true);
        #[cfg(windows)]
        assert_ne!(original_sources[0]["nativeSourceSnapshot"]["path"], checked["snapshot"]["path"]);
        core.call("model.runs.finish", packet(core, &claimed, "completed", &format!("原阅读结果 {id}"))).unwrap();
        record(core, &claimed);
        let saved = get(core, text(&run,"id"));
        assert_eq!(saved["frozenInput"], frozen);
        assert_eq!(saved["sources"], original_sources);
        assert_eq!(saved["steps"].as_array().unwrap().iter().find(|step| step["id"] == id).unwrap()["context"], original_context);
        let model = core.call("model.runs.get", json!({"workspaceId":crate::workspace_id(&core.root),"id":claimed["modelRunId"]})).unwrap()["run"].clone();
        assert_eq!(model["request"]["context"], original_context);
        assert_eq!(model["request"]["prompt"], claimed["request"]["prompt"]);
        models.push(model);
    }
    let mut final_claim = Value::Null;
    for _ in 0..8 {
        let next = claim(core, &run, "synthesis");
        if next["nextAction"] == "generate" {
            final_claim = next;
            break;
        }
        assert_eq!(next["nextAction"], "wait");
        let expanded = get(core, text(&run,"id"));
        let reductions = expanded["steps"].as_array().unwrap().iter().filter(|step| step["kind"] == "reduce" && step["state"] == "ready").cloned().collect::<Vec<_>>();
        assert!(!reductions.is_empty());
        for step in reductions {
            let reduction = claim(core, &run, text(&step,"id"));
            finish(core, &reduction, "保留原阅读来源的简洁归并结果");
            models.push(core.call("model.runs.get", json!({"workspaceId":crate::workspace_id(&core.root),"id":reduction["modelRunId"]})).unwrap()["run"].clone());
        }
    }
    assert_eq!(final_claim["nextAction"], "generate");
    let saved = finish(core, &final_claim, "同一全文来源完成综合")["run"].clone();
    models.push(core.call("model.runs.get", json!({"workspaceId":crate::workspace_id(&core.root),"id":final_claim["modelRunId"]})).unwrap()["run"].clone());
    assert_eq!(saved["state"], "completed");
    assert_eq!(saved["coverage"]["complete"], true);
    assert_eq!(saved["frozenInput"], frozen);
    assert_eq!(saved["sources"], original_sources);
    let history = core.call("sources.snapshot", json!({"paperId":fixture.paper["id"],"attachmentKey":"ATTACHA1"})).unwrap();
    assert_eq!(history["items"][0]["snapshot"], read["sourceSnapshot"]);
    let raw = core.db.lock().unwrap().query_row("SELECT value FROM settings WHERE key=?1",[format!("{PREFIX}{}",text(&run,"id"))],|row|row.get::<_,String>(0)).unwrap();
    let reopened = Core::open(&core.root).unwrap();
    assert_eq!(get(&reopened,text(&run,"id")), saved);
    assert_eq!(reopened.db.lock().unwrap().query_row("SELECT value FROM settings WHERE key=?1",[format!("{PREFIX}{}",text(&run,"id"))],|row|row.get::<_,String>(0)).unwrap(),raw);
    for model in models {
        assert_eq!(reopened.call("model.runs.get",json!({"workspaceId":crate::workspace_id(&core.root),"id":model["id"]})).unwrap()["run"],model);
    }
    assert_eq!(files(fixture.temp.path()), original_files);
    println!("Long PDF: {total_characters} Unicode scalars, {read_count} actual reading steps and completed synthesis; original source snapshots, ModelRun requests and files survive reopen.");
}

#[test]
fn context_analysis_known_source_audit_identity_status_and_locator_changes_still_reject_without_writes() {
    for field in ["metadataSource","metadataComplete","libraryIdentity","contentStatus","attachmentVersion","path","itemKey"] {
        let (fixture, read) = indexed_pdf_fixture();
        let core = &fixture.core;
        core.call("sources.check",json!({"paperId":fixture.paper["id"],"attachmentKey":"ATTACHA1","expectedSha256":read["sha256"],"forceHash":true,"refresh":false})).unwrap();
        let run = pdf_plan(core, &fixture.paper, &format!("known-source-{field}"));
        let first = claim(core,&run,"read-1");
        finish(core,&first,"原阅读结果");
        let mut state = core.attachment_state(text(&fixture.paper,"id"),"ATTACHA1").unwrap();
        state["sourceSnapshot"][field] = match field {
            "metadataComplete" => json!(false),
            "metadataSource" => json!("cache"),
            "contentStatus" => json!("unverified"),
            "attachmentVersion" => json!(999),
            "path" => { let other = fixture.temp.path().join("same-bytes-other.pdf"); fs::copy(text(&read,"path"),&other).unwrap(); json!(other) },
            _ => json!("changed-source-identity"),
        };
        if field == "libraryIdentity" {
            state["libraryIdentity"] = json!("changed-source-identity");
        } else if field == "contentStatus" {
            state["sourceStatus"] = json!("replaced");
        } else if field == "itemKey" {
            let mut paper = core.paper(text(&fixture.paper,"id")).unwrap();
            paper["key"] = json!("OTHER001");
            core.db.lock().unwrap().execute("UPDATE papers SET metadata=?1 WHERE id=?2",params![paper.to_string(),fixture.paper["id"].as_str().unwrap()]).unwrap();
        }
        core.merge_attachment_state(text(&fixture.paper,"id"),"ATTACHA1",&state).unwrap();
        let before = rows(&core.db.lock().unwrap());
        let before_files = files(fixture.temp.path());
        let failure = core.call("context-analysis.step.claim",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-2"})).err().unwrap_or_else(|| panic!("{field}: changed source unexpectedly accepted"));
        assert!(failure.contains("已变化"),"{field}: {failure}");
        assert_eq!(rows(&core.db.lock().unwrap()),before,"{field}");
        assert_eq!(files(fixture.temp.path()),before_files,"{field}");
        assert_eq!(get(core,text(&run,"id"))["frozenInput"],run["frozenInput"]);
    }
}

#[test]
fn context_analysis_unknown_source_audit_invalid_values_still_reject_without_writes() {
    for (field, invalid) in [
        ("metadataSource", json!("untrusted-source")),
        ("metadataSource", json!(true)),
        ("metadataComplete", json!("true")),
        ("metadataComplete", json!(1)),
    ] {
        let (fixture, _) = indexed_pdf_fixture();
        let core = &fixture.core;
        let run = pdf_plan(core, &fixture.paper, "invalid-initial-audit");
        let first = claim(core, &run, "read-1");
        finish(core, &first, "原阅读结果");
        let mut state = core.attachment_state(text(&fixture.paper,"id"),"ATTACHA1").unwrap();
        state["sourceSnapshot"][field] = invalid;
        core.merge_attachment_state(text(&fixture.paper,"id"),"ATTACHA1",&state).unwrap();
        let before = rows(&core.db.lock().unwrap());
        let before_files = files(fixture.temp.path());
        assert!(core.call("context-analysis.step.claim",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-2"})).is_err(),"{field}");
        assert_eq!(rows(&core.db.lock().unwrap()),before);
        assert_eq!(files(fixture.temp.path()),before_files);
    }
}

#[test]
fn context_analysis_source_comparison_limits_initial_audit_and_same_file_equivalence() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("original.pdf");
    let other = temp.path().join("other.pdf");
    fs::write(&file,b"same bytes").unwrap();
    fs::copy(&file,&other).unwrap();
    let snapshot = json!({"path":file,"metadataSource":null,"metadataComplete":null,"contentStatus":"current","libraryIdentity":"library-a","itemKey":"PAPER001","attachmentVersion":7});
    let original = json!([{"nativeSourceSnapshot":snapshot,"sourceSnapshot":snapshot,"quote":"original text","version":1}]);
    let mut observed_cache = original.clone();
    let mut observed_local = original.clone();
    for field in ["nativeSourceSnapshot","sourceSnapshot"] {
        observed_cache[0][field]["metadataSource"] = json!("cache");
        observed_cache[0][field]["metadataComplete"] = json!(false);
        observed_local[0][field]["metadataSource"] = json!("local");
        observed_local[0][field]["metadataComplete"] = json!(true);
    }
    assert!(sources::unchanged_for_reading(&original,&observed_cache));
    assert!(sources::unchanged_for_reading(&original,&observed_local));
    assert!(!sources::unchanged_for_reading(&observed_cache,&observed_local));
    for source in ["cache","local","zotero-local-api"] {
        let mut current = original.clone();
        for field in ["nativeSourceSnapshot","sourceSnapshot"] {
            current[0][field]["metadataSource"] = json!(source);
            current[0][field]["metadataComplete"] = json!(true);
            current[0][field]["path"] = json!(temp.path().join(".").join("original.pdf"));
        }
        assert!(sources::unchanged_for_reading(&original,&current));
        assert!(!sources::unchanged_for_reading(&current,&original));
        for (field, changed) in [
            ("path",json!(other)),
            ("metadataSource",json!(if source=="cache"{"local"}else{"cache"})),
            ("metadataComplete",json!(false)),
            ("contentStatus",json!("unverified")),
            ("libraryIdentity",json!("library-b")),
            ("itemKey",json!("OTHER001")),
            ("attachmentVersion",json!(8)),
        ] {
            for container in ["nativeSourceSnapshot","sourceSnapshot"] {
                let mut changed_input = current.clone();
                changed_input[0][container][field] = changed.clone();
                assert!(!sources::unchanged_for_reading(&current,&changed_input),"{container}/{field}");
            }
        }
        let mut changed = current.clone();
        changed[0]["quote"] = json!("other text");
        assert!(!sources::unchanged_for_reading(&original,&changed));
        changed = current.clone();
        changed[0]["version"] = json!(2);
        assert!(!sources::unchanged_for_reading(&original,&changed));
    }
    assert_eq!(original[0]["nativeSourceSnapshot"]["metadataSource"],Value::Null);
    assert_eq!(original[0]["sourceSnapshot"]["metadataComplete"],Value::Null);
    let directory = json!({"sourceSnapshot":{"path":temp.path()}});
    let directory_alias = json!({"sourceSnapshot":{"path":temp.path().join(".")}});
    assert!(!sources::unchanged_for_reading(&directory,&directory_alias));
    let missing_file = json!({"sourceSnapshot":{"path":temp.path().join("missing.pdf")}});
    let missing_alias = json!({"sourceSnapshot":{"path":temp.path().join(".").join("missing.pdf")}});
    assert!(!sources::unchanged_for_reading(&missing_file,&missing_alias));
}

#[test]
fn context_analysis_repeated_legal_source_audits_keep_unknown_frozen_plan_and_models() {
    let (fixture, _) = indexed_pdf_fixture();
    let core = &fixture.core;
    let run = pdf_plan(core, &fixture.paper, "changing-legal-live-audit");
    let frozen = run["frozenInput"].clone();
    let original_sources = run["sources"].clone();
    let first = claim(core,&run,"read-1");
    finish(core,&first,"原第一批阅读");
    let original_model = core.call("model.runs.get",json!({"workspaceId":crate::workspace_id(&core.root),"id":first["modelRunId"]})).unwrap()["run"].clone();
    for (index,source,complete) in [(2,"cache",false),(3,"local",true)] {
        let mut state = core.attachment_state(text(&fixture.paper,"id"),"ATTACHA1").unwrap();
        state["sourceSnapshot"]["metadataSource"] = json!(source);
        state["sourceSnapshot"]["metadataComplete"] = json!(complete);
        core.merge_attachment_state(text(&fixture.paper,"id"),"ATTACHA1",&state).unwrap();
        let claimed = claim(core,&run,&format!("read-{index}"));
        assert_eq!(claimed["request"]["context"]["items"][0]["sourceSnapshot"]["metadataSource"],Value::Null);
        assert_eq!(claimed["request"]["context"]["items"][0]["sourceSnapshot"]["metadataComplete"],Value::Null);
        finish(core,&claimed,"保持未知原快照的阅读");
        let saved = get(core,text(&run,"id"));
        assert_eq!(saved["frozenInput"],frozen);
        assert_eq!(saved["sources"],original_sources);
        assert_eq!(core.call("model.runs.get",json!({"workspaceId":crate::workspace_id(&core.root),"id":first["modelRunId"]})).unwrap()["run"],original_model);
    }
    let before = rows(&core.db.lock().unwrap());
    let original_files = files(fixture.temp.path());
    let reopened = Core::open(&core.root).unwrap();
    assert_eq!(rows(&reopened.db.lock().unwrap()),before);
    assert_eq!(files(fixture.temp.path()),original_files);
    assert_eq!(get(&reopened,text(&run,"id"))["frozenInput"],frozen);
}

#[test]
fn context_analysis_pdf_bytes_paper_version_parent_and_live_attachment_path_changes_still_reject() {
    for field in ["pdf-bytes","paper-version","parent","attachment-path"] {
        let (fixture, read) = indexed_pdf_fixture();
        let core = &fixture.core;
        let run = pdf_plan(core,&fixture.paper,&format!("changed-pdf-{field}"));
        let first = claim(core,&run,"read-1");
        finish(core,&first,"已保存原阅读");
        match field {
            "pdf-bytes" => fs::write(text(&read,"path"),crate::attachment_tests::pdf("replaced content",3)).unwrap(),
            "paper-version" => { let mut paper = core.paper(text(&fixture.paper,"id")).unwrap(); paper["version"] = json!(999); core.db.lock().unwrap().execute("UPDATE papers SET metadata=?1 WHERE id=?2",params![paper.to_string(),fixture.paper["id"].as_str().unwrap()]).unwrap(); },
            _ => {
                let mut attachment:Value = serde_json::from_str(&core.db.lock().unwrap().query_row("SELECT data FROM attachments WHERE paper_id=?1 AND key='ATTACHA1'",[fixture.paper["id"].as_str().unwrap()],|row|row.get::<_,String>(0)).unwrap()).unwrap();
                if field == "parent" { attachment["parentKey"] = json!("OTHER001"); }
                else { let other=fixture.temp.path().join("another-identical-source.pdf"); fs::copy(text(&read,"path"),&other).unwrap(); attachment["path"]=json!(other); }
                core.db.lock().unwrap().execute("UPDATE attachments SET data=?1 WHERE paper_id=?2 AND key='ATTACHA1'",params![attachment.to_string(),fixture.paper["id"].as_str().unwrap()]).unwrap();
            }
        }
        let before = rows(&core.db.lock().unwrap());
        let before_files = files(fixture.temp.path());
        assert!(core.call("context-analysis.step.claim",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-2"})).is_err(),"{field}");
        assert_eq!(rows(&core.db.lock().unwrap()),before,"{field}");
        assert_eq!(files(fixture.temp.path()),before_files,"{field}");
    }
}

#[test]
fn context_analysis_cancel_before_begin_refuses_new_registration_and_transaction_recheck() {
    let (_temp, core) = crate::test_support::core();
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "取消门禁",
            selection("原资料"),
        ),
        "cancel-before-begin",
    );
    let claimed = claim(&core, &run, "read-1");
    let request = &claimed["request"];
    let model_request = json!({"prompt":request["prompt"],"context":request["context"],"contextQuestion":request["contextQuestion"],"route":request["route"],"cwd":request["cwd"],"cwdAudit":request["cwdAudit"],"generation":{"model":"fixture-model"},"configurationSource":request["configurationSource"],"conversation":{"mode":"fresh"}});
    let args = json!({"workspaceId":crate::workspace_id(&core.root),"id":claimed["modelRunId"],"purpose":request["purpose"],"origin":request["origin"]});
    core.context_analysis_verify_model(&args, &model_request, &request["origin"])
        .unwrap();
    let mut stale_request = model_request.clone();
    stale_request["context"]["attempt"] = json!(2);
    assert!(validate_begin(
        &core.db.lock().unwrap(),
        &args,
        &stale_request,
        &request["origin"]
    )
    .is_err());
    core.call(
        "context-analysis.run.cancel",
        json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"]}),
    )
    .unwrap();
    let mut db = core.db.lock().unwrap();
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(
        validate_begin(&tx, &args, &model_request, &request["origin"])
            .unwrap_err()
            .contains("已取消")
    );
    drop(tx);
    drop(db);
    assert!(begin_result(&core, &claimed).is_err());
    assert_eq!(
        core.db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM model_runs", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn context_analysis_existing_model_reuses_after_cancel_without_new_inference() {
    let (_temp, core) = crate::test_support::core();
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "保留原任务",
            selection("原资料"),
        ),
        "cancel-existing-model",
    );
    let claimed = claim(&core, &run, "read-1");
    let original = begin(&core, &claimed)["run"].clone();
    core.call(
        "context-analysis.run.cancel",
        json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"]}),
    )
    .unwrap();
    let reused = begin(&core, &claimed);
    assert_eq!(reused["reused"], true);
    assert_eq!(reused["inferenceAllowed"], false);
    assert_eq!(reused["run"], original);
    core.call(
        "model.runs.finish",
        packet(&core, &claimed, "completed", "原结果"),
    )
    .unwrap();
    assert_eq!(record(&core, &claimed)["run"]["state"], "cancelled");
}

#[test]
fn context_analysis_damaged_plans_results_receipts_and_attempts_refuse_read_backup_open_restore() {
    let (temp, core) = crate::test_support::core();
    exercise_storage(&core);
    let ready = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "冻结原计划",
            selection("原文本与公式 $x=5$"),
        ),
        "frozen-ready",
    );
    let stored = |id: &str| -> Value {
        serde_json::from_str(
            &core
                .db
                .lock()
                .unwrap()
                .query_row(
                    "SELECT value FROM settings WHERE key=?1",
                    [format!("{PREFIX}{id}")],
                    |row| row.get::<_, String>(0),
                )
                .unwrap(),
        )
        .unwrap()
    };
    let completed = stored("compat-analysis");
    let failed = stored("compat-retry");
    let initial = stored(text(&ready, "id"));
    let backup = core.call("backup", json!({})).unwrap();
    let current_rows = rows(&core.db.lock().unwrap());
    let mut mutations = Vec::new();
    for state in ["prepared", "running", "needs-attention", "partial"] {
        let mut value = completed.clone();
        value["state"] = json!(state);
        mutations.push(("compat-analysis", value));
    }
    for field in [
        "complete",
        "receiptKnown",
        "sentCharacters",
        "sourceReferences",
    ] {
        let mut value = completed.clone();
        value["steps"][0]["coverage"][field] = match field {
            "sourceReferences" => json!([]),
            "sentCharacters" => json!(999),
            _ => json!(false),
        };
        mutations.push(("compat-analysis", value));
    }
    for state in ["failed", "cancelled"] {
        let mut value = completed.clone();
        value["steps"][0]["state"] = json!(state);
        mutations.push(("compat-analysis", value));
    }
    let mut error = completed.clone();
    error["steps"][0]["error"] = json!({"message":"伪造"});
    mutations.push(("compat-analysis", error));
    for field in ["result", "readingSourceReferences", "coverage"] {
        let mut value = completed.clone();
        if field == "result" {
            value["result"] = Value::Null;
        } else {
            value["result"][field] = json!({"complete":true});
        }
        mutations.push(("compat-analysis", value));
    }
    let mut deleted = completed.clone();
    deleted.as_object_mut().unwrap().remove("result");
    mutations.push(("compat-analysis", deleted));
    for field in ["prompt", "sourceKeys", "sectionIds", "dependsOn"] {
        let mut value = initial.clone();
        value["steps"][0][field] = if field == "prompt" {
            json!("伪造提示")
        } else {
            json!(["other"])
        };
        mutations.push(("frozen-ready", value));
    }
    for field in ["quote", "reference"] {
        let mut value = initial.clone();
        value["steps"][0]["context"]["items"][0][field] = json!("伪造");
        mutations.push(("frozen-ready", value));
    }
    for field in [
        "attempt",
        "modelRunId",
        "state",
        "sourceModelRunId",
        "requestFingerprint",
    ] {
        let mut value = failed.clone();
        value["steps"][0]["attempts"][0][field] = if field == "attempt" {
            json!(9)
        } else {
            json!("other")
        };
        mutations.push(("compat-retry", value));
    }
    for (id, value) in mutations {
        core.db
            .lock()
            .unwrap()
            .execute(
                "UPDATE settings SET value=?1 WHERE key=?2",
                params![value.to_string(), format!("{PREFIX}{id}")],
            )
            .unwrap();
        let corrupted = fs::read(core.root.join("workbench.sqlite")).unwrap();
        assert!(
            core.call(
                "context-analysis.run.get",
                json!({"workspaceId":crate::workspace_id(&core.root),"id":id})
            )
            .is_err(),
            "read accepted corruption {value}"
        );
        assert!(core.call("backup", json!({})).is_err());
        assert!(Core::open(temp.path()).is_err());
        assert_eq!(
            fs::read(core.root.join("workbench.sqlite")).unwrap(),
            corrupted
        );
        let original = match id {
            "compat-analysis" => &completed,
            "compat-retry" => &failed,
            _ => &initial,
        };
        core.db
            .lock()
            .unwrap()
            .execute(
                "UPDATE settings SET value=?1 WHERE key=?2",
                params![original.to_string(), format!("{PREFIX}{id}")],
            )
            .unwrap();
    }
    let path = Path::new(text(&backup, "path")).join("workbench.sqlite");
    for field in ["result", "receipt", "state", "ready-plan"] {
        let source = Connection::open(&path).unwrap();
        for (id, value) in [("compat-analysis", &completed), ("frozen-ready", &initial)] {
            source
                .execute(
                    "UPDATE settings SET value=?1 WHERE key=?2",
                    params![value.to_string(), format!("{PREFIX}{id}")],
                )
                .unwrap();
        }
        let mut corrupted = if field == "ready-plan" {
            initial.clone()
        } else {
            completed.clone()
        };
        match field {
            "result" => corrupted["result"] = Value::Null,
            "receipt" => corrupted["steps"][0]["coverage"]["receiptKnown"] = json!(false),
            "state" => corrupted["steps"][0]["state"] = json!("failed"),
            _ => corrupted["steps"][0]["context"]["items"][0]["quote"] = json!("伪造"),
        };
        let id = if field == "ready-plan" {
            "frozen-ready"
        } else {
            "compat-analysis"
        };
        source
            .execute(
                "UPDATE settings SET value=?1 WHERE key=?2",
                params![corrupted.to_string(), format!("{PREFIX}{id}")],
            )
            .unwrap();
        drop(source);
        let source_bytes = fs::read(&path).unwrap();
        assert!(core
            .call(
                "backup.restore",
                json!({"path":backup["path"],"confirmed":true})
            )
            .is_err());
        assert_eq!(rows(&core.db.lock().unwrap()), current_rows);
        assert_eq!(fs::read(&path).unwrap(), source_bytes);
    }
}

#[test]
fn context_analysis_actual_serializer_handles_long_metadata_and_multiple_reductions_without_omission(
) {
    let (_temp, core) = crate::test_support::core();
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "中文😀分段测试",
            selection(&"连续来源😀。".repeat(2600)),
        ),
        "actual-serializer-long",
    );
    for step in run["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["kind"] == "read")
    {
        let claimed = claim(&core, &run, text(step, "id"));
        let tail = format!("TAIL-{}", text(step, "id"));
        finish(
            &core,
            &claimed,
            &format!("{}{}", "长中间结果😀。".repeat(600), tail),
        );
    }
    let mut tails = HashSet::new();
    let mut final_claim = Value::Null;
    for _ in 0..8 {
        let next = claim(&core, &run, "synthesis");
        if next["nextAction"] == "generate" {
            final_claim = next;
            break;
        }
        assert_eq!(next["nextAction"], "wait");
        let expanded = get(&core, text(&run, "id"));
        for step in expanded["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|step| step["kind"] == "reduce" && step["state"] == "ready")
        {
            let claimed = claim(&core, &run, text(step, "id"));
            let context = &claimed["request"]["context"];
            let before = context.clone();
            let (prompt, receipt) =
                research_agent::preview_prompt(text(&claimed["request"], "prompt"), Some(context))
                    .unwrap();
            assert_eq!(*context, before);
            assert_eq!(receipt["readingBudget"]["omittedPassages"], 0);
            assert!(prompt.contains("analysisSources"));
            for item in context["items"].as_array().unwrap() {
                for read in run["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|step| step["kind"] == "read")
                {
                    let tail = format!("TAIL-{}", text(read, "id"));
                    if text(item, "quote").contains(&tail) {
                        tails.insert(tail);
                    }
                }
            }
            finish(
                &core,
                &claimed,
                "短归并结果35字符，保留数值 $x=5$ 和来源，明确缺口。",
            );
        }
    }
    assert_eq!(
        tails.len(),
        run["coverage"]["readSteps"].as_u64().unwrap() as usize
    );
    assert_eq!(final_claim["nextAction"], "generate");
    let (_, receipt) = research_agent::preview_prompt(
        text(&final_claim["request"], "prompt"),
        Some(&final_claim["request"]["context"]),
    )
    .unwrap();
    assert_eq!(receipt["readingBudget"]["omittedPassages"], 0);
    let result = finish(&core, &final_claim, "最终整合");
    assert_eq!(receipt["readingBudget"]["omittedCharacters"], 0);
    assert!(receipt["readingBudget"]["omittedReferences"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(receipt["readingBudget"]["omittedPassageReferences"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        receipt["readingBudget"]["providedReferences"]
            .as_array()
            .unwrap()
            .len(),
        final_claim["request"]["context"]["items"]
            .as_array()
            .unwrap()
            .len()
    );
    assert_eq!(result["run"]["coverage"]["complete"], true);
}

#[test]
fn context_analysis_sixteen_mib_save_boundary_retains_parent_and_original_terminal_model() {
    let (_temp, core) = crate::test_support::core();
    let db_before = fs::read(core.root.join("workbench.sqlite")).unwrap();
    assert!(core.call("context-analysis.prepare",json!({"workspaceId":crate::workspace_id(&core.root),"scope":{"kind":"selection"},"question":"大输入","selection":selection(&"X".repeat(8*1024*1024)),"maxStepCharacters":32000})).unwrap_err().contains("16MB"));
    assert_eq!(
        fs::read(core.root.join("workbench.sqlite")).unwrap(),
        db_before
    );
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "原终态保存边界",
            selection(&"X".repeat(8000)),
        ),
        "parent-save-boundary",
    );
    for index in 1..=3 {
        let claimed = claim(&core, &run, &format!("read-{index}"));
        finish(&core, &claimed, &"R".repeat(4 * 1024 * 1024));
    }
    let fourth = claim(&core, &run, "read-4");
    begin(&core, &fourth);
    core.call(
        "model.runs.finish",
        packet(&core, &fourth, "completed", &"R".repeat(4 * 1024 * 1024)),
    )
    .unwrap();
    let raw_before = core
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT value FROM settings WHERE key='context-analysis:parent-save-boundary'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    let original_model = core
        .call(
            "model.runs.get",
            json!({"workspaceId":crate::workspace_id(&core.root),"id":fourth["modelRunId"]}),
        )
        .unwrap()["run"]
        .clone();
    assert!(core.call("context-analysis.step.record",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-4","modelRunId":fourth["modelRunId"]})).unwrap_err().contains("16MB"));
    assert_eq!(
        core.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT value FROM settings WHERE key='context-analysis:parent-save-boundary'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        raw_before
    );
    assert_eq!(
        claim(&core, &run, "read-4")["nextAction"],
        "persist-existing"
    );
    assert_eq!(
        core.call(
            "model.runs.get",
            json!({"workspaceId":crate::workspace_id(&core.root),"id":fourth["modelRunId"]})
        )
        .unwrap()["run"]["result"]["text"]
            .as_str()
            .unwrap()
            .len(),
        4 * 1024 * 1024
    );
    let backup = core.call("backup", json!({})).unwrap();
    assert_eq!(
        core.call(
            "backup.restore",
            json!({"path":backup["path"],"confirmed":true})
        )
        .unwrap()["databaseRestored"],
        true
    );
    assert_eq!(
        core.call(
            "model.runs.get",
            json!({"workspaceId":crate::workspace_id(&core.root),"id":fourth["modelRunId"]})
        )
        .unwrap()["run"],
        original_model
    );
    assert_eq!(
        claim(&core, &run, "read-4")["nextAction"],
        "persist-existing"
    );
}

#[test]
fn context_analysis_readonly_preview_preserves_unicode_tail_and_original_scope() {
    let (_temp, core) = crate::test_support::core();
    let body = format!("{}TAIL-结束", "第一行😀。\n".repeat(950));
    let db_before = fs::read(core.root.join("workbench.sqlite")).unwrap();
    let prepared = prepare(
        &core,
        json!({"kind":"selection"}),
        "解释选区",
        selection(&body),
    );
    assert_eq!(
        fs::read(core.root.join("workbench.sqlite")).unwrap(),
        db_before
    );
    let reconstructed = prepared["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["kind"] == "read")
        .map(|step| text(&step["context"]["items"][0], "quote"))
        .collect::<String>();
    assert_eq!(reconstructed, body);
    assert!(prepared["steps"].as_array().unwrap().len() > 2);
    assert_eq!(
        prepared["coverage"]["totalCharacters"],
        body.chars().count()
    );
    assert!(prepared["sources"]
        .as_array()
        .unwrap()
        .iter()
        .all(|source| source["sourceKind"] == "selection"));
    let run = start(&core, prepared, "selection-run");
    assert!(core.call("context-analysis.step.claim",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"synthesis"})).unwrap_err().contains("真实终态"));
    for step in run["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["kind"] == "read")
    {
        let claimed = claim(&core, &run, text(step, "id"));
        finish(&core, &claimed, "实际原段分析");
    }
    let claimed = claim(&core, &run, "synthesis");
    let final_result = finish(&core, &claimed, "完整链整合");
    assert_eq!(final_result["run"]["state"], "completed");
    assert_eq!(final_result["run"]["result"]["text"], "完整链整合");
    assert_eq!(final_result["run"]["coverage"]["complete"], true);
    validate_records(&core.db.lock().unwrap()).unwrap();
}

#[test]
fn context_analysis_project_scope_and_version_are_checked_before_new_reads_only() {
    let (temp, core) = crate::test_support::core();
    let note = core
        .call(
            "notes.save",
            json!({"title":"Research note","content":"calibration Bayesian ".repeat(400)}),
        )
        .unwrap()["note"]
        .clone();
    let other = core
        .call(
            "notes.save",
            json!({"title":"Other project note","content":"FORBIDDEN-OTHER-PROJECT"}),
        )
        .unwrap()["note"]
        .clone();
    let project=core.call("projects.save",json!({"name":"Analysis project","question":"研究目标 calibration","noteIds":[note["id"]]})).unwrap();
    let _other_project = core
        .call(
            "projects.save",
            json!({"name":"Other project","noteIds":[other["id"]]}),
        )
        .unwrap();
    let before = core
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT value FROM settings WHERE key='workspace'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .unwrap();
    let prepared = prepare(
        &core,
        json!({"kind":"project","projectId":project["id"],"mode":"all"}),
        "研究 calibration",
        Value::Null,
    );
    assert!(!prepared.to_string().contains("FORBIDDEN-OTHER-PROJECT"));
    assert_eq!(
        core.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT value FROM settings WHERE key='workspace'",
                [],
                |row| row.get::<_, String>(0)
            )
            .optional()
            .unwrap(),
        before
    );
    let run = start(&core, prepared, "project-run");
    let first = claim(&core, &run, text(&run["steps"][0], "id"));
    begin(&core, &first);
    let original_packet = packet(&core, &first, "completed", "ORIGINAL-RESULT");
    core.call("model.runs.finish", original_packet).unwrap();
    core.call(
        "notes.save",
        json!({"id":note["id"],"title":"Research note","content":"CHANGED-CURRENT"}),
    )
    .unwrap();
    assert_eq!(
        record(&core, &first)["step"]["resultText"],
        "ORIGINAL-RESULT"
    );
    assert!(core.call("context-analysis.step.claim",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":run["steps"][1]["id"]})).unwrap_err().contains("版本已变化"));
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(
        get(&reopened, "project-run")["steps"][0]["resultText"],
        "ORIGINAL-RESULT"
    );
}

#[test]
fn context_analysis_rejects_forged_model_requests_and_external_record_text() {
    let (_temp, core) = crate::test_support::core();
    let prepared = prepare(
        &core,
        json!({"kind":"selection"}),
        "研究问题",
        selection("source evidence"),
    );
    let run = start(&core, prepared, "identity-run");
    let claimed = claim(&core, &run, "read-1");
    let mut forged = claimed.clone();
    forged["request"]["prompt"] = json!("Other prompt");
    assert!(begin_result(&core, &forged).is_err());
    assert!(core.call("context-analysis.step.record",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-1","modelRunId":claimed["modelRunId"],"resultText":"FAKE"})).unwrap_err().contains("不接受外部"));
    finish(&core, &claimed, "REAL");
    assert_eq!(claim(&core, &run, "read-1")["nextAction"], "none");
}

#[test]
fn context_analysis_cancelled_pending_results_recover_without_claim_or_inference() {
    let (temp, core) = crate::test_support::core();
    let prepared = prepare(
        &core,
        json!({"kind":"selection"}),
        "解释来源",
        selection("SOURCE-PACKET"),
    );
    let run = start(&core, prepared, "cancel-pending");
    let claimed = claim(&core, &run, "read-1");
    begin(&core, &claimed);
    let original = packet(&core, &claimed, "completed", "PENDING-ORIGINAL");
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_analysis_finish BEFORE UPDATE ON model_runs BEGIN SELECT RAISE(ABORT,'injected finish failure'); END;").unwrap();
    assert!(core.call("model.runs.finish", original.clone()).is_err());
    core.call("model.runs.finish.handoff",json!({"workspaceId":crate::workspace_id(&core.root),"id":claimed["modelRunId"],"expectedRevision":1,"inferenceFinished":true,"pending":{"formatVersion":1,"packet":original,"queuedAt":"2026-12-05T00:00:00Z"}})).unwrap();
    core.call(
        "context-analysis.run.cancel",
        json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"]}),
    )
    .unwrap();
    assert_eq!(
        get(&core, "cancel-pending")["steps"][0]["nextAction"],
        "persist-existing"
    );
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    reopened
        .db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_analysis_finish")
        .unwrap();
    reopened.call("model.runs.finish", original).unwrap();
    let saved = record(&reopened, &claimed);
    assert_eq!(saved["run"]["state"], "cancelled");
    assert_eq!(saved["step"]["resultText"], "PENDING-ORIGINAL");
    assert_eq!(
        get(&reopened, "cancel-pending")["steps"][1]["state"],
        "cancelled"
    );
    assert_eq!(claim(&reopened, &run, "synthesis")["nextAction"], "none");
    assert_eq!(
        reopened
            .call(
                "model.runs.list",
                json!({"workspaceId":crate::workspace_id(&reopened.root)})
            )
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn context_analysis_cancelled_retry_requires_confirmation_and_preserves_original_attempt() {
    let (temp, core) = crate::test_support::core();
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "显式重试",
            selection(&"资料".repeat(2400)),
        ),
        "cancel-confirmed-retry",
    );
    let claimed = claim(&core, &run, "read-1");
    begin(&core, &claimed);
    core.call(
        "context-analysis.run.cancel",
        json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"]}),
    )
    .unwrap();
    core.call(
        "model.runs.finish",
        packet(&core, &claimed, "cancelled", ""),
    )
    .unwrap();
    let saved = record(&core, &claimed);
    assert_eq!(saved["run"]["state"], "cancelled");
    assert_eq!(saved["step"]["state"], "cancelled");
    assert!(saved["run"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .all(|step| step["state"] == "cancelled"));
    let original_step = saved["step"].clone();
    let original_model = core
        .call(
            "model.runs.get",
            json!({"workspaceId":crate::workspace_id(&core.root),"id":claimed["modelRunId"]}),
        )
        .unwrap()["run"]
        .clone();
    let original_json = core
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [format!("{PREFIX}{}", text(&run, "id"))],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    for confirmed in [Value::Null, json!(false)] {
        assert!(core.call("context-analysis.step.retry", json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-1","confirmed":confirmed})).unwrap_err().contains("明确确认"));
    }
    assert_eq!(
        core.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [format!("{PREFIX}{}", text(&run, "id"))],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        original_json
    );
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(get(&reopened, text(&run, "id"))["state"], "cancelled");
    assert_eq!(claim(&reopened, &run, "read-2")["nextAction"], "none");
    let retried = reopened.call("context-analysis.step.retry", json!({"workspaceId":crate::workspace_id(&reopened.root),"runId":run["id"],"stepId":"read-1","confirmed":true})).unwrap();
    assert_eq!(retried["run"]["state"], "prepared");
    assert!(retried["run"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .all(|step| step["state"] == "ready"));
    assert_eq!(retried["step"]["attempt"], 2);
    assert_ne!(retried["step"]["modelRunId"], claimed["modelRunId"]);
    let mut history = original_step;
    history.as_object_mut().unwrap().remove("attempts");
    history.as_object_mut().unwrap().remove("nextAction");
    assert_eq!(retried["step"]["attempts"][0], history);
    assert_eq!(reopened.call("model.runs.get", json!({"workspaceId":crate::workspace_id(&reopened.root),"id":claimed["modelRunId"]})).unwrap()["run"], original_model);
    let next = claim(&reopened, &run, "read-1");
    assert_eq!(next["nextAction"], "generate");
    assert_eq!(next["step"]["context"]["attempt"], 2);
    assert!(
        get(&reopened, text(&run, "id"))["steps"][0]["attempts"][0]["sourceModelRunId"].is_string()
    );
    validate_records(&reopened.db.lock().unwrap()).unwrap();
}

#[test]
fn context_analysis_confirmed_retry_cannot_replace_inputs_after_integration_started() {
    let (_temp, core) = crate::test_support::core();
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "保留原整合",
            selection("资料"),
        ),
        "cancel-after-integration",
    );
    let read = claim(&core, &run, "read-1");
    begin(&core, &read);
    core.call("model.runs.finish", packet(&core, &read, "failed", ""))
        .unwrap();
    record(&core, &read);
    let synthesis = claim(&core, &run, "synthesis");
    assert_eq!(synthesis["nextAction"], "generate");
    core.call(
        "context-analysis.run.cancel",
        json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"]}),
    )
    .unwrap();
    let before = get(&core, text(&run, "id"));
    assert!(core.call("context-analysis.step.retry",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-1","confirmed":true})).unwrap_err().contains("整合已开始"));
    assert_eq!(get(&core, text(&run, "id")), before);
}

#[test]
fn context_analysis_retry_failed_sibling_and_synthesis_preserves_completed_predecessors_and_attempts(
) {
    let (_temp, core) = crate::test_support::core();
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "归并重试",
            selection("原资料"),
        ),
        "reduce-retry",
    );
    let read = claim(&core, &run, "read-1");
    finish(&core, &read, &"原长结果😀。".repeat(850));
    assert_eq!(claim(&core, &run, "synthesis")["nextAction"], "wait");
    let expanded = get(&core, text(&run, "id"));
    let reductions = list(&expanded)
        .unwrap()
        .iter()
        .filter(|step| step["kind"] == "reduce")
        .collect::<Vec<_>>();
    assert!(reductions.len() >= 2);
    let first = claim(&core, &run, text(reductions[0], "id"));
    finish(&core, &first, "已完成归并来源");
    let failed = claim(&core, &run, text(reductions[1], "id"));
    begin(&core, &failed);
    core.call("model.runs.finish", packet(&core, &failed, "failed", ""))
        .unwrap();
    record(&core, &failed);
    let old_model = core
        .call(
            "model.runs.get",
            json!({"workspaceId":crate::workspace_id(&core.root),"id":failed["modelRunId"]}),
        )
        .unwrap()["run"]
        .clone();
    let retry = core.call("context-analysis.step.retry", json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":failed["step"]["id"],"confirmed":true})).unwrap();
    assert_eq!(retry["step"]["attempt"], 2);
    assert_eq!(
        retry["step"]["attempts"][0]["sourceModelRunId"],
        failed["modelRunId"]
    );
    assert_eq!(
        get(&core, text(&run, "id"))["steps"]
            [step_index(&expanded, text(reductions[0], "id")).unwrap()]["state"],
        "completed"
    );
    assert_eq!(
        core.call(
            "model.runs.get",
            json!({"workspaceId":crate::workspace_id(&core.root),"id":failed["modelRunId"]})
        )
        .unwrap()["run"],
        old_model
    );
    let retried = claim(&core, &run, text(reductions[1], "id"));
    finish(&core, &retried, "同层重试原来源");
    for step in reductions.iter().skip(2) {
        let claimed = claim(&core, &run, text(step, "id"));
        finish(&core, &claimed, "归并原来源");
    }
    let synthesis = claim(&core, &run, "synthesis");
    begin(&core, &synthesis);
    core.call("model.runs.finish", packet(&core, &synthesis, "failed", ""))
        .unwrap();
    record(&core, &synthesis);
    let before = load(&core.db.lock().unwrap(), text(&run, "id")).unwrap().0;
    let before_models = rows(&core.db.lock().unwrap())["model_runs"].clone();
    let retry = core.call("context-analysis.step.retry", json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"synthesis","confirmed":true})).unwrap();
    assert_eq!(retry["step"]["attempt"], 2);
    let mut original_attempt = before["steps"].as_array().unwrap().last().unwrap().clone();
    original_attempt.as_object_mut().unwrap().remove("attempts");
    assert_eq!(retry["step"]["attempts"][0], original_attempt);
    assert_eq!(
        &retry["run"]["steps"].as_array().unwrap()[..before["steps"].as_array().unwrap().len() - 1]
            .iter()
            .map(|step| {
                let mut step = step.clone();
                step.as_object_mut().unwrap().remove("nextAction");
                step
            })
            .collect::<Vec<_>>(),
        &before["steps"].as_array().unwrap()[..before["steps"].as_array().unwrap().len() - 1]
    );
    assert_eq!(rows(&core.db.lock().unwrap())["model_runs"], before_models);
    let final_claim = claim(&core, &run, "synthesis");
    assert_eq!(
        finish(&core, &final_claim, "完成恢复综合")["run"]["state"],
        "completed"
    );
}

#[test]
fn context_analysis_large_intermediate_results_reduce_without_truncating_tails() {
    let (_temp, core) = crate::test_support::core();
    let prepared = prepare(
        &core,
        json!({"kind":"selection"}),
        "整合证据",
        selection("source"),
    );
    let run = start(&core, prepared, "reduce-run");
    let first = claim(&core, &run, "read-1");
    let result = format!("{}TAIL-READ-RESULT", "长结果😀\n".repeat(1200));
    finish(&core, &first, &result);
    let delayed = claim(&core, &run, "synthesis");
    assert_eq!(delayed["nextAction"], "wait");
    let updated = get(&core, "reduce-run");
    let full = updated["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["kind"] == "reduce")
        .map(|step| text(&step["context"]["items"][0], "quote"))
        .collect::<String>();
    assert_eq!(full, result);
    for step in updated["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["kind"] == "reduce")
    {
        let reduction = claim(&core, &updated, text(step, "id"));
        finish(&core, &reduction, "压缩后保留原来源及尾部");
    }
    let final_claim = claim(&core, &updated, "synthesis");
    let saved = finish(&core, &final_claim, "最终整合");
    assert_eq!(saved["run"]["state"], "completed");
}

fn write_parent(core: &Core, run: &Value) {
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE settings SET value=?1 WHERE key=?2",
            params![run.to_string(), format!("{PREFIX}{}", text(run, "id"))],
        )
        .unwrap();
}
fn rebind_local_step(run: &mut Value, index: usize) {
    let items = run["steps"][index]["context"]["items"]
        .as_array()
        .unwrap()
        .clone();
    run["steps"][index]["context"] = step_context(
        &run["request"],
        items,
        run["maxCharacters"].as_u64().unwrap() as usize,
    );
    let step = &mut run["steps"][index];
    step["coverage"]["plannedCharacters"] = step["context"]["characters"].clone();
    step["requestFingerprint"] = json!(fingerprint(
        &json!({"prompt":step["prompt"],"context":step["context"],"modelRunId":step["modelRunId"],"attempt":step["attempt"]})
    ));
}

#[test]
fn context_analysis_ready_dynamic_inputs_reject_forgery_and_missing_tail_before_read_backup_open_restore(
) {
    let (temp, core) = crate::test_support::core();
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "核验原归并链",
            selection(&"资料".repeat(1400)),
        ),
        "dynamic-frozen",
    );
    let first = claim(&core, &run, "read-1");
    finish(
        &core,
        &first,
        &format!("{}LAST-TAIL", "前序正文😀。".repeat(1100)),
    );
    let second = claim(&core, &run, "read-2");
    begin(&core, &second);
    core.call("model.runs.finish", packet(&core, &second, "failed", ""))
        .unwrap();
    record(&core, &second);
    assert_eq!(claim(&core, &run, "synthesis")["nextAction"], "wait");
    let original = load(&core.db.lock().unwrap(), text(&run, "id")).unwrap().0;
    let reduce_index = step_index(&original, "reduce-1-1").unwrap();
    let backup = core.call("backup", json!({})).unwrap();
    let original_rows = rows(&core.db.lock().unwrap());
    let retry_error = core.call("context-analysis.step.retry", json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-2","confirmed":true})).unwrap_err();
    assert!(retry_error.contains("输入已冻结"));
    assert_eq!(rows(&core.db.lock().unwrap()), original_rows);
    let mut mutations = Vec::new();
    for field in [
        "quote",
        "sourceId",
        "sourceReferences",
        "resultFingerprint",
        "quoteRange",
        "reference",
    ] {
        let mut changed = original.clone();
        let item = &mut changed["steps"][reduce_index]["context"]["items"][0];
        match field {
            "quote" => item["quote"] = json!("伪造同源正文"),
            "reference" => item["reference"] = json!("CA-R-other-P1"),
            "sourceReferences" => {
                item["sourceReference"][field] =
                    json!([{"sourceKind":"paper","sourceKey":"another-source"}])
            }
            "quoteRange" => item["sourceReference"][field]["end"] = json!(999999),
            _ => item["sourceReference"][field] = json!("another-original-model"),
        }
        rebind_local_step(&mut changed, reduce_index);
        mutations.push((field, changed));
    }
    for field in ["prompt", "dependsOn", "inputFrozen"] {
        let mut changed = original.clone();
        changed["steps"][reduce_index][field] = match field {
            "dependsOn" => json!(["read-2"]),
            "inputFrozen" => json!(false),
            _ => json!("伪造归并目的"),
        };
        rebind_local_step(&mut changed, reduce_index);
        mutations.push((field, changed));
    }
    let mut missing_tail = original.clone();
    let last_reduce = missing_tail["steps"]
        .as_array()
        .unwrap()
        .iter()
        .rposition(|step| step["kind"] == "reduce")
        .unwrap();
    let removed = missing_tail["steps"]
        .as_array_mut()
        .unwrap()
        .remove(last_reduce);
    let final_index = step_index(&missing_tail, "synthesis").unwrap();
    missing_tail["steps"][final_index]["dependsOn"]
        .as_array_mut()
        .unwrap()
        .retain(|id| *id != removed["id"]);
    for (index, step) in missing_tail["steps"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        step["ordinal"] = json!(index);
    }
    mutations.push(("missing-tail", missing_tail));
    let mut fake_synthesis = original.clone();
    let final_index = step_index(&fake_synthesis, "synthesis").unwrap();
    fake_synthesis["steps"][final_index]["prompt"] = json!("伪造未领取综合");
    mutations.push(("synthesis", fake_synthesis));
    for (case, changed) in &mutations {
        write_parent(&core, changed);
        let before_bytes = fs::read(core.root.join("workbench.sqlite")).unwrap();
        assert!(
            core.call(
                "context-analysis.run.get",
                json!({"workspaceId":crate::workspace_id(&core.root),"id":run["id"]})
            )
            .is_err(),
            "accepted {case}"
        );
        assert!(
            core.call("backup", json!({})).is_err(),
            "backup accepted {case}"
        );
        assert!(Core::open(temp.path()).is_err(), "open accepted {case}");
        assert_eq!(
            fs::read(core.root.join("workbench.sqlite")).unwrap(),
            before_bytes
        );
        write_parent(&core, &original);
        let source = Path::new(text(&backup, "path")).join("workbench.sqlite");
        let source_db = Connection::open(&source).unwrap();
        source_db
            .execute(
                "UPDATE settings SET value=?1 WHERE key=?2",
                params![changed.to_string(), format!("{PREFIX}{}", text(&run, "id"))],
            )
            .unwrap();
        drop(source_db);
        let source_bytes = fs::read(&source).unwrap();
        assert!(
            core.call(
                "backup.restore",
                json!({"path":backup["path"],"confirmed":true})
            )
            .is_err(),
            "restore accepted {case}"
        );
        assert_eq!(rows(&core.db.lock().unwrap()), original_rows);
        assert_eq!(fs::read(&source).unwrap(), source_bytes);
    }
}

#[test]
fn context_analysis_format_one_recursive_reductions_reopen_restore_and_save_original_pending_result(
) {
    let (temp, core) = crate::test_support::core();
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "旧归并格式兼容",
            selection("旧原资料"),
        ),
        "legacy-reduce",
    );
    let first = claim(&core, &run, "read-1");
    finish(
        &core,
        &first,
        &format!("{}FIRST-TAIL", "原长结果😀。".repeat(850)),
    );
    for depth in 1..=2 {
        assert_eq!(claim(&core, &run, "synthesis")["nextAction"], "wait");
        let mut original = load(&core.db.lock().unwrap(), text(&run, "id")).unwrap().0;
        let prefix = format!("reduce-{depth}-");
        let layer = list(&original)
            .unwrap()
            .iter()
            .filter(|step| text(step, "id").starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        let start = step_index(&original, text(&layer[0], "id")).unwrap();
        let mut legacy_steps = Vec::new();
        for step in &layer {
            for item in step["context"]["items"].as_array().unwrap() {
                let previous_id = text(&item["sourceReference"], "sourceKey")
                    .strip_prefix(&format!("{}:", text(&run, "id")))
                    .unwrap();
                let previous = &original["steps"][step_index(&original, previous_id).unwrap()];
                let mut legacy_item = analysis_input(&original, previous, true).unwrap();
                legacy_item["quote"] = item["quote"].clone();
                legacy_item["reference"] = item["reference"].clone();
                legacy_item["sourceReference"]["quoteRange"] =
                    item["sourceReference"]["quoteRange"].clone();
                let id = format!("{prefix}{}", legacy_steps.len() + 1);
                let mut legacy = new_step(
                    id.clone(),
                    "reduce",
                    "分段分析 · 中间整合".into(),
                    step_context(&original["request"], vec![legacy_item], 2000),
                    reduction_prompt(&original),
                );
                legacy["runId"] = run["id"].clone();
                legacy["modelRunId"] = json!(format!("{}-{id}-a1", text(&run, "id")));
                legacy["dependsOn"] = step["dependsOn"].clone();
                legacy["inputFrozen"] = json!(true);
                legacy_steps.push(legacy);
            }
        }
        let dependencies = json!(legacy_steps
            .iter()
            .map(|step| step["id"].clone())
            .collect::<Vec<_>>());
        original["steps"]
            .as_array_mut()
            .unwrap()
            .splice(start..start + layer.len(), legacy_steps);
        let final_index = step_index(&original, "synthesis").unwrap();
        original["steps"][final_index]["dependsOn"] = dependencies;
        for (index, step) in original["steps"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            step["ordinal"] = json!(index);
        }
        write_parent(&core, &original);
        let backup = core.call("backup", json!({})).unwrap();
        let reopened = Core::open(temp.path()).unwrap();
        assert_eq!(
            load(&reopened.db.lock().unwrap(), text(&run, "id"))
                .unwrap()
                .0,
            original
        );
        drop(reopened);
        core.call(
            "backup.restore",
            json!({"path":backup["path"],"confirmed":true}),
        )
        .unwrap();
        assert_eq!(
            load(&core.db.lock().unwrap(), text(&run, "id")).unwrap().0,
            original
        );
        for step in list(&original)
            .unwrap()
            .iter()
            .filter(|step| text(step, "id").starts_with(&prefix))
        {
            let claimed = claim(&core, &run, text(step, "id"));
            begin(&core, &claimed);
            let result = if depth == 1 {
                "递归原结果😀。".repeat(200)
            } else {
                "最终压缩保留引用".into()
            };
            core.call(
                "model.runs.finish",
                packet(&core, &claimed, "completed", &result),
            )
            .unwrap();
            let reopened = Core::open(temp.path()).unwrap();
            assert_eq!(
                claim(&reopened, &run, text(step, "id"))["nextAction"],
                "persist-existing"
            );
            record(&reopened, &claimed);
        }
    }
    let final_claim = claim(&core, &run, "synthesis");
    let saved = finish(&core, &final_claim, "旧记录完整恢复");
    assert_eq!(saved["run"]["state"], "completed");
    let before_result = saved["run"]["result"].clone();
    core.call(
        "context-analysis.run.cancel",
        json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"]}),
    )
    .unwrap();
    assert_eq!(get(&core, text(&run, "id"))["result"], before_result);
}

#[test]
fn context_analysis_new_read_rejects_changed_quote_even_with_recomputed_preview_fingerprints() {
    let (_temp, core) = crate::test_support::core();
    let mut prepared = prepare(
        &core,
        json!({"kind":"selection"}),
        "冻结原资料",
        selection("ORIGINAL-FACT"),
    );
    let original = start(&core, prepared.clone(), "rehashed-read");
    let mut items = prepared["steps"][0]["context"]["items"]
        .as_array()
        .unwrap()
        .clone();
    items[0]["quote"] = json!("FABRICAT-FACT");
    prepared["steps"][0] = read_step(&prepared["request"], items, 0, 2000);
    prepared["steps"][0]["ordinal"] = json!(0);
    prepared.as_object_mut().unwrap().remove("planFingerprint");
    prepared["planFingerprint"] = json!(fingerprint(&prepared));
    let mut run = load(&core.db.lock().unwrap(), text(&original, "id"))
        .unwrap()
        .0;
    prepared["steps"][0]["runId"] = run["id"].clone();
    prepared["steps"][0]["modelRunId"] = run["steps"][0]["modelRunId"].clone();
    run["steps"][0] = prepared["steps"][0].clone();
    run["planFingerprint"] = prepared["planFingerprint"].clone();
    run["frozenInput"]["preparedFingerprint"] = run["planFingerprint"].clone();
    run["requestFingerprint"] = json!(fingerprint(&run["frozenInput"]));
    write_parent(&core, &run);
    validate_envelope(&run, text(&run, "id")).unwrap();
    let before = rows(&core.db.lock().unwrap());
    let error = core.call("context-analysis.step.claim", json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-1"})).unwrap_err();
    assert!(error.contains("实际资料"));
    assert_eq!(rows(&core.db.lock().unwrap()), before);
}

#[test]
fn context_analysis_reads_every_indexed_chunk_after_three_hundred_in_chapter_order_without_writes()
{
    let (_temp, core) = crate::test_support::core();
    let path = core.root.join("synthetic-source.pdf");
    fs::write(&path, b"synthetic indexed byte fixture").unwrap();
    let sha = crate::hash(&fs::read(&path).unwrap());
    let paper =
        json!({"id":"indexed-paper","title":"Long indexed paper","key":"","abstract":"摘要"});
    let attachment = json!({"key":"LONGATT1","paperId":"indexed-paper","path":path,"contentType":"application/pdf"});
    {
        let db = core.db.lock().unwrap();
        db.execute("INSERT INTO papers VALUES('indexed-paper','','','Long indexed paper','longindexedpaper',?1,'Inbox','original')",[paper.to_string()]).unwrap();
        db.execute(
            "INSERT INTO attachments VALUES('LONGATT1','indexed-paper',?1,'original')",
            [attachment.to_string()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO attachment_state VALUES('indexed-paper','LONGATT1',?1,'original')",
            [json!({"sha256":sha,"sourceStatus":"current"}).to_string()],
        )
        .unwrap();
        db.execute("INSERT INTO attachment_index VALUES('indexed-paper','LONGATT1','pdf-text',?1,'',?2,'original-index')",params![sha,json!({"chunks":350,"pages":350}).to_string()]).unwrap();
        for index in 0..350 {
            let section = if index < 175 { "Methods" } else { "Results" };
            let body = format!(
                "正文😀 #{index} {}\n",
                if index == 349 {
                    "FINAL-TAIL-349"
                } else {
                    "calibration"
                }
            );
            db.execute("INSERT INTO chunks(id,paper_id,text,page,source,section,parser_version,fingerprint,attachment_key,kind,section_id,block_index,quote_source) VALUES(?1,'indexed-paper',?2,?3,'synthetic',?4,'pdfjs-text','stable-index','LONGATT1','paragraph',?4,?3,'pdf-text-layer')",params![format!("chunk-{index}"),body,index+1,section]).unwrap();
        }
    }
    let before = rows(&core.db.lock().unwrap());
    let original_files = files(&core.root);
    let prepared = prepare(
        &core,
        json!({"kind":"attachment","paperId":"indexed-paper","attachmentKey":"LONGATT1"}),
        "解释 calibration",
        Value::Null,
    );
    assert_eq!(rows(&core.db.lock().unwrap()), before);
    assert_eq!(files(&core.root), original_files);
    assert_eq!(prepared["sources"].as_array().unwrap().len(), 350);
    let reads = prepared["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["kind"] == "read")
        .collect::<Vec<_>>();
    let items = reads
        .iter()
        .flat_map(|step| step["context"]["items"].as_array().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(items.len(), 350);
    assert!(text(items[349], "quote").contains("FINAL-TAIL-349"));
    assert!(reads.len() < 350);
    assert!(reads.iter().all(|step| step["context"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["section"] == step["context"]["items"][0]["section"])));
    let mut regrouped = prepared.clone();
    let mut regrouped_steps = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let mut step = read_step(&prepared["request"], vec![(*item).clone()], index, 2000);
            step["ordinal"] = json!(index);
            step
        })
        .collect::<Vec<_>>();
    let mut synthesis = prepared["steps"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    synthesis["ordinal"] = json!(regrouped_steps.len());
    regrouped_steps.push(synthesis);
    regrouped["steps"] = json!(regrouped_steps);
    regrouped["coverage"]["readSteps"] = json!(350);
    regrouped.as_object_mut().unwrap().remove("planFingerprint");
    regrouped["planFingerprint"] = json!(fingerprint(&regrouped));
    assert_ne!(regrouped["planFingerprint"], prepared["planFingerprint"]);
    let run = start(&core, prepared, "long-indexed");
    let mut historical = load(&core.db.lock().unwrap(), text(&run, "id")).unwrap().0;
    historical["steps"] = regrouped["steps"].clone();
    for step in historical["steps"].as_array_mut().unwrap() {
        step["runId"] = run["id"].clone();
        step["modelRunId"] = json!(format!("{}-{}-a1", text(&run, "id"), text(step, "id")));
    }
    historical["plannedCoverage"] = regrouped["coverage"].clone();
    historical["planFingerprint"] = regrouped["planFingerprint"].clone();
    historical["frozenInput"]["preparedFingerprint"] = historical["planFingerprint"].clone();
    historical["requestFingerprint"] = json!(fingerprint(&historical["frozenInput"]));
    validate_envelope(&historical, text(&run, "id")).unwrap();
    core.analysis_verify_sources(&historical).unwrap();
    let first = claim(&core, &run, "read-1");
    finish(&core, &first, "保存索引来源结果");
    fs::write(path, b"changed byte fixture").unwrap();
    assert_eq!(
        get(&core, "long-indexed")["steps"][0]["resultText"],
        "保存索引来源结果"
    );
    assert!(core.call("context-analysis.step.claim",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-2"})).unwrap_err().contains("版本已变化"));
}

#[test]
fn context_analysis_final_receipt_tracks_only_actually_sent_intermediate_sources() {
    let (_temp, core) = crate::test_support::core();
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "范围",
            selection(&"x".repeat(3000)),
        ),
        "final-receipt",
    );
    finish(&core, &claim(&core, &run, "read-1"), "A");
    finish(&core, &claim(&core, &run, "read-2"), "B");
    let final_claim = claim(&core, &run, "synthesis");
    begin(&core, &final_claim);
    let mut result = packet(&core, &final_claim, "completed", "只整合A");
    let items = final_claim["step"]["context"]["items"].as_array().unwrap();
    result["result"]["evidenceReceipt"]["readingBudget"] = json!({"scientificCharacters":1,"omittedCharacters":1,"providedReferences":[items[0]["reference"]],"omittedReferences":[items[1]["reference"]],"omittedPassageReferences":[]});
    core.call("model.runs.finish", result).unwrap();
    let saved = record(&core, &final_claim);
    assert_eq!(saved["run"]["state"], "partial");
    assert_eq!(
        saved["run"]["result"]["sourceReferences"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        saved["run"]["result"]["readingSourceReferences"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(saved["step"]["coverage"]["complete"], false);
}

#[test]
fn context_analysis_save_failure_reuses_the_original_model_and_unknown_format_is_rejected_before_reopen(
) {
    let (temp, core) = crate::test_support::core();
    let run = start(
        &core,
        prepare(
            &core,
            json!({"kind":"selection"}),
            "保存",
            selection("SOURCE"),
        ),
        "save-failure",
    );
    let claimed = claim(&core, &run, "read-1");
    begin(&core, &claimed);
    core.call(
        "model.runs.finish",
        packet(&core, &claimed, "completed", "ORIGINAL-SAVED-MODEL"),
    )
    .unwrap();
    let before = load(&core.db.lock().unwrap(), "save-failure").unwrap().1;
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_analysis_record BEFORE UPDATE ON settings WHEN NEW.key LIKE 'context-analysis:%' BEGIN SELECT RAISE(ABORT,'injected parent save failure'); END;").unwrap();
    let args = json!({"workspaceId":crate::workspace_id(&core.root),"runId":run["id"],"stepId":"read-1","modelRunId":claimed["modelRunId"]});
    assert!(core
        .call("context-analysis.step.record", args.clone())
        .is_err());
    assert_eq!(
        load(&core.db.lock().unwrap(), "save-failure").unwrap().1,
        before
    );
    assert_eq!(
        claim(&core, &run, "read-1")["nextAction"],
        "persist-existing"
    );
    core.db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_analysis_record")
        .unwrap();
    core.call("context-analysis.step.record", args).unwrap();
    let mut corrupt = load(&core.db.lock().unwrap(), "save-failure").unwrap().0;
    corrupt["formatVersion"] = json!(99);
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE settings SET value=?1 WHERE key='context-analysis:save-failure'",
            [corrupt.to_string()],
        )
        .unwrap();
    assert!(core
        .call(
            "context-analysis.run.get",
            json!({"workspaceId":crate::workspace_id(&core.root),"id":"save-failure"})
        )
        .is_err());
    assert!(core.call("backup", json!({})).is_err());
    drop(core);
    let sha = crate::hash(&fs::read(temp.path().join("workbench.sqlite")).unwrap());
    assert!(Core::open(temp.path()).is_err());
    assert_eq!(
        crate::hash(&fs::read(temp.path().join("workbench.sqlite")).unwrap()),
        sha
    );
}
