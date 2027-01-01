use super::*;
use crate::{hash, CorePaths};
use rusqlite::{types::Value as SqlValue, OpenFlags};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

fn candidate(id: &str, paper: &str) -> Value {
    json!({"id":id,"paperId":paper,"attachmentKey":"RECOM001","paperTitle":"Synthetic caption source","caption":"Figure 1. Calibration compared with independent validation.","figureNumber":"Figure 1","availability":"metadata-only","assetRef":null,"page":null,"pageVerification":"unverified","sourceBlockId":"synthetic-caption-1","sourceSha256":null,"originKind":"mineru"})
}
fn recommendation(id: &str, paper: &str, caption_reference: &Value) -> Value {
    json!({"candidateId":id,"paperId":paper,"attachmentKey":"RECOM001","reason":"图注区分校准与独立验证，适合说明验证边界。","usage":"在关键结果部分并列解释两类验证依据。","sectionIds":["results"],"sourceReferences":[caption_reference]})
}
fn report_answer(recommendations: Value) -> Value {
    json!({"sections":SECTION_IDS.iter().map(|id|json!({"id":id,"text":"Synthetic saved synthesis; no actual inference.","figureIds":[],"sourceReferences":[]})).collect::<Vec<_>>(),"figureRecommendations":recommendations})
}
fn parsing_fixture() -> (Value, Vec<Value>, Value) {
    let run = json!({"figures":[candidate("synthetic-figure","synthetic-paper")],"papers":[],"request":{},"skill":{}});
    let (plan, items) = figure_recommendation_plan(&run);
    let caption = plan["candidates"][0]["captionReference"].clone();
    let list = vec![
        json!({"id":"synthesis","kind":"synthesis","state":"completed","context":{"figureRecommendationPlan":plan,"items":items},"coverage":{"receiptKnown":true,"providedReferences":[caption],"omittedReferences":[],"omittedPassageReferences":[]}}),
    ];
    let answer = report_answer(json!([recommendation(
        "synthetic-figure",
        "synthetic-paper",
        &caption
    )]));
    (run, list, answer)
}

fn rendered_evidence(prompt: &str) -> Value {
    let start = prompt.find("<research_evidence>\n").unwrap() + "<research_evidence>\n".len();
    serde_json::from_str(&prompt[start..prompt.find("\n</research_evidence>").unwrap()]).unwrap()
}

fn long_records_fixture() -> (Value, Vec<Value>) {
    let run = json!({"figureRecommendationFormatVersion":1,"figures":(0..18).map(|index|candidate(&format!("budget-figure-{index}"),"budget-paper")).collect::<Vec<_>>(),"papers":[{"paperId":"budget-paper","level":"fulltext-mineru","issues":[],"title":"Synthetic budget source"}],"request":{"focus":"仅验证发送预算"},"skill":{}});
    let list = (0..24).map(|index| {
        let reference = format!("READ-{index}");
        let quote = "原文来源字符😀".repeat(160);
        json!({"id":format!("read-{index}"),"paperId":"budget-paper","kind":"read","state":"completed","sourceModelRunId":format!("model-{index}"),"resultText":"完整模型阅读记录😀".repeat(600),"context":{"items":[{"reference":reference,"paperId":"budget-paper","quote":quote}]},"coverage":{"plannedCharacters":quote.chars().count(),"sentCharacters":quote.chars().count(),"receiptKnown":true,"complete":true,"providedReferences":[reference],"omittedReferences":[],"omittedPassageReferences":[]}})
    }).collect();
    (run, list)
}

#[test]
fn synthesis_adapts_to_actual_serializer_without_changing_local_reading_sources() {
    let (run, list) = long_records_fixture();
    let before = (run.clone(), list.clone());
    let (prompt, context) = synthesis_request(&run, &list).unwrap();
    let (outbound, receipt) = research_agent::preview_prompt(&prompt, Some(&context)).unwrap();
    let budget = &context["readingRecordBudget"];
    assert_eq!(budget["storedCharacters"], 63984);
    assert!(budget["sentCharacters"].as_u64().unwrap() < 63984);
    assert_eq!(budget["candidateOmittedCount"], 0);
    assert_eq!(context["partialCoverage"], true);
    assert_eq!(context["figureRecommendationPlan"]["candidates"].as_array().unwrap().len(), 18);
    for (index, record) in context["readingRecords"].as_array().unwrap().iter().enumerate() {
        assert_eq!(text(record,"modelReadingRecord"), text(&list[index],"resultText").chars().take(2666).collect::<String>());
        assert_eq!(record["recordOmittedCharacters"].as_u64().unwrap(), text(&list[index],"resultText").chars().count() as u64 - record["recordSentCharacters"].as_u64().unwrap());
    }
    let evidence = rendered_evidence(&outbound);
    assert!(evidence.get("readingRecords").is_none());
    assert!(evidence.get("figureRecommendationPlanBeforeBudget").is_none());
    assert_eq!(receipt["readingBudget"]["readingRecordSentCharacters"], budget["sentCharacters"]);
    assert_eq!(receipt["readingBudget"]["readingRecordOmittedCharacters"], budget["omittedCharacters"]);
    assert!(receipt["readingBudget"]["serializedCharacters"].as_u64().unwrap() <= receipt["readingBudget"]["serializedLimitCharacters"].as_u64().unwrap());
    assert!(receipt["readingBudget"]["promptCharacters"].as_u64().unwrap() <= receipt["readingBudget"]["promptLimitCharacters"].as_u64().unwrap());
    crate::model_runs::evidence_receipt(&receipt).unwrap();
    for field in ["readingRecordSentCharacters","readingRecordOmittedCharacters","candidateOmittedCount"] {
        let mut invalid = receipt.clone();
        invalid["readingBudget"][field] = json!(-1);
        assert!(crate::model_runs::evidence_receipt(&invalid).is_err());
    }
    assert_eq!((run.clone(),list.clone()),before);
    assert!(prompt.contains(&format!("省略 {} 字符",budget["omittedCharacters"])));
    let mut full = context.clone();
    full["readingRecordBudget"].as_object_mut().unwrap().remove("recordsInPrompt");
    assert!(research_agent::preview_prompt(&prompt,Some(&full)).is_err(),"legacy outbound copy retains its local records instead of opting into deduplication");
}

#[test]
fn new_synthesis_checks_large_local_context_after_outbound_compaction() {
    let (run, base) = long_records_fixture();
    let list = (0..64).map(|index| {
        let mut step = base[0].clone();
        let quote = "中文证据😀".repeat(1000);
        step["id"] = json!(format!("large-read-{index}"));
        step["sourceModelRunId"] = json!(format!("large-model-{index}"));
        step["context"]["items"][0]["reference"] = json!(format!("LARGE-{index}"));
        step["context"]["items"][0]["quote"] = json!(quote);
        step["coverage"]["providedReferences"] = json!([format!("LARGE-{index}")]);
        step["coverage"]["plannedCharacters"] = json!(quote.chars().count());
        step["coverage"]["sentCharacters"] = json!(quote.chars().count());
        step
    }).collect::<Vec<_>>();
    let before = list.clone();
    let (prompt,context) = synthesis_request(&run,&list).unwrap();
    assert!(context.to_string().len()>1024*1024);
    let (outbound,receipt) = research_agent::preview_prompt(&prompt,Some(&context)).unwrap();
    assert!(rendered_evidence(&outbound).to_string().len()<1024*1024);
    assert!(receipt["readingBudget"]["omittedCharacters"].as_u64().unwrap()>0);
    assert_eq!(context["partialCoverage"],true);
    assert_eq!(list,before);
    let mut legacy = context.clone();
    legacy.as_object_mut().unwrap().remove("readingRecordBudget");
    assert!(research_agent::preview_prompt(&prompt,Some(&legacy)).unwrap_err().contains("论文上下文超过 1MB"));
}

#[test]
fn candidate_budget_keeps_local_captions_and_reports_actual_omissions_even_after_formula_rebuild() {
    let (mut run, list) = long_records_fixture();
    run["figures"] = json!((0..3).map(|index|candidate(&format!("budget-figure-{index}"),"budget-paper")).collect::<Vec<_>>());
    let (plan, mut items) = figure_recommendation_plan(&run);
    let formula = "$$y=x^2$$";
    let quote = format!("{} {formula}","Surrounding scientific prose. ".repeat(100));
    items.push(json!({"reference":"FORMULA-READ","paperId":"budget-paper","quote":quote,"formulas":[formula]}));
    let records = vec![json!({"modelReadingRecord":"Saved synthesis input.","recordOmittedCharacters":0})];
    let (prompt, mut context) = synthesis_budget_request(&run,&list,&records,&items,&plan,1,100).unwrap();
    context["maxCharacters"] = json!(text(&items[0],"quote").chars().count()+formula.chars().count());
    let original = context.clone();
    let (outbound,receipt) = research_agent::preview_prompt(&prompt,Some(&context)).unwrap();
    let evidence = rendered_evidence(&outbound);
    assert_eq!(context,original);
    assert_eq!(context["items"],json!(items));
    assert_eq!(context["figureRecommendationPlanBeforeBudget"],plan);
    assert_eq!(context["figureRecommendationPlan"]["omitted"].as_array().unwrap().len(),2);
    assert_eq!(context["figureRecommendationPlan"]["omitted"][0]["reason"],"synthesis-send-budget");
    assert_eq!(receipt["readingBudget"]["candidateOmittedCount"],2);
    assert_eq!(receipt["readingBudget"]["omittedPassages"],3);
    assert_eq!(receipt["readingBudget"]["omittedCharacters"].as_u64().unwrap(),(text(&items[1],"quote").chars().count()+text(&items[2],"quote").chars().count()+quote.chars().count()) as u64);
    assert_eq!(receipt["readingBudget"]["omittedReferences"],json!(["JC-FIG-2","JC-FIG-3"]));
    assert_eq!(evidence["formulaTexts"][0]["equationQuote"],formula);
    for index in [1,2] {
        assert!(evidence["items"][index].get("quote").is_none());
        assert_eq!(evidence["items"][index]["quoteOmittedForBudget"],true);
        assert_eq!(evidence["items"][index]["reference"],items[index]["reference"]);
    }
    let mut synthesis = json!({"id":"synthesis","kind":"synthesis","state":"completed","context":context});
    synthesis["coverage"] = step_coverage(&synthesis,&receipt);
    let list = vec![synthesis];
    let valid = report_answer(json!([recommendation("budget-figure-0","budget-paper",&json!("JC-FIG-1"))]));
    assert!(parse_report(&valid.to_string(),&run,&list).is_ok());
    let invalid = report_answer(json!([recommendation("budget-figure-1","budget-paper",&json!("JC-FIG-2"))]));
    assert!(parse_report(&invalid.to_string(),&run,&list).is_err());
    let report = parse_report(&valid.to_string(),&run,&list).unwrap();
    assert!(report["figureRecommendationCoverage"]["gaps"].as_array().unwrap().iter().any(|gap|gap["reason"]=="synthesis-send-budget"));
}

#[test]
#[ignore = "requires permitted local long-record fixture through RWB_JOURNAL_BUDGET_FIXTURE"]
fn actual_permitted_long_records_pass_both_outbound_budgets_and_keep_original_fixture() {
    let path = PathBuf::from(std::env::var("RWB_JOURNAL_BUDGET_FIXTURE").expect("RWB_JOURNAL_BUDGET_FIXTURE is required"));
    let before = fs::read(&path).unwrap();
    let fixture: Value = serde_json::from_slice(&before).unwrap();
    let list = fixture["steps"].as_array().unwrap();
    assert_eq!(list.iter().filter(|step|step["kind"]=="read"&&step["state"]=="completed").count(),24);
    let (prompt,context) = synthesis_request(&fixture["run"],list).unwrap();
    let (_,receipt) = research_agent::preview_prompt(&prompt,Some(&context)).unwrap();
    assert_eq!(context["readingRecordBudget"]["storedCharacters"],63984);
    assert!(context["readingRecordBudget"]["sentCharacters"].as_u64().unwrap()<63984);
    assert_eq!(context["readingRecords"].as_array().unwrap().len(),24);
    assert!(receipt["readingBudget"]["serializedCharacters"].as_u64().unwrap() <= receipt["readingBudget"]["serializedLimitCharacters"].as_u64().unwrap());
    assert!(receipt["readingBudget"]["promptCharacters"].as_u64().unwrap() <= receipt["readingBudget"]["promptLimitCharacters"].as_u64().unwrap());
    crate::model_runs::evidence_receipt(&receipt).unwrap();
    assert_eq!(fs::read(&path).unwrap(),before);
    println!("{}",json!({"fixtureSha256":hash(&before),"readingRecordBudget":context["readingRecordBudget"],"readingBudget":receipt["readingBudget"],"sourcePreserved":true,"inferenceStarted":false}));
}

#[test]
fn figure_recommendations_require_exact_candidate_identity_actual_caption_receipt_and_sources() {
    let (run, list, answer) = parsing_fixture();
    let report = parse_report(&answer.to_string(), &run, &list).unwrap();
    assert_eq!(
        report["figureRecommendations"][0]["basis"],
        "caption-and-sent-text"
    );
    assert_eq!(report["figureRecommendations"][0]["pixelsSent"], false);
    assert_eq!(
        report["figureRecommendationCoverage"]["recommendedCandidates"],
        1
    );
    assert_eq!(report["figureRecommendationCoverage"]["partial"], false);
    for (field, value) in [
        ("candidateId", json!("unknown")),
        ("paperId", json!("other-paper")),
        ("attachmentKey", json!("OTHER001")),
        ("reason", json!("")),
        ("usage", json!(1)),
        ("sectionIds", json!(["invented"])),
        ("sectionIds", json!(["results", "results"])),
        ("sourceReferences", json!(["not-sent"])),
    ] {
        let mut invalid = answer.clone();
        invalid["figureRecommendations"][0][field] = value;
        assert!(
            parse_report(&invalid.to_string(), &run, &list).is_err(),
            "accepted invalid {field}"
        );
    }
    let mut duplicate = answer.clone();
    duplicate["figureRecommendations"]
        .as_array_mut()
        .unwrap()
        .push(answer["figureRecommendations"][0].clone());
    assert!(parse_report(&duplicate.to_string(), &run, &list).is_err());
    for key in [
        "providedReferences",
        "omittedReferences",
        "omittedPassageReferences",
    ] {
        let mut missing = list.clone();
        missing[0]["coverage"][key] = if key == "providedReferences" {
            json!([])
        } else {
            json!(["JC-FIG-1"])
        };
        assert!(
            parse_report(&answer.to_string(), &run, &missing).is_err(),
            "accepted omitted caption {key}"
        );
    }
    let mut other = list.clone();
    other.push(json!({"kind":"read","state":"completed","paperId":"other-paper","coverage":{"providedReferences":["OTHER-READ"]}}));
    let mut cross = answer.clone();
    cross["figureRecommendations"][0]["sourceReferences"]
        .as_array_mut()
        .unwrap()
        .push(json!("OTHER-READ"));
    assert!(parse_report(&cross.to_string(), &run, &other).is_err());
    let mut unknown = list.clone();
    unknown[0]["coverage"]["receiptKnown"] = json!(false);
    assert!(parse_report(&answer.to_string(), &run, &unknown).is_err());
}

#[test]
fn figure_recommendation_input_is_bounded_and_unassessed_captions_keep_visible_gaps() {
    let mut figures = (0..100)
        .map(|index| {
            let mut item = candidate(&format!("figure-{index}"), "paper");
            item["caption"] = json!("连续图注😀".repeat(500));
            item["assetRef"] = json!({"manifest":"private-large-inventory".repeat(10000)});
            item
        })
        .collect::<Vec<_>>();
    figures[0]["caption"] = json!("");
    let run = json!({"figures":figures});
    let (plan, items) = figure_recommendation_plan(&run);
    assert!(plan["inputCharacters"].as_u64().unwrap() <= MAX_RECOMMENDATION_CHARACTERS as u64);
    assert!(items.len() <= MAX_RECOMMENDATION_CANDIDATES);
    assert!(!plan.to_string().contains("private-large-inventory"));
    assert!(items
        .iter()
        .all(|item| text(item, "quote").chars().count() <= MAX_CAPTION_CHARACTERS));
    assert_eq!(plan["omitted"][0]["reason"], "missing-caption");
    assert_eq!(plan["candidates"][0]["captionTruncated"], true);
    let list = vec![
        json!({"kind":"synthesis","state":"completed","context":{"figureRecommendationPlan":plan,"items":items},"coverage":{"providedReferences":[],"omittedReferences":[]}}),
    ];
    let report = parse_report(&report_answer(json!([])).to_string(), &run, &list).unwrap();
    assert_eq!(report["figureRecommendations"], json!([]));
    assert_eq!(
        report["figureRecommendationCoverage"]["gaps"]
            .as_array()
            .unwrap()
            .len(),
        100
    );
    assert!(report["figureRecommendationCoverage"]["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|gap| gap["reason"] == "caption-not-sent"));
    assert_eq!(report["figureRecommendationCoverage"]["partial"], true);
}

#[test]
fn legacy_synthesis_without_recommendation_plan_keeps_its_original_report_shape() {
    let (run, mut list, mut answer) = parsing_fixture();
    list[0]["context"]
        .as_object_mut()
        .unwrap()
        .remove("figureRecommendationPlan");
    answer
        .as_object_mut()
        .unwrap()
        .remove("figureRecommendations");
    let report = parse_report(&answer.to_string(), &run, &list).unwrap();
    assert!(report.get("figureRecommendations").is_none());
    assert!(report.get("figureRecommendationCoverage").is_none());
    assert_eq!(report["sections"].as_array().unwrap().len(), 9);
    let reads = vec![
        json!({"kind":"read","state":"completed","resultText":"Original saved reading","context":{"items":[]},"coverage":{"providedReferences":[]}}),
    ];
    let (old_prompt, old_context) = synthesis_request(&run, &reads).unwrap();
    assert!(old_prompt.contains("只有 sections 字段"));
    assert!(!old_prompt.contains("figureRecommendations"));
    assert!(old_context.get("figureRecommendationPlan").is_none());
    let mut upgraded = run.clone();
    upgraded["figureRecommendationFormatVersion"] = json!(1);
    let (new_prompt, new_context) = synthesis_request(&upgraded, &reads).unwrap();
    assert!(new_prompt.contains("figureRecommendations"));
    assert_eq!(
        new_context["figureRecommendationPlan"]["totalCandidates"],
        1
    );
    let mut after_crop = run.clone();
    after_crop["figures"]
        .as_array_mut()
        .unwrap()
        .push(candidate("later-crop", "synthetic-paper"));
    let (_, new_list, answer) = parsing_fixture();
    assert_eq!(
        parse_report(&answer.to_string(), &after_crop, &new_list).unwrap(),
        parse_report(&answer.to_string(), &run, &new_list).unwrap(),
        "later crop keeps the original recommendation coverage"
    );
}

fn ordinary_rows(db: &Connection) -> BTreeMap<String, Vec<String>> {
    let names=db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '%fts%' ORDER BY name").unwrap().query_map([],|row|row.get::<_,String>(0)).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
    names
        .into_iter()
        .map(|name| {
            let mut query = db
                .prepare(&format!("SELECT * FROM \"{}\"", name.replace('"', "\"\"")))
                .unwrap();
            let columns = query
                .column_names()
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>();
            let mut rows = query
                .query_map([], |row| {
                    Ok(columns
                        .iter()
                        .enumerate()
                        .filter(|(_, column)| {
                            name != "note_projections" || column.as_str() != "updated_at"
                        })
                        .map(|(index, column)| {
                            (
                                column.clone(),
                                format!("{:?}", row.get::<_, SqlValue>(index).unwrap()),
                            )
                        })
                        .collect::<BTreeMap<_, _>>())
                })
                .unwrap()
                .map(|row| serde_json::to_string(&row.unwrap()).unwrap())
                .collect::<Vec<_>>();
            rows.sort();
            (name, rows)
        })
        .collect()
}
fn assert_old_rows(core: &Core, before: &BTreeMap<String, Vec<String>>) {
    let after = ordinary_rows(&core.db.lock().unwrap());
    for (table, rows) in before {
        for row in rows {
            assert!(
                after[table].contains(row),
                "changed old row in {table}: {row}"
            );
        }
    }
}
fn inventory(root: &Path) -> BTreeMap<String, Option<String>> {
    fn visit(root: &Path, current: &Path, items: &mut BTreeMap<String, Option<String>>) {
        crate::managed_files::reject_reparse(current).unwrap();
        let key = current
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if current.is_dir() {
            items.insert(key, None);
            for entry in fs::read_dir(current).unwrap() {
                visit(root, &entry.unwrap().path(), items);
            }
        } else {
            items.insert(key, Some(hash(&fs::read(current).unwrap())));
        }
    }
    let mut result = BTreeMap::new();
    visit(root, root, &mut result);
    result
}
fn original_vault_inventory(root: &Path) -> BTreeMap<String, Option<String>> {
    let mut result = inventory(root);
    if result.contains_key(".managed-staging") {
        assert_eq!(result[".managed-staging"], None);
        assert!(
            !result
                .keys()
                .any(|path| path.starts_with(".managed-staging/")),
            "managed staging must be empty"
        );
        result.remove(".managed-staging");
    }
    result
}
fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target.join(entry.file_name()));
        } else {
            fs::copy(entry.path(), target.join(entry.file_name())).unwrap();
        }
    }
}

fn save_synthetic_recommendation(core: &Core, before: &BTreeMap<String, Vec<String>>) -> Value {
    let workspace = crate::workspace_id(&core.root);
    let metadata = json!({"id":"recommendation-owned-paper","key":"RECOMMEN","title":"Owned synthetic recommendation","abstract":"Synthetic calibration and independent validation source."});
    core.db.lock().unwrap().execute("INSERT INTO papers(id,title,normalized_title,metadata,cached_at) VALUES('recommendation-owned-paper','Owned synthetic recommendation','ownedsyntheticrecommendation',?1,?2)",params![metadata.to_string(),now()]).unwrap();
    let prepared=core.call("journal-club.prepare",json!({"workspaceId":workspace,"papers":[{"paperId":"recommendation-owned-paper","metadataOnly":true}]})).unwrap()["prepared"].clone();
    assert_old_rows(core, before);
    let started=core.call("journal-club.run.start",json!({"workspaceId":workspace,"id":"recommendation-owned-run","prepared":prepared,"cwd":core.root,"cwdAudit":{"cwd":core.root,"cwdSource":"workspace"},"generation":{"model":"fixture-model"},"generationSelection":{},"configurationSource":"fixture-no-inference","route":{"kind":"agent","agentKind":"codex","adapter":"app-server"}})).unwrap();
    // The new, owned metadata-only candidate is a test fixture. No user figure or original row is edited.
    let mut run = started["run"].clone();
    run.as_object_mut().unwrap().remove("steps");
    run.as_object_mut().unwrap().remove("coverage");
    run["figures"] = json!([candidate(
        "recommendation-owned-figure",
        "recommendation-owned-paper"
    )]);
    core.db
        .lock()
        .unwrap()
        .execute(
            "UPDATE journal_club_runs SET data=?1 WHERE id='recommendation-owned-run'",
            [run.to_string()],
        )
        .unwrap();
    assert_old_rows(core, before);
    for step in started["run"]["steps"].as_array().unwrap() {
        let claim=core.call("journal-club.step.claim",json!({"workspaceId":workspace,"runId":"recommendation-owned-run","stepId":step["id"]})).unwrap();
        assert_old_rows(core, before);
        let request = &claim["request"];
        core.call("model.runs.begin",json!({"workspaceId":workspace,"id":claim["modelRunId"],"origin":request["origin"],"purpose":request["purpose"],"request":{"prompt":request["prompt"],"context":request["context"],"route":request["route"],"cwd":request["cwd"],"cwdAudit":request["cwdAudit"],"generation":{"model":request["model"]},"configurationSource":request["configurationSource"],"conversation":{"mode":"fresh"}}})).unwrap();
        assert_old_rows(core, before);
        let (_, receipt) = research_agent::preview_prompt(text(request,"prompt"),Some(&request["context"])).unwrap();
        let answer = if step["kind"] == "synthesis" {
            report_answer(json!([recommendation(
                "recommendation-owned-figure",
                "recommendation-owned-paper",
                &json!("JC-FIG-1")
            )]))
            .to_string()
        } else {
            "Synthetic saved reading; no actual inference.😀".repeat(1000)
        };
        core.call("model.runs.finish",json!({"workspaceId":workspace,"id":claim["modelRunId"],"expectedRevision":1,"state":"completed","inferenceStarted":false,"result":{"text":answer,"evidenceReceipt":receipt}})).unwrap();
        assert_old_rows(core, before);
        let saved=core.call("journal-club.step.record",json!({"workspaceId":workspace,"runId":"recommendation-owned-run","stepId":step["id"],"modelRunId":claim["modelRunId"]})).unwrap();
        assert_eq!(saved["step"]["state"], "completed", "{saved}");
        assert_old_rows(core, before);
    }
    let saved = core
        .call(
            "journal-club.run.get",
            json!({"workspaceId":workspace,"id":"recommendation-owned-run"}),
        )
        .unwrap()["run"]
        .clone();
    assert_eq!(
        saved["report"]["figureRecommendations"][0]["sourceModelRunId"],
        saved["report"]["sourceModelRunId"]
    );
    assert_eq!(saved["state"],"partial");
    let synthesis = saved["steps"].as_array().unwrap().iter().find(|step|step["kind"]=="synthesis").unwrap();
    let model = core.call("model.runs.get",json!({"workspaceId":workspace,"id":synthesis["sourceModelRunId"]})).unwrap();
    assert_eq!(saved["coverage"]["synthesis"]["readingRecordOmittedCharacters"],model["run"]["result"]["evidenceReceipt"]["readingBudget"]["readingRecordOmittedCharacters"]);
    assert_eq!(saved["coverage"]["partial"],true);
    assert_eq!(saved["report"]["coverage"],saved["coverage"]);
    let read = saved["steps"].as_array().unwrap().iter().find(|step|step["kind"]=="read").unwrap();
    assert_eq!(text(read,"resultText"),"Synthetic saved reading; no actual inference.😀".repeat(1000));
    let read_model = core.call("model.runs.get",json!({"workspaceId":workspace,"id":read["sourceModelRunId"]})).unwrap();
    assert_eq!(read_model["run"]["result"]["text"],read["resultText"]);
    validate_records(&core.db.lock().unwrap()).unwrap();
    saved
}

#[test]
fn every_recommendation_storage_step_keeps_frozen_schema_two_three_four_rows_files_and_reopens() {
    for schema in [2, 3, 4] {
        let temp = tempfile::tempdir().unwrap();
        let original =
            crate::agent_data_compatibility_tests::old_workspace_at_schema(temp.path(), schema);
        let before = ordinary_rows(&original);
        drop(original);
        let notes = inventory(&temp.path().join("vault/notes"));
        let pdf = fs::read(temp.path().join("original.pdf")).unwrap();
        let cache = inventory(&temp.path().join("cache"));
        let core = Core::open(temp.path()).unwrap();
        assert_old_rows(&core, &before);
        let saved = save_synthetic_recommendation(&core, &before);
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        assert_old_rows(&reopened, &before);
        assert_eq!(reopened.call("journal-club.run.get",json!({"workspaceId":crate::workspace_id(temp.path()),"id":"recommendation-owned-run"})).unwrap()["run"],saved);
        assert_eq!(inventory(&temp.path().join("vault/notes")), notes);
        assert_eq!(fs::read(temp.path().join("original.pdf")).unwrap(), pdf);
        assert_eq!(inventory(&temp.path().join("cache")), cache);
    }
}

#[test]
fn restore_validation_rejects_changed_removed_or_misattributed_recommendations() {
    let temp = tempfile::tempdir().unwrap();
    let core = Core::open(temp.path()).unwrap();
    let before = ordinary_rows(&core.db.lock().unwrap());
    let saved = save_synthetic_recommendation(&core, &before);
    for field in [
        "reason",
        "sourceModelRunId",
        "sourceReferences",
        "remove",
        "report",
    ] {
        let mut run = saved.clone();
        run.as_object_mut().unwrap().remove("steps");
        run.as_object_mut().unwrap().remove("coverage");
        if field == "report" {
            run.as_object_mut().unwrap().remove("report");
        } else if field == "remove" {
            run["report"]
                .as_object_mut()
                .unwrap()
                .remove("figureRecommendations");
        } else {
            run["report"]["figureRecommendations"][0][field] = json!("changed");
        }
        core.db
            .lock()
            .unwrap()
            .execute(
                "UPDATE journal_club_runs SET data=?1 WHERE id='recommendation-owned-run'",
                [run.to_string()],
            )
            .unwrap();
        assert!(
            validate_records(&core.db.lock().unwrap()).is_err(),
            "accepted corrupt {field}"
        );
        assert_old_rows(&core, &before);
    }
}

#[test]
#[ignore = "requires accepted production C5 freeze through RWB_C5_FREEZE_DIR"]
fn actual_c5_recommendation_operations_backup_restore_reopen_preserve_every_old_row_and_file() {
    let freeze =
        PathBuf::from(std::env::var("RWB_C5_FREEZE_DIR").expect("RWB_C5_FREEZE_DIR is required"));
    let manifest: Value =
        serde_json::from_slice(&fs::read(freeze.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["status"], "passed");
    assert_eq!(manifest["sourceSchema"], 5);
    let source_inventory = inventory(&freeze);
    let source = freeze.join("source-backup");
    let old = Connection::open_with_flags(
        source.join("workbench.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        old.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        5
    );
    let before = ordinary_rows(&old);
    drop(old);
    let temp = tempfile::tempdir().unwrap();
    fs::copy(
        source.join("workbench.sqlite"),
        temp.path().join("workbench.sqlite"),
    )
    .unwrap();
    copy_tree(&source.join("managed"), &temp.path().join("vault"));
    copy_tree(&source.join("notes"), &temp.path().join("vault/notes"));
    let managed_before = original_vault_inventory(&temp.path().join("vault"));
    let core = Core::open(temp.path()).unwrap();
    assert_old_rows(&core, &before);
    let saved = save_synthetic_recommendation(&core, &before);
    let backup = core.call("backup", json!({})).unwrap();
    assert_old_rows(&core, &before);
    let backup_path = PathBuf::from(text(&backup, "path"));
    let backup_inventory = inventory(&backup_path);
    let target = tempfile::tempdir().unwrap();
    let target_paths = CorePaths::defaults(target.path());
    fs::write(target.path().join(".research-workbench.json"),json!({"schemaVersion":1,"id":crate::workspace_id(temp.path()),"name":"Independent recommendation restore","paths":target_paths}).to_string()).unwrap();
    let restored = Core::open(target.path()).unwrap();
    let copied = restored.paths.backups_dir.join("owned-source");
    copy_tree(&backup_path, &copied);
    restored
        .call("backup.restore", json!({"path":copied,"confirmed":true}))
        .unwrap();
    assert_old_rows(&restored, &before);
    assert_eq!(restored.call("journal-club.run.get",json!({"workspaceId":crate::workspace_id(target.path()),"id":"recommendation-owned-run"})).unwrap()["run"],saved);
    assert_eq!(
        original_vault_inventory(&restored.paths.vault_dir),
        managed_before
    );
    assert_eq!(inventory(&backup_path), backup_inventory);
    drop(restored);
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_old_rows(&reopened, &before);
    assert_eq!(reopened.call("journal-club.run.get",json!({"workspaceId":crate::workspace_id(temp.path()),"id":"recommendation-owned-run"})).unwrap()["run"],saved);
    assert_eq!(
        original_vault_inventory(&reopened.paths.vault_dir),
        managed_before
    );
    assert_eq!(inventory(&freeze), source_inventory);
}
