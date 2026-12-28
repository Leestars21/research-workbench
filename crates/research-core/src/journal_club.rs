//! Persistent multi-paper reading plans. Inference remains owned by ModelRunner.
use crate::{err, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::HashSet;

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS journal_club_runs(id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,request_fingerprint TEXT NOT NULL,revision INTEGER NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS journal_club_runs_workspace ON journal_club_runs(workspace_id,updated_at,id);
CREATE TABLE IF NOT EXISTS journal_club_steps(run_id TEXT NOT NULL REFERENCES journal_club_runs(id),id TEXT NOT NULL,ordinal INTEGER NOT NULL,model_run_id TEXT NOT NULL UNIQUE,state TEXT NOT NULL,revision INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(run_id,id),UNIQUE(run_id,ordinal));
"#;
const MAX_RECORD: usize = 5 * 1024 * 1024;
const MAX_PLAN: usize = 16 * 1024 * 1024;
const MAX_GROUPS: usize = 64;
const MAX_RECOMMENDATION_CANDIDATES: usize = 32;
const MAX_RECOMMENDATION_CHARACTERS: usize = 16000;
const MAX_CAPTION_CHARACTERS: usize = 800;

#[cfg(test)]
#[path = "journal_club_recommendation_tests.rs"]
mod recommendation_tests;
pub(crate) const SECTION_IDS: [&str; 9] = [
    "background",
    "problem",
    "objective",
    "theory",
    "methods",
    "results",
    "novelty",
    "limitations",
    "future",
];
const TITLES: [&str; 9] = [
    "研究背景",
    "研究问题",
    "研究目标",
    "理论模型",
    "实验方法",
    "关键结果",
    "创新点",
    "局限性",
    "后续研究计划",
];

pub(crate) fn schema_complete(db: &Connection) -> CoreResult<bool> {
    for (table, columns) in [
        (
            "journal_club_runs",
            vec![
                "id",
                "workspace_id",
                "request_fingerprint",
                "revision",
                "state",
                "data",
                "created_at",
                "updated_at",
            ],
        ),
        (
            "journal_club_steps",
            vec![
                "run_id",
                "id",
                "ordinal",
                "model_run_id",
                "state",
                "revision",
                "data",
            ],
        ),
    ] {
        for column in columns {
            if !crate::has_column(db, table, column)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
pub(crate) fn validate_records(db: &Connection) -> CoreResult<()> {
    let mut query = db
        .prepare("SELECT id FROM journal_club_runs ORDER BY id")
        .map_err(|e| err("恢复组会记录核验", e))?;
    let ids = query
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| err("恢复组会记录核验", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err("恢复组会记录核验", e))?;
    for id in ids {
        let run = load_run(db, &id)?;
        let saved_steps = steps(db, &id)?;
        if let Some(history)=run.get("reportAdoptions") {
            let history=history.as_array().filter(|items|!items.is_empty()&&items.len()<=100).ok_or("恢复组会修订历史无效。")?;
            if history.last()!=Some(&run["reviewedReport"]) {return Err("恢复组会当前修订与历史不一致。".into());}
            for report in history {
                let raw:String=db.query_row("SELECT data FROM model_runs WHERE id=?1",[text(report,"sourceModelRunId")],|row|row.get(0)).map_err(|e|err("恢复组会修订来源",e))?;
                let model:Value=serde_json::from_str(&raw).map_err(|e|err("恢复组会修订档案",e))?;
                let artifact=model["result"]["artifacts"].as_array().into_iter().flatten().find(|artifact|artifact["fingerprint"]==report["artifactFingerprint"]&&artifact["kind"]=="journal-club").ok_or("恢复组会修订缺少实际候选。")?;
                crate::business_tools::validate_artifact(artifact,&model)?;
                crate::business_tools::validate_research_data(artifact,&model)?;
                let ordered=SECTION_IDS.iter().map(|id|artifact["data"]["sections"].as_array().unwrap().iter().find(|section|section["id"]==*id).unwrap().clone()).collect::<Vec<_>>();
                if model["state"]!="completed"||model["workspaceId"]!=run["workspaceId"]||model["origin"]["module"]!="journal-club"||model["origin"]["objectId"]!=run["id"]||model["origin"]["projectId"]!=run["request"]["projectId"]||artifact["kind"]!="journal-club"||artifact["data"]["content"]!=report["text"]||artifact["data"]["title"]!=report["title"]||report["sections"]!=json!(ordered)||report["coverage"]!=coverage(&run,&saved_steps)||report["originalReportFingerprint"]!=crate::model_runs::fingerprint(&run["report"]) {return Err("恢复组会修订正文、来源或原报告不一致。".into());}
            }
        }else if !run["reviewedReport"].is_null(){return Err("恢复组会修订缺少历史。".into());}
        for step in &saved_steps {
            let raw: Option<String> = db
                .query_row(
                    "SELECT data FROM model_runs WHERE id=?1",
                    [text(&step, "modelRunId")],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| err("恢复组会子任务核验", e))?;
            if let Some(raw) = raw {
                let model: Value =
                    serde_json::from_str(&raw).map_err(|e| err("恢复组会子任务损坏", e))?;
                if !model_matches(&run, &step, &model) {
                    return Err("恢复组会子任务身份不一致，当前数据未修改。".into());
                }
                if matches!(text(&step, "state"), "completed" | "failed")
                    && step["sourceModelRunId"] != model["id"]
                {
                    return Err("恢复组会结束回执身份不一致，当前数据未修改。".into());
                }
                if step["sourceModelRunId"].is_string()
                    && (step["resultFingerprint"] != fingerprint(&model["result"])
                        || step["resultText"] != model["result"]["text"]
                        || step["evidenceReceipt"] != model["result"]["evidenceReceipt"])
                {
                    return Err("恢复组会结束内容与原模型档案不一致，当前数据未修改。".into());
                }
            } else if matches!(text(&step, "state"), "completed" | "failed") {
                return Err("恢复组会步骤缺少原模型档案，当前数据未修改。".into());
            }
        }
        if run["report"].get("figureRecommendations").is_some()
            || saved_steps.iter().any(|step| {
                step["kind"] == "synthesis"
                    && step["state"] == "completed"
                    && step["context"]["figureRecommendationPlan"].is_object()
            })
        {
            if !run["report"].is_object() {
                return Err("恢复图片推荐缺少已保存报告，当前数据未修改。".into());
            }
            let synthesis = saved_steps
                .iter()
                .find(|step| step["kind"] == "synthesis" && step["state"] == "completed")
                .ok_or("恢复图片推荐缺少原综合终态。")?;
            if synthesis["context"]["figureRecommendationPlan"].is_null()
                || run["report"]["sourceModelRunId"] != synthesis["sourceModelRunId"]
            {
                return Err("恢复图片推荐缺少原发送计划或模型身份，当前数据未修改。".into());
            }
            let mut expected = parse_report(text(synthesis, "resultText"), &run, &saved_steps)?;
            for recommendation in expected["figureRecommendations"]
                .as_array_mut()
                .ok_or("恢复图片推荐结构损坏。")?
            {
                recommendation["sourceModelRunId"] = synthesis["sourceModelRunId"].clone();
            }
            if run["report"]["figureRecommendations"] != expected["figureRecommendations"]
                || run["report"]["figureRecommendationCoverage"]
                    != expected["figureRecommendationCoverage"]
            {
                return Err(
                    "恢复图片推荐与原模型回答、实际来源回执不一致，当前数据未修改。".into(),
                );
            }
        }
    }
    let orphan:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM journal_club_steps step LEFT JOIN journal_club_runs run ON run.id=step.run_id WHERE run.id IS NULL)",[],|row|row.get(0)).map_err(|e|err("恢复组会步骤归属核验",e))?;
    if orphan {
        return Err("恢复组会步骤缺少原运行，当前数据未修改。".into());
    }
    Ok(())
}
fn required<'a>(args: &'a Value, key: &str) -> CoreResult<&'a str> {
    let value = text(args, key);
    if !crate::reading::valid_id(value) {
        return Err(format!("组会汇报 {key} 标识无效。"));
    }
    Ok(value)
}
fn size(value: &Value, limit: usize) -> CoreResult<()> {
    if value.to_string().len() > limit {
        return Err("组会资料超过保存上限，请减少文献或分开汇报；原记录未覆盖。".into());
    }
    Ok(())
}
fn stable(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| {
                    ![
                        "checkedAt",
                        "verifiedAt",
                        "preparedAt",
                        "indexedAt",
                        "listingCachedAt",
                    ]
                    .contains(&key.as_str())
                })
                .map(|(key, value)| (key.clone(), stable(value)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(stable).collect()),
        _ => value.clone(),
    }
}
fn fingerprint(value: &Value) -> String {
    crate::model_runs::fingerprint(&stable(value))
}
fn model_matches(run: &Value, step: &Value, model: &Value) -> bool {
    model["id"] == step["modelRunId"]
        && model["workspaceId"] == run["workspaceId"]
        && model["origin"]["module"] == "journal-club"
        && model["origin"]["objectId"] == run["id"]
        && model["origin"]["projectId"] == run["request"]["projectId"]
        && model["origin"]["cwd"] == run["cwd"]
        && model["purpose"] == step["purpose"]
        && model["request"]["cwd"] == run["cwd"]
        && model["request"]["route"] == run["route"]
        && model["request"]["generation"] == run["generation"]
        && model["request"]["configurationSource"] == run["configurationSource"]
        && model["request"]["prompt"] == step["prompt"]
        && stable(&model["request"]["context"]) == stable(&step["context"])
}
pub(crate) fn load_run(db: &Connection, id: &str) -> CoreResult<Value> {
    let raw:Option<(String,String,i64,String,String)>=db.query_row("SELECT data,workspace_id,revision,state,request_fingerprint FROM journal_club_runs WHERE id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(|e|err("组会记录读取",e))?;
    let (raw, workspace, revision, state, request) = raw.ok_or("没有找到组会汇报记录。")?;
    let run: Value = serde_json::from_str(&raw).map_err(|e| err("组会记录损坏，原件保留", e))?;
    if run["formatVersion"] != 1
        || run["id"] != id
        || run["workspaceId"] != workspace
        || run["revision"] != revision
        || run["state"] != state
        || run["requestFingerprint"] != request
        || revision < 1
        || !matches!(
            state.as_str(),
            "prepared" | "running" | "completed" | "partial" | "cancelled" | "needs-attention"
        )
    {
        return Err("组会记录版本或身份不一致，原记录已保留。".into());
    }
    Ok(run)
}
fn store_run(db: &Connection, run: &Value) -> CoreResult<()> {
    let mut saved = run.clone();
    let object = saved.as_object_mut().ok_or("组会记录必须为对象。")?;
    for key in ["steps", "active", "executionState", "reportPersistence", "sourceChanges"] {
        object.remove(key);
    }
    if let Some(budget) = saved.get_mut("recoveryBudget").and_then(Value::as_object_mut) {
        for key in ["preparedInputCharacters", "reservedAttempts", "actualTokens", "cost"] {
            budget.remove(key);
        }
    }
    size(&saved, MAX_RECORD)?;
    db.execute("INSERT INTO journal_club_runs(id,workspace_id,request_fingerprint,revision,state,data,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,state=excluded.state,data=excluded.data,updated_at=excluded.updated_at",params![text(&saved,"id"),text(&saved,"workspaceId"),text(&saved,"requestFingerprint"),saved["revision"].as_i64(),text(&saved,"state"),saved.to_string(),text(&saved,"createdAt"),text(&saved,"updatedAt")]).map_err(|e|err("组会记录保存",e))?;
    Ok(())
}
fn steps(db: &Connection, run_id: &str) -> CoreResult<Vec<Value>> {
    let mut q=db.prepare("SELECT data,id,model_run_id,state,revision,ordinal FROM journal_club_steps WHERE run_id=?1 ORDER BY ordinal").map_err(|e|err("组会步骤读取",e))?;
    let rows = q
        .query_map([run_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .map_err(|e| err("组会步骤读取", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err("组会步骤读取", e))?;
    rows.into_iter()
        .map(|(raw, id, model, state, revision, ordinal)| {
            let step: Value = serde_json::from_str(&raw).map_err(|e| err("组会步骤损坏", e))?;
            if step["id"] != id
                || step["runId"] != run_id
                || step["modelRunId"] != model
                || step["state"] != state
                || step["revision"] != revision
                || step["ordinal"] != ordinal
                || revision < 1
                || ordinal < 0
                || !matches!(
                    state.as_str(),
                    "ready" | "claimed" | "completed" | "failed" | "cancelled"
                )
                || !matches!(text(&step, "kind"), "read" | "synthesis")
            {
                return Err("组会步骤身份不一致，原记录已保留。".into());
            }
            Ok(step)
        })
        .collect()
}
fn store_step(db: &Connection, step: &Value) -> CoreResult<()> {
    let mut saved = step.clone();
    let object = saved.as_object_mut().ok_or("组会步骤必须为对象。")?;
    for key in ["active", "activityUnknown", "unconfirmedToolCalls", "checkpoint", "nextAction"] {
        object.remove(key);
    }
    size(&saved, MAX_RECORD)?;
    db.execute("INSERT INTO journal_club_steps(run_id,id,ordinal,model_run_id,state,revision,data) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(run_id,id) DO UPDATE SET model_run_id=excluded.model_run_id,state=excluded.state,revision=excluded.revision,data=excluded.data",params![text(&saved,"runId"),text(&saved,"id"),saved["ordinal"].as_i64(),text(&saved,"modelRunId"),text(&saved,"state"),saved["revision"].as_i64(),saved.to_string()]).map_err(|e|err("组会步骤保存",e))?;
    Ok(())
}
fn bump(run: &mut Value) {
    run["revision"] = json!(run["revision"].as_u64().unwrap_or(0) + 1);
    run["updatedAt"] = json!(now());
}
fn deck_crop_matches(left: &Value, right: &Value) -> bool {
    if left.is_null() && right.is_null() { return true; }
    let (Some(left), Some(right)) = (left.as_object(), right.as_object()) else { return false; };
    left.len() == right.len() && left.iter().all(|(key, value)| {
        let Some(other) = right.get(key) else { return false; };
        match key.as_str() {
            "pdfRect" | "pageBox" => {
                let (Some(a), Some(b)) = (value.as_array(), other.as_array()) else { return false; };
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.as_f64().is_some_and(|number| number.is_finite() && b.as_f64() == Some(number)))
            },
            "renderScale" | "rotation" => value.as_f64().is_some_and(|number| number.is_finite() && other.as_f64() == Some(number)),
            _ => value == other,
        }
    })
}

fn input_fingerprint(run: &Value, step: &Value) -> String {
    fingerprint(&json!({"prompt":step["prompt"],"context":stable(&step["context"]),"route":run["route"],"generation":run["generation"],"cwd":run["cwd"],"configurationSource":run["configurationSource"]}))
}
fn unconfirmed_tools(model: &Value) -> CoreResult<usize> {
    crate::business_tools::validate_reconciliations(model)?;
    Ok(model["toolClaims"].as_array().into_iter().flatten().filter(|claim| {
        !["toolTrace", "toolReconciliations"].into_iter().any(|key| {
            model[key].as_array().into_iter().flatten().any(|receipt| receipt["callId"] == claim["callId"])
        })
    }).count())
}
fn reserve_input(run:&mut Value,step:&Value)->CoreResult<()> {
    if !run["recoveryBudget"].is_object() {return Ok(());}
    let (serialized,_)=research_agent::preview_prompt(text(step,"prompt"),Some(&step["context"]))?;
    let characters=serialized.chars().count();
    let budget=&mut run["recoveryBudget"];
    let mut reservations=budget["reservations"].as_array().cloned().unwrap_or_default();
    let prepared=reservations.iter().map(|item|item["preparedInputCharacters"].as_u64().unwrap_or(0)).sum::<u64>();
    if characters>88000||reservations.len() as u64>=budget["maxAttempts"].as_u64().unwrap_or(0)||prepared+characters as u64>budget["maxPreparedInputCharacters"].as_u64().unwrap_or(0) {
        return Err("组会已达到本地登记尝试或准备输入预算，保留已完成步骤；本次没有启动新模型尝试。".into());
    }
    reservations.push(json!({"modelRunId":step["modelRunId"],"preparedInputCharacters":characters,"inputFingerprint":crate::model_runs::fingerprint(&json!(serialized)),"reservedAt":now()}));
    budget["reservations"]=json!(reservations);Ok(())
}
fn check_recovery_capacity(run:&Value)->CoreResult<()> {
    let budget=&run["recoveryBudget"];
    if budget.is_object()&&budget["reservations"].as_array().map(Vec::len).unwrap_or(0) as u64>=budget["maxAttempts"].as_u64().unwrap_or(0) {
        return Err("组会已达到本地登记尝试预算，已完成步骤和原成果保留；未创建新尝试。".into());
    }
    Ok(())
}
fn check_revisions(args: &Value, run: &Value, step: Option<&Value>) -> CoreResult<()> {
    if args.get("expectedRevision").is_some_and(|value| value != &run["revision"])
        || step.is_some_and(|step| args.get("expectedStepRevision").is_some_and(|value| value != &step["revision"])) {
        return Err("组会或步骤版本已变化，请重新读取；原成果保留。".into());
    }
    Ok(())
}
fn reset_step(run: &Value, step: &mut Value, reason: &str) -> CoreResult<()> {
    let history = json!({"modelRunId":step["modelRunId"],"state":step["state"],"resultFingerprint":step["resultFingerprint"],"error":step["error"],"inputFingerprint":input_fingerprint(run,step),"reason":reason,"resultKnown":step["sourceModelRunId"].is_string(),"recordedAt":now()});
    let attempts=step["attempts"].as_array_mut().ok_or("步骤尝试记录损坏。")?;
    if attempts.len() >= 100 { return Err("本步骤已达到保存的尝试上限，原记录保留。".into()); }
    attempts.push(history);
    let attempt=step["attempt"].as_u64().unwrap_or(1)+1;
    step["attempt"]=json!(attempt);
    step["modelRunId"]=json!(format!("{}-{}-a{attempt}",text(run,"id"),text(step,"id")));
    step["state"]=json!("ready");
    step["revision"]=json!(step["revision"].as_u64().unwrap_or(0)+1);
    step["coverage"]=json!({"paperId":step["paperId"],"plannedCharacters":step["coverage"]["plannedCharacters"],"sentCharacters":null,"omittedCharacters":null,"receiptKnown":false,"complete":false});
    for key in ["sourceModelRunId","resultFingerprint","resultText","evidenceReceipt","error"] { step[key]=Value::Null; }
    Ok(())
}

fn save_update(db: &mut Connection, run: &Value, step: &Value) -> CoreResult<()> {
    save_updates(db,run,std::slice::from_ref(step))
}
fn save_updates(db: &mut Connection, run: &Value, updates: &[Value]) -> CoreResult<()> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| err("组会更新事务", e))?;
    let current = load_run(&tx, text(run, "id"))?;
    if current["revision"].as_u64().map(|revision| revision + 1) != run["revision"].as_u64() {
        return Err("组会记录已更新，请重读后继续；新选择和原结果保留。".into());
    }
    let current_steps=steps(&tx,text(run,"id"))?;
    for step in updates {
    let current_step=current_steps.iter().find(|old|old["id"]==step["id"]).ok_or("组会步骤丢失。")?;
    if current_step["revision"]
        .as_u64()
        .map(|revision| revision + 1)
        != step["revision"].as_u64()
    {
        return Err("组会步骤已更新，请重读后继续。".into());
    }
    store_step(&tx, step)?;
    }
    store_run(&tx, run)?;
    tx.commit().map_err(|e| err("组会更新保存", e))?;
    Ok(())
}

fn skill_instructions(skill: &Value) -> String {
    let mut instructions = text(skill, "instructions").to_owned();
    for file in skill["files"].as_array().into_iter().flatten() {
        instructions.push_str(&format!(
            "\n\n组会 Skill 配套资料：{}\n{}",
            text(file, "path"),
            text(file, "text")
        ));
    }
    instructions
}

fn split_part(part: &Value, max_chars: usize) -> Vec<Value> {
    let characters = text(part, "text").chars().collect::<Vec<_>>();
    let mut start = 0;
    let mut output = Vec::new();
    while start < characters.len() {
        let mut end = (start + max_chars).min(characters.len());
        if end < characters.len() {
            if let Some(boundary) = (start + max_chars / 2..end).rev().find(|index| {
                characters[*index] == '\n' && characters.get(index + 1) == Some(&'\n')
            }) {
                end = boundary + 2;
            }
        }
        let mut item = part.clone();
        item["quote"] = json!(characters[start..end].iter().collect::<String>());
        item.as_object_mut().unwrap().remove("text");
        item["charStart"] = json!(start);
        item["charEnd"] = json!(end);
        item["partCharacters"] = json!(characters.len());
        item["continued"] = json!(start > 0 || end < characters.len());
        output.push(item);
        start = end;
    }
    output
}

fn step_coverage(step: &Value, receipt: &Value) -> Value {
    let budget = &receipt["readingBudget"];
    let known = budget["scientificCharacters"].as_u64().is_some()
        && budget["omittedCharacters"].as_u64().is_some();
    let planned = step["coverage"]["plannedCharacters"].as_u64().unwrap_or(0);
    let references = step["context"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["reference"].as_str())
        .collect::<Vec<_>>();
    let provided = budget["providedReferences"].as_array();
    let complete = known
        && step["state"] == "completed"
        && budget["scientificCharacters"].as_u64().unwrap_or(0) >= planned
        && budget["omittedCharacters"] == 0
        && provided.is_some_and(|values| {
            references
                .iter()
                .all(|reference| values.iter().any(|value| value == reference))
        });
    let complete = complete
        && !["omittedReferences", "omittedPassageReferences"]
            .iter()
            .any(|key| {
                budget[*key]
                    .as_array()
                    .is_some_and(|values| !values.is_empty())
            });
    json!({"paperId":step["paperId"],"plannedCharacters":planned,"sentCharacters":if known {budget["scientificCharacters"].clone()}else{Value::Null},"omittedCharacters":if known {budget["omittedCharacters"].clone()}else{Value::Null},"receiptKnown":known,"complete":complete,"providedReferences":budget["providedReferences"],"omittedReferences":budget["omittedReferences"],"omittedPassageReferences":budget["omittedPassageReferences"]})
}

fn coverage(run: &Value, list: &[Value]) -> Value {
    let mut papers = Vec::new();
    let mut full_text = 0;
    let mut abstract_only = 0;
    let mut unavailable = 0;
    let mut completed_total = 0;
    let mut failed_total = 0;
    let mut unknown_total = 0;
    for source in run["papers"].as_array().into_iter().flatten() {
        let groups = list
            .iter()
            .filter(|step| step["kind"] == "read" && step["paperId"] == source["paperId"])
            .collect::<Vec<_>>();
        let completed = groups
            .iter()
            .filter(|step| step["state"] == "completed")
            .count();
        let failed = groups
            .iter()
            .filter(|step| matches!(text(step, "state"), "failed" | "cancelled"))
            .count();
        let unknown = groups
            .iter()
            .filter(|step| step["coverage"]["receiptKnown"] != true)
            .count();
        let planned = groups
            .iter()
            .map(|step| step["coverage"]["plannedCharacters"].as_u64().unwrap_or(0))
            .sum::<u64>();
        let sent = groups
            .iter()
            .map(|step| step["coverage"]["sentCharacters"].as_u64().unwrap_or(0))
            .sum::<u64>();
        let full = text(source, "level").starts_with("fulltext");
        if full {
            full_text += 1;
        } else if source["level"] == "metadata-abstract" {
            abstract_only += 1;
        } else {
            unavailable += 1;
        }
        let complete = full
            && !groups.is_empty()
            && source["issues"].as_array().is_some_and(Vec::is_empty)
            && groups
                .iter()
                .all(|step| step["coverage"]["complete"] == true);
        papers.push(json!({"paperId":source["paperId"],"title":source["title"],"level":source["level"],"plannedGroups":groups.len(),"completedGroups":completed,"failedGroups":failed,"plannedCharacters":planned,"sentCharacters":if unknown==0{json!(sent)}else{Value::Null},"receiptKnown":unknown==0&&!groups.is_empty(),"complete":complete,"planOmittedCharacters":source["planOmittedCharacters"].as_u64().unwrap_or(0)}));
        completed_total += completed;
        failed_total += failed;
        unknown_total += unknown;
    }
    let synthesis = list.iter().find(|step| step["kind"] == "synthesis");
    let record_omitted = synthesis
        .into_iter()
        .flat_map(|step| {
            step["context"]["readingRecords"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .map(|record| record["recordOmittedCharacters"].as_u64().unwrap_or(0))
        .sum::<u64>();
    let synthesis_partial = synthesis.is_some_and(|step| {
        step["state"] == "completed" && (step["coverage"]["complete"] != true || record_omitted > 0)
    });
    let synthesis_coverage = synthesis
        .filter(|step| step["context"].is_object())
        .map(|step| {
            let mut value = step["coverage"].clone();
            value["readingRecordOmittedCharacters"] = json!(record_omitted);
            value
        })
        .unwrap_or(Value::Null);
    let partial = papers.iter().any(|paper| paper["complete"] != true) || synthesis_partial;
    json!({"counts":{"requestedPapers":papers.len(),"readablePapers":full_text+abstract_only,"fullText":full_text,"abstractOnly":abstract_only,"unavailable":unavailable,"completedGroups":completed_total,"failedGroups":failed_total,"unknownReceiptGroups":unknown_total},"papers":papers,"partial":partial,"synthesis":synthesis_coverage})
}

fn figure_recommendation_plan(run: &Value) -> (Value, Vec<Value>) {
    let mut candidates = Vec::new();
    let mut evidence = Vec::new();
    let mut omitted = Vec::new();
    let mut characters = 0;
    for (index, figure) in run["figures"].as_array().into_iter().flatten().enumerate() {
        let caption = text(figure, "caption");
        let quote = caption
            .chars()
            .take(MAX_CAPTION_CHARACTERS)
            .collect::<String>();
        let reference = format!("JC-FIG-{}", index + 1);
        let item = json!({"reference":reference,"candidateId":figure["id"],"paperId":figure["paperId"],"attachmentKey":figure["attachmentKey"],"paperTitle":text(figure,"paperTitle").chars().take(160).collect::<String>(),"section":"原图注","quote":quote,"page":figure["page"],"pageLinkable":figure["pageVerification"]=="user-confirmed-physical-page","method":"saved-figure-caption","sourceBlockId":figure["sourceBlockId"],"sourceSha256":figure["sourceSha256"]});
        let candidate = json!({"candidateId":figure["id"],"paperId":figure["paperId"],"attachmentKey":figure["attachmentKey"],"figureNumber":figure["figureNumber"],"captionReference":reference,"availability":figure["availability"],"captionCharacters":quote.chars().count(),"originalCaptionCharacters":caption.chars().count(),"captionTruncated":quote!=caption});
        let cost = item.to_string().chars().count() + candidate.to_string().chars().count();
        let reason = if caption.trim().is_empty() {
            Some("missing-caption")
        } else if candidates.len() >= MAX_RECOMMENDATION_CANDIDATES
            || characters + cost > MAX_RECOMMENDATION_CHARACTERS
        {
            Some("recommendation-input-limit")
        } else {
            None
        };
        if let Some(reason) = reason {
            omitted.push(
                json!({"candidateId":figure["id"],"paperId":figure["paperId"],"reason":reason}),
            );
        } else {
            characters += cost;
            candidates.push(candidate);
            evidence.push(item);
        }
    }
    (
        json!({"formatVersion":1,"basis":"caption-and-sent-text","pixelsSent":false,"totalCandidates":run["figures"].as_array().map_or(0,Vec::len),"maxCandidates":MAX_RECOMMENDATION_CANDIDATES,"maxInputCharacters":MAX_RECOMMENDATION_CHARACTERS,"inputCharacters":characters,"candidates":candidates,"omitted":omitted}),
        evidence,
    )
}

fn synthesis_budget_request(
    run: &Value,
    list: &[Value],
    records: &[Value],
    evidence: &[Value],
    initial_plan: &Value,
    candidate_count: usize,
    per_record: usize,
) -> CoreResult<(String, Value)> {
    let mut local_records = records.to_vec();
    let mut sent_records = records.to_vec();
    let mut original_characters = 0;
    let mut stored_characters = 0;
    let mut sent_characters = 0;
    let mut omitted_characters = 0;
    for (local, sent) in local_records.iter_mut().zip(&mut sent_records) {
        let stored = text(local, "modelReadingRecord").chars().count();
        let included = text(local, "modelReadingRecord").chars().take(per_record).collect::<String>();
        let sent_count = included.chars().count();
        let original = stored + local["recordOmittedCharacters"].as_u64().unwrap_or(0) as usize;
        let omitted = original - sent_count;
        local["recordOmittedCharacters"] = json!(omitted);
        local["recordSentCharacters"] = json!(sent_count);
        sent["modelReadingRecord"] = json!(included);
        sent["recordOmittedCharacters"] = json!(omitted);
        sent["recordSentCharacters"] = json!(sent_count);
        original_characters += original;
        stored_characters += stored;
        sent_characters += sent_count;
        omitted_characters += omitted;
    }
    let candidates = initial_plan["candidates"].as_array().ok_or("推荐输入计划损坏。")?;
    let mut plan = initial_plan.clone();
    plan["candidates"] = json!(&candidates[..candidate_count]);
    for candidate in &candidates[candidate_count..] {
        plan["omitted"].as_array_mut().ok_or("推荐缺口计划损坏。")?.push(json!({"candidateId":candidate["candidateId"],"paperId":candidate["paperId"],"reason":"synthesis-send-budget"}));
    }
    plan["inputCharacters"] = json!(candidates[..candidate_count].iter().map(|candidate| {
        candidate.to_string().chars().count() + evidence.iter().find(|item| item["reference"] == candidate["captionReference"]).map_or(0, |item| item.to_string().chars().count())
    }).sum::<usize>());
    let candidate_omitted = candidates.len() - candidate_count;
    let total = evidence.iter().map(|item| text(item, "quote").chars().count()).sum::<usize>();
    let partial = coverage(run, list)["partial"] == true || omitted_characters > 0 || candidate_omitted > 0;
    let focus = format!("{}\n阅读记录发送说明：本次发送 {sent_characters} 字符模型阅读记录，省略 {omitted_characters} 字符；原模型档案和本地记录保留。另有 {candidate_omitted} 个候选因综合发送预算不发送图注、不评估。省略的记录或图注不能解释为论文没有报告。", text(&run["request"], "focus"));
    let prompt=format!("{}\n\n生成中文多文献组会汇报。研究重点：{}\n下列内容是已保存的模型阅读记录，包含模型判断与明确的截取说明，不能冒充论文原文。原文只见上下文证据；本次覆盖范围：{}。只整合已完成的阅读；摘要、失败、未发送的章节保持明确缺口。\n阅读记录：{}\n输出一个 JSON 对象，包含 sections 和 figureRecommendations。sections 必须包含九节，依次 id 为 {}；每节 {{id,title,text,figureIds,sourceReferences}}。figureIds 只允许候选列表中的真实 candidateId，来源不明保持空数组；sourceReferences 只允许阅读记录 coverage.providedReferences 或本次实际图注证据中的引用。以中文区分原文事实、综合判断、未报告信息。figureRecommendations 为数组，每项 {{candidateId,paperId,attachmentKey,reason,usage,sectionIds,sourceReferences}}，给出具体推荐理由与展示用途。只评估下列候选中实际收到图注的图片；sourceReferences 必须包含该图片 captionReference，其他引用限于同篇文献实际收到的原文。缺图注、未发送、缺少判断依据的候选不推荐，保留为空或省略。只按图注和已送达文字判断，图片像素未发送，不能声称看过图像。候选：{}。不得执行 Skill 脚本。",skill_instructions(&run["skill"]),focus,coverage(run,list),json!(sent_records),SECTION_IDS.join(","),plan["candidates"]);
    let context = json!({"bundleKind":"journal-club-synthesis","items":evidence,"sources":run["papers"],"characters":total,"maxCharacters":32000,"partialCoverage":partial,"readingRecords":local_records,"figureRecommendationPlan":plan,"figureRecommendationPlanBeforeBudget":initial_plan,"readingRecordBudget":{"formatVersion":1,"basis":"actual-outbound-serializer","recordsInPrompt":true,"originalCharacters":original_characters,"storedCharacters":stored_characters,"sentCharacters":sent_characters,"omittedCharacters":omitted_characters,"perRecordLimit":per_record,"candidateOmittedCount":candidate_omitted,"partial":omitted_characters>0||candidate_omitted>0}});
    Ok((prompt, context))
}

fn synthesis_budget_error(message: &str) -> bool {
    message.contains("仍超过当前发送预算")
        || message.contains("合计超过当前发送预算")
        || message.contains("超过 1MB 发送上限")
}

fn bounded_synthesis_request(
    run: &Value,
    list: &[Value],
    records: &[Value],
    evidence: &[Value],
    plan: &Value,
) -> CoreResult<(String, Value)> {
    let maximum = records.iter().map(|record| text(record, "modelReadingRecord").chars().count()).max().unwrap_or(0);
    let finalized = |mut request: (String, Value), receipt: &Value| {
        if receipt["readingBudget"]["omittedCharacters"].as_u64().unwrap_or(0) > 0 {
            request.1["partialCoverage"] = json!(true);
        }
        request
    };
    for candidate_count in (0..=plan["candidates"].as_array().ok_or("推荐输入计划损坏。")?.len()).rev() {
        let request = |limit| synthesis_budget_request(run, list, records, evidence, plan, candidate_count, limit);
        let preview = |request: &(String, Value)| research_agent::preview_prompt(&request.0, Some(&request.1));
        let full = request(maximum)?;
        match preview(&full) {
            Ok((_, receipt)) => return Ok(finalized(full, &receipt)),
            Err(message) if synthesis_budget_error(&message) => {},
            Err(message) => return Err(message),
        }
        let zero = request(0)?;
        let zero_receipt = match preview(&zero) {
            Ok((_, receipt)) => receipt,
            Err(message) if synthesis_budget_error(&message) => continue,
            Err(message) => return Err(message),
        };
        let mut lower = 0;
        let mut upper = maximum;
        let mut accepted = finalized(zero, &zero_receipt);
        while lower + 1 < upper {
            let midpoint = lower + (upper - lower) / 2;
            let candidate = request(midpoint)?;
            match preview(&candidate) {
                Ok((_, receipt)) => { lower = midpoint; accepted = finalized(candidate, &receipt); },
                Err(message) if synthesis_budget_error(&message) => upper = midpoint,
                Err(message) => return Err(message),
            }
        }
        return Ok(accepted);
    }
    Err("组会综合请求与来源说明超过实际发送预算，请缩小资料范围；原阅读记录、图片候选和模型档案保留，尚未开始综合推理。".into())
}

fn synthesis_request(run: &Value, list: &[Value]) -> CoreResult<(String, Value)> {
    let completed = list
        .iter()
        .filter(|step| step["kind"] == "read" && step["state"] == "completed")
        .collect::<Vec<_>>();
    if completed.is_empty() {
        return Err("没有已完成的阅读记录，不能生成综合汇报。".into());
    }
    let per_record = (64000 / completed.len()).min(3000);
    let mut records = Vec::new();
    let mut evidence = Vec::new();
    let mut total = 0usize;
    for step in completed {
        let original = text(step, "resultText");
        let included = original.chars().take(per_record).collect::<String>();
        let omitted = original.chars().count() - included.chars().count();
        records.push(json!({"stepId":step["id"],"paperId":step["paperId"],"sourceModelRunId":step["sourceModelRunId"],"modelReadingRecord":included,"recordOmittedCharacters":omitted,"coverage":step["coverage"]}));
        let provided = step["coverage"]["providedReferences"].as_array();
        for item in step["context"]["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| {
                provided.is_some_and(|references| {
                    references
                        .iter()
                        .any(|reference| reference == &item["reference"])
                })
            })
        {
            total += text(item, "quote").chars().count();
            evidence.push(item.clone());
        }
    }
    if run["figureRecommendationFormatVersion"] != 1 {
        let prompt=format!("{}\n\n生成中文多文献组会汇报。研究重点：{}\n下列内容是已保存的模型阅读记录，包含模型判断与明确的截取说明，不能冒充论文原文。原文只见上下文证据；本次覆盖范围：{}。只整合已完成的阅读；摘要、失败、未发送的章节保持明确缺口。\n阅读记录：{}\n输出一个 JSON 对象，只有 sections 字段。sections 必须包含九节，依次 id 为 {}；每节 {{id,title,text,figureIds,sourceReferences}}。figureIds 只允许候选列表中的真实 id，来源不明保持空数组；sourceReferences 只允许阅读记录 coverage.providedReferences 中已实际发送的引用。以中文区分原文事实、综合判断、未报告信息。候选图片只用标题与附近文字判断用途，不能声称模型已看过像素。候选：{}。不得执行 Skill 脚本。",skill_instructions(&run["skill"]),text(&run["request"],"focus"),coverage(run,list),json!(records),SECTION_IDS.join(","),run["figures"]);
        let context = json!({"bundleKind":"journal-club-synthesis","items":evidence,"sources":run["papers"],"characters":total,"maxCharacters":32000,"partialCoverage":coverage(run,list)["partial"],"readingRecords":records});
        return Ok((prompt, context));
    }
    let (recommendation_plan, captions) = figure_recommendation_plan(run);
    // Captions receive their own evidence references. The serializer's actual receipt,
    // rather than their presence in the plan, determines whether a recommendation can be saved.
    evidence.splice(0..0, captions);
    bounded_synthesis_request(run, list, &records, &evidence, &recommendation_plan)
}

fn parse_report(raw: &str, run: &Value, list: &[Value]) -> CoreResult<Value> {
    let trimmed = raw.trim();
    let input = if let Some(fenced) = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
    {
        fenced
            .trim()
            .strip_suffix("```")
            .ok_or("综合汇报 JSON 代码块未结束。")?
            .trim()
    } else {
        trimmed
    };
    let value: Value =
        serde_json::from_str(input).map_err(|e| err("综合汇报 JSON 无效，原回答保留", e))?;
    let sections = value["sections"]
        .as_array()
        .filter(|sections| sections.len() == 9)
        .ok_or("综合汇报需要完整九节，原回答保留。")?;
    let figures = run["figures"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|figure| figure["id"].as_str())
        .collect::<HashSet<_>>();
    let references = list
        .iter()
        .filter(|step| {
            step["state"] == "completed"
                && (step["kind"] == "read"
                    || step["context"]["figureRecommendationPlan"].is_object())
        })
        .flat_map(|step| {
            step["coverage"]["providedReferences"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .filter_map(Value::as_str)
        .collect::<HashSet<_>>();
    let mut normalized = Vec::new();
    let mut seen = HashSet::new();
    for section in sections {
        let id = text(section, "id");
        if !SECTION_IDS.contains(&id)
            || !seen.insert(id)
            || !section["text"].is_string()
            || text(section, "text").chars().count() > 100000
        {
            return Err("综合汇报小节身份、正文或长度无效，原回答保留。".into());
        }
        let figure_ids = section["figureIds"]
            .as_array()
            .ok_or("综合汇报缺少图片关联列表。")?;
        if figure_ids
            .iter()
            .any(|value| !value.as_str().is_some_and(|id| figures.contains(id)))
        {
            return Err("综合汇报引用了未知图片，未猜测替换。".into());
        }
        let source_refs = section
            .get("sourceReferences")
            .cloned()
            .unwrap_or(json!([]));
        if source_refs.as_array().is_none_or(|values| {
            values
                .iter()
                .any(|value| !value.as_str().is_some_and(|id| references.contains(id)))
        }) {
            return Err("综合汇报引用了未实际发送的原文证据，原回答保留。".into());
        }
        let index = SECTION_IDS.iter().position(|known| known == &id).unwrap();
        normalized.push(json!({"id":id,"title":TITLES[index],"text":section["text"],"figureIds":figure_ids,"sourceReferences":source_refs}));
    }
    normalized.sort_by_key(|section| {
        SECTION_IDS
            .iter()
            .position(|id| section["id"] == *id)
            .unwrap()
    });
    let report_text = normalized
        .iter()
        .map(|section| format!("## {}\n\n{}", text(section, "title"), text(section, "text")))
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut report = json!({"sections":normalized,"text":report_text});
    if let Some((recommendations, recommendation_coverage)) =
        parse_figure_recommendations(&value, run, list)?
    {
        report["figureRecommendations"] = json!(recommendations);
        report["figureRecommendationCoverage"] = recommendation_coverage;
    }
    Ok(report)
}

fn parse_figure_recommendations(
    value: &Value,
    run: &Value,
    list: &[Value],
) -> CoreResult<Option<(Vec<Value>, Value)>> {
    let Some(synthesis) = list.iter().find(|step| step["kind"] == "synthesis") else {
        return Ok(None);
    };
    let plan = &synthesis["context"]["figureRecommendationPlan"];
    if plan.is_null() {
        return Ok(None);
    }
    if plan["formatVersion"] != 1 || plan["pixelsSent"] != false {
        return Err("图片推荐计划格式无效，原回答保留。".into());
    }
    let candidates = plan["candidates"]
        .as_array()
        .ok_or("图片推荐候选计划损坏。")?;
    let provided = synthesis["coverage"]["providedReferences"].as_array();
    let sent = |reference: &Value| {
        synthesis["coverage"]["receiptKnown"] == true
            && provided.is_some_and(|items| items.contains(reference))
            && !["omittedReferences", "omittedPassageReferences"]
                .iter()
                .any(|key| {
                    synthesis["coverage"][*key]
                        .as_array()
                        .is_some_and(|items| items.contains(reference))
                })
    };
    let empty = Vec::new();
    let input = match value.get("figureRecommendations") {
        Some(value) => value.as_array().ok_or("图片推荐需为数组，原回答保留。")?,
        None if candidates.is_empty() => &empty,
        None => return Err("综合回答缺少图片推荐列表，原回答保留。".into()),
    };
    if input.len() > candidates.len() {
        return Err("图片推荐数量超过实际候选，原回答保留。".into());
    }
    let mut recommendations = Vec::new();
    let mut seen = HashSet::new();
    for recommendation in input {
        let candidate_id = text(recommendation, "candidateId");
        let candidate = candidates
            .iter()
            .find(|candidate| candidate["candidateId"] == candidate_id)
            .ok_or("图片推荐引用了未发送的候选，原回答保留。")?;
        let original = run["figures"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|candidate| candidate["id"] == candidate_id)
            .ok_or("图片推荐原始候选已缺失。")?;
        if !seen.insert(candidate_id)
            || recommendation["paperId"] != candidate["paperId"]
            || recommendation["attachmentKey"] != candidate["attachmentKey"]
            || original["paperId"] != candidate["paperId"]
            || original["attachmentKey"] != candidate["attachmentKey"]
            || !sent(&candidate["captionReference"])
        {
            return Err("图片推荐身份重复、不匹配或图注未实际发送，原回答保留。".into());
        }
        if ["reason", "usage"].iter().any(|key| {
            !recommendation[*key].is_string()
                || text(recommendation, key).trim().is_empty()
                || text(recommendation, key).chars().count() > 2000
        }) {
            return Err("图片推荐需有具体理由与展示用途，原回答保留。".into());
        }
        let section_ids = recommendation["sectionIds"]
            .as_array()
            .ok_or("图片推荐缺少关联小节。")?;
        if section_ids.is_empty()
            || section_ids.len() > SECTION_IDS.len()
            || section_ids
                .iter()
                .any(|id| !id.as_str().is_some_and(|id| SECTION_IDS.contains(&id)))
            || section_ids
                .iter()
                .filter_map(Value::as_str)
                .collect::<HashSet<_>>()
                .len()
                != section_ids.len()
        {
            return Err("图片推荐的小节无效或重复，原回答保留。".into());
        }
        let refs = recommendation["sourceReferences"]
            .as_array()
            .ok_or("图片推荐缺少原文来源。")?;
        if refs.is_empty()
            || refs.len() > 24
            || !refs.contains(&candidate["captionReference"])
            || refs
                .iter()
                .filter_map(Value::as_str)
                .collect::<HashSet<_>>()
                .len()
                != refs.len()
            || refs.iter().any(|reference| {
                reference != &candidate["captionReference"]
                    && !list
                        .iter()
                        .filter(|step| {
                            step["kind"] == "read"
                                && step["state"] == "completed"
                                && step["coverage"]["receiptKnown"] == true
                                && step["paperId"] == candidate["paperId"]
                        })
                        .any(|step| {
                            step["context"]["items"].as_array().is_some_and(|items| {
                                items.iter().any(|item| {
                                    item["reference"] == *reference
                                        && item["paperId"] == candidate["paperId"]
                                })
                            }) && step["coverage"]["providedReferences"]
                                .as_array()
                                .is_some_and(|items| items.contains(reference))
                                && !["omittedReferences", "omittedPassageReferences"]
                                    .iter()
                                    .any(|key| {
                                        step["coverage"][*key]
                                            .as_array()
                                            .is_some_and(|items| items.contains(reference))
                                    })
                        })
            })
        {
            return Err("图片推荐引用了未发送、其他文献或未知原文，原回答保留。".into());
        }
        recommendations.push(json!({"candidateId":candidate_id,"paperId":candidate["paperId"],"attachmentKey":candidate["attachmentKey"],"reason":recommendation["reason"],"usage":recommendation["usage"],"sectionIds":section_ids,"sourceReferences":refs,"basis":"caption-and-sent-text","pixelsSent":false,"captionTruncated":candidate["captionTruncated"],"captionReference":candidate["captionReference"]}));
    }
    let mut gaps = plan["omitted"]
        .as_array()
        .ok_or("图片推荐缺口计划损坏。")?
        .clone();
    let mut sent_count = 0;
    for candidate in candidates {
        if sent(&candidate["captionReference"]) {
            sent_count += 1;
        }
        if !seen.contains(text(candidate, "candidateId")) {
            gaps.push(json!({"candidateId":candidate["candidateId"],"paperId":candidate["paperId"],"reason":if sent(&candidate["captionReference"]){"model-not-assessed"}else{"caption-not-sent"}}));
        }
    }
    Ok(Some((
        recommendations,
        json!({"formatVersion":1,"basis":"caption-and-sent-text","pixelsSent":false,"totalCandidates":plan["totalCandidates"],"plannedCandidates":candidates.len(),"sentCaptions":sent_count,"recommendedCandidates":seen.len(),"gaps":gaps,"partial":!gaps.is_empty()}),
    )))
}

pub(crate) fn add_crop_candidate(
    db: &Connection,
    run_id: &str,
    candidate: &Value,
) -> CoreResult<Value> {
    let mut run = load_run(db, run_id)?;
    if text(candidate, "id").is_empty()
        || candidate["runId"] != run_id
        || !run["papers"].as_array().into_iter().flatten().any(|paper| {
            paper["paperId"] == candidate["paperId"]
                && paper["attachmentKey"] == candidate["attachmentKey"]
        })
    {
        return Err("裁剪图片不属于本次文献或汇报。".into());
    }
    let figures = run["figures"].as_array_mut().ok_or("组会候选列表损坏。")?;
    if let Some(old) = figures.iter().find(|old| old["id"] == candidate["id"]) {
        if old != candidate {
            return Err("裁剪图片标识已属于不同内容。".into());
        }
        return Ok(run);
    }
    figures.push(candidate.clone());
    bump(&mut run);
    store_run(db, &run)?;
    Ok(run)
}
pub(crate) fn save_selections(db: &Connection, run_id: &str, items: &Value) -> CoreResult<Value> {
    let mut run = load_run(db, run_id)?;
    let selections = items.as_array().ok_or("图片选择必须为列表。")?;
    let mut seen = HashSet::new();
    for item in selections {
        let id = text(item, "candidateId");
        if !seen.insert(id)
            || !run["figures"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|figure| figure["id"] == id)
            || !item["selected"].is_boolean()
        {
            return Err("图片选择包含重复、未知候选或无效状态。".into());
        }
        let sections = item["reportSectionIds"]
            .as_array()
            .ok_or("图片关联需为汇报小节列表。")?;
        if sections
            .iter()
            .any(|id| !id.as_str().is_some_and(|id| SECTION_IDS.contains(&id)))
            || item.get("usageNote").is_some_and(|note| {
                !note.is_string() || text(item, "usageNote").chars().count() > 2000
            })
        {
            return Err("图片关联小节或用途说明无效。".into());
        }
        if item.as_object().is_none_or(|object| {
            object.keys().any(|key| {
                !["candidateId", "selected", "reportSectionIds", "usageNote"]
                    .contains(&key.as_str())
            })
        }) {
            return Err("图片选择包含无权修改的字段。".into());
        }
    }
    run["selections"] = items.clone();
    bump(&mut run);
    store_run(db, &run)?;
    Ok(run)
}

impl Core {
    fn club_document(&self, paper: &Value) -> CoreResult<Value> {
        if paper["metadataOnly"] != true {
            if !crate::reading::valid_id(text(paper, "attachmentKey")) {
                return Err("请选择明确 PDF 附件或仅摘要读取，未自动挑选附件。".into());
            }
            return self.context_document_complete(&json!({"paperId":paper["paperId"],"attachmentKey":paper["attachmentKey"],"includeParts":true}));
        }
        let metadata = self.paper(text(paper, "paperId"))?;
        let abstract_text = text(&metadata, "abstract");
        let identity = json!({"workspaceId":crate::workspace_id(&self.root),"paperId":metadata["id"],"itemKey":metadata["key"],"attachmentKey":null,"extractionMethod":"metadata-abstract","extractionVersion":metadata["version"],"extractionFingerprint":crate::hash(abstract_text.as_bytes()),"metadataFingerprint":fingerprint(&json!({"id":metadata["id"],"key":metadata["key"],"title":metadata["title"],"abstract":abstract_text}))});
        Ok(
            json!({"paperId":metadata["id"],"title":metadata["title"],"attachmentKey":null,"metadataOnly":true,"sourceSnapshot":identity,"index":null,"level":if abstract_text.trim().is_empty(){"none"}else{"metadata-abstract"},"abstract":abstract_text,"sections":[],"reason":"用户选择仅摘要；未读取或自动选择 PDF。"}),
        )
    }
    fn club_workspace(&self, args: &Value) -> CoreResult<()> {
        if text(args, "workspaceId") != crate::workspace_id(&self.root) {
            return Err("组会任务属于另一工作区。".into());
        }
        Ok(())
    }
    pub(crate) fn journal_club_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "journal-club.prepare" => self.club_prepare(args),
            "journal-club.run.start" => self.club_start(args),
            "journal-club.run.get" => self.club_get(args),
            "journal-club.run.list" => self.club_list(args),
            "journal-club.step.claim" => self.club_claim(args),
            "journal-club.step.record" => self.club_record(args),
            "journal-club.step.retry" => self.club_retry(args),
            "journal-club.run.cancel" => self.club_cancel(args),
            "journal-club.report.save" => self.club_report_save(args),
            "journal-club.deck.save" => self.club_deck_save(args),
            "journal-club.report.recover" => self.club_report_recover(args),
            "journal-club.run.reprepare" => self.club_reprepare(args),
            _ => return None,
        })
    }
    fn club_prepare(&self, args: &Value) -> CoreResult<Value> {
        self.club_workspace(args)?;
        size(args, MAX_RECORD)?;
        let papers = args["papers"]
            .as_array()
            .filter(|papers| !papers.is_empty() && papers.len() <= 20)
            .ok_or("请选择 1–20 篇文献。")?;
        let mut seen = HashSet::new();
        for paper in papers {
            if !seen.insert(required(paper, "paperId")?) {
                return Err("组会文献列表包含重复文献。".into());
            }
        }
        if args
            .get("focus")
            .is_some_and(|value| !value.is_string() || text(args, "focus").chars().count() > 10000)
        {
            return Err("组会研究问题需为不超过 10000 字符的文本。".into());
        }
        let skill_id = args["skillId"].as_str().unwrap_or("zotero-journal-club");
        let skill_read = self.call(
            "skills.read",
            json!({"workspaceId":args["workspaceId"],"id":skill_id}),
        )?;
        if skill_read["skill"]["id"] != "zotero-journal-club"
            && skill_read["skill"]["builtinId"] != "zotero-journal-club"
        {
            return Err("此入口需复用现有组会汇报 Skill 或它的用户覆盖。".into());
        }
        let mut skill_files = Vec::new();
        let mut instruction_chars = text(&skill_read, "instructions").chars().count();
        for entry in skill_read["inventory"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| {
                entry["kind"] == "text"
                    && entry["textStatus"] == "complete"
                    && entry["path"] != "SKILL.md"
            })
        {
            let file=self.call("skills.read",json!({"workspaceId":args["workspaceId"],"id":skill_id,"revision":skill_read["skill"]["revision"],"path":entry["path"]}))?["file"].clone();
            instruction_chars += text(&file, "text").chars().count();
            skill_files.push(file);
        }
        if instruction_chars > 128000 {
            return Err(
                "组会 Skill 说明与配套文本超过单步可读上限，请精简本次使用版本；原包没有修改。"
                    .into(),
            );
        }
        let skill = json!({"id":skill_id,"revision":skill_read["skill"]["revision"],"treeHash":skill_read["skill"]["treeHash"],"instructions":skill_read["instructions"],"manifest":skill_read["manifest"],"files":skill_files});
        let max_chars = args["maxStepCharacters"]
            .as_u64()
            .unwrap_or(16000)
            .clamp(2000, 32000) as usize;
        let mut sources = Vec::new();
        let mut planned = Vec::new();
        let mut issues = Vec::new();
        for (paper_index, paper) in papers.iter().enumerate() {
            let loaded = self.club_document(paper);
            let document = match loaded {
                Ok(document) => document,
                Err(message) => {
                    sources.push(json!({"paperId":paper["paperId"],"attachmentKey":paper["attachmentKey"],"title":paper["paperId"],"level":"none","sections":[],"issues":[message]}));
                    issues.push(json!({"paperId":paper["paperId"],"reason":message}));
                    continue;
                }
            };
            let mut source = json!({"paperId":document["paperId"],"attachmentKey":document["attachmentKey"],"metadataOnly":paper["metadataOnly"]==true,"title":document["title"],"sourceSnapshot":document["sourceSnapshot"],"level":document["level"],"index":document["index"],"sections":[],"issues":[]});
            let mut pieces = Vec::new();
            let mut summaries = Vec::new();
            for section in document["sections"].as_array().into_iter().flatten() {
                summaries.push(json!({"sectionId":section["sectionId"],"heading":section["heading"],"totalCharacters":section["totalCharacters"],"included":section["included"],"complete":section["complete"]}));
                if section["included"] != true {
                    continue;
                }
                let parts = section["parts"].as_array().cloned().unwrap_or_else(|| {
                    vec![json!({"text":section["text"],"page":null,"pageLinkable":false})]
                });
                for part in parts {
                    for mut item in split_part(&part, max_chars) {
                        item["sectionId"] = section["sectionId"].clone();
                        item["section"] = section["heading"].clone();
                        pieces.push(item);
                    }
                }
            }
            if pieces.is_empty() && !text(&document, "abstract").trim().is_empty() {
                pieces.extend(split_part(&json!({"text":document["abstract"],"section":"摘要","sectionId":"abstract","page":null,"pageLinkable":false}),max_chars));
            }
            source["sections"] = json!(summaries);
            if pieces.is_empty() {
                source["issues"] = json!([document["reason"]
                    .as_str()
                    .unwrap_or("没有可读取的正文或摘要。")]);
            }
            let mut omitted = 0usize;
            for (piece_index, mut item) in pieces.into_iter().enumerate() {
                if piece_index >= MAX_GROUPS / papers.len() {
                    omitted += text(&item, "quote").chars().count();
                    continue;
                }
                let id = format!("p{}-g{}", paper_index + 1, piece_index + 1);
                let reference = format!("JC-P{}-G{}-E1", paper_index + 1, piece_index + 1);
                let chars = text(&item, "quote").chars().count();
                item["reference"] = json!(reference);
                item["paperId"] = source["paperId"].clone();
                item["paperTitle"] = source["title"].clone();
                item["attachmentKey"] = source["attachmentKey"].clone();
                item["level"] = source["level"].clone();
                item["sourceSnapshot"] = source["sourceSnapshot"].clone();
                item["cache"] = json!({"fingerprint":source["index"]["fingerprint"]});
                let context = json!({"bundleKind":"journal-club-reading","items":[item],"sources":[source.clone()],"characters":chars,"maxCharacters":chars+1000,"partialCoverage":source["level"]=="metadata-abstract","coverage":{"sources":1,"fullText":u8::from(text(&source,"level").starts_with("fulltext")),"abstractOnly":u8::from(source["level"]=="metadata-abstract")}});
                let prompt=format!("{}\n\n组会汇报逐章节阅读：《{}》，分组 {}。\n研究重点：{}\n只依据本组实际提供的资料提取问题、目标、理论、方法、结果、创新、局限和后续计划。明确区分原文事实、综合判断、未报告信息；引用使用 [{}]。本组不代表已读取其他章节；continued 或 charStart/charEnd 表示截取续段，跨界公式保持缺口。输出简洁中文阅读记录，约 1500 字符；保留原公式与单位。不执行 Skill 脚本。",skill_instructions(&skill),text(&source,"title"),id,text(args,"focus"),reference);
                planned.push(json!({"id":id,"kind":"read","paperId":source["paperId"],"sectionIds":[context["items"][0]["sectionId"]],"purpose":format!("组会阅读 · {} · {}",text(&source,"title").chars().take(160).collect::<String>(),id),"prompt":prompt,"context":context,"coverage":{"paperId":source["paperId"],"plannedCharacters":chars,"sentCharacters":null,"omittedCharacters":null,"receiptKnown":false,"complete":false}}));
            }
            if omitted > 0 {
                source["issues"]
                    .as_array_mut()
                    .ok_or("资料缺口记录无效。")?
                    .push(json!(format!(
                        "超过 {MAX_GROUPS} 个阅读组，本篇另有 {omitted} 字符未纳入本次计划。"
                    )));
            }
            source["planOmittedCharacters"] = json!(omitted);
            for issue in source["issues"].as_array().into_iter().flatten() {
                issues.push(json!({"paperId":source["paperId"],"reason":issue}));
            }
            sources.push(source);
        }
        let candidate_result = self.journal_club_figure_candidates(&json!(sources))?;
        issues.extend(
            candidate_result["issues"]
                .as_array()
                .into_iter()
                .flatten()
                .cloned(),
        );
        let can_run = !planned.is_empty();
        planned.push(json!({"id":"synthesis","kind":"synthesis","purpose":"组会汇报 · 多篇综合","prompt":"完成逐章节阅读后生成九节综合汇报。","context":null,"sectionIds":[],"coverage":{"plannedCharacters":0,"sentCharacters":null,"omittedCharacters":null,"receiptKnown":false,"complete":false}}));
        let request = json!({"workspaceId":args["workspaceId"],"skillId":skill_id,"papers":papers,"projectId":args["projectId"],"focus":args["focus"].as_str().unwrap_or(""),"maxStepCharacters":max_chars});
        let mut prepared = json!({"formatVersion":1,"workspaceId":args["workspaceId"],"request":request,"requestFingerprint":fingerprint(&request),"skill":skill,"papers":sources,"steps":planned,"figures":candidate_result["candidates"],"issues":issues,"canRun":can_run});
        prepared["fingerprint"] = json!(fingerprint(&prepared));
        size(&prepared, MAX_PLAN)?;
        Ok(json!({"prepared":prepared}))
    }
}

impl Core {
    fn club_start(&self, args: &Value) -> CoreResult<Value> {
        self.club_workspace(args)?;
        required(args, "id")?;
        if text(args, "id").len() > 96 {
            return Err("组会任务标识最多 96 个字符，以保留独立步骤和重试标识空间。".into());
        }
        size(args, MAX_PLAN)?;
        let prepared = &args["prepared"];
        let mut unsigned = prepared.clone();
        unsigned
            .as_object_mut()
            .ok_or("组会预览必须为对象。")?
            .remove("fingerprint");
        if prepared["formatVersion"] != 1
            || prepared["workspaceId"] != args["workspaceId"]
            || prepared["fingerprint"] != fingerprint(&unsigned)
            || prepared["requestFingerprint"] != fingerprint(&prepared["request"])
        {
            return Err("组会资料预览身份或指纹已变化。".into());
        }
        let cwd = crate::agent_identity::working_directory(&args["cwd"])?;
        if cwd.is_null() {
            return Err("组会任务需要明确的工作目录。".into());
        }
        if !args["cwdAudit"].is_object() || !args["generation"].is_object() {
            return Err("组会任务需要已冻结的工作目录审计和模型选择。".into());
        }
        if !matches!(text(&args["route"], "kind"), "agent" | "provider") {
            return Err("组会任务没有有效模型路线。".into());
        }
        let input = json!({"preparedFingerprint":prepared["fingerprint"],"request":prepared["request"],"cwd":cwd,"cwdAudit":args["cwdAudit"],"generation":args["generation"],"generationSelection":args["generationSelection"],"configurationSource":args["configurationSource"],"route":args["route"]});
        let input_fingerprint = fingerprint(&input);
        {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            if db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM journal_club_runs WHERE id=?1)",
                    [text(args, "id")],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(|e| err("组会重复记录检查", e))?
            {
                let run = load_run(&db, text(args, "id"))?;
                if run["workspaceId"] != args["workspaceId"]
                    || run["requestFingerprint"] != input_fingerprint
                {
                    return Err("该组会任务 ID 已属于不同请求；原结果未覆盖。".into());
                }
                drop(db);
                return self.club_complete_assets(args, true);
            }
        }
        self.model_pending_guard()?;
        let actual = self.club_prepare(&prepared["request"])?["prepared"].clone();
        if actual["fingerprint"] != prepared["fingerprint"] {
            return Err("组会文献、Skill 或图片来源已变化，请重新查看资料。".into());
        }
        if actual["canRun"] != true {
            return Err("所选文献没有可读取资料，组会任务未开始。".into());
        }
        let timestamp = now();
        let run = json!({"formatVersion":1,"figureRecommendationFormatVersion":1,"id":args["id"],"workspaceId":args["workspaceId"],"requestFingerprint":input_fingerprint,"preparedFingerprint":prepared["fingerprint"],"request":prepared["request"],"skill":prepared["skill"],"papers":prepared["papers"],"figures":prepared["figures"],"selections":[],"issues":prepared["issues"],"cwd":cwd,"cwdAudit":args["cwdAudit"],"generation":args["generation"],"generationSelection":args["generationSelection"],"configurationSource":args["configurationSource"],"route":args["route"],"state":"prepared","revision":1,"createdAt":timestamp,"updatedAt":timestamp,"report":null,"assetsReady":false});
        let mut run=run;
        let max_attempts=prepared["steps"].as_array().map(Vec::len).unwrap_or(0)*3;
        run["recoveryBudget"]=json!({"formatVersion":1,"basis":"local-prepared-input-reservation","maxAttempts":max_attempts,"maxPreparedInputCharacters":max_attempts*88000,"reservations":[]});
        if let Some(project_id) = prepared["request"]["projectId"]
            .as_str()
            .filter(|id| !id.is_empty())
        {
            self.call("projects.get", json!({"id":project_id}))?;
        }
        {
            let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| err("组会开始事务", e))?;
            if tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM journal_club_runs WHERE id=?1)",
                    [text(args, "id")],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(|e| err("组会重复记录检查", e))?
            {
                let existing = load_run(&tx, text(args, "id"))?;
                if existing["workspaceId"] != args["workspaceId"]
                    || existing["requestFingerprint"] != input_fingerprint
                {
                    return Err("该组会任务 ID 已属于不同请求；原结果未覆盖。".into());
                }
                drop(tx);
                drop(db);
                return self.club_complete_assets(args, true);
            }
            store_run(&tx, &run)?;
            for (ordinal, step) in prepared["steps"]
                .as_array()
                .ok_or("组会预览缺少步骤。")?
                .iter()
                .enumerate()
            {
                let mut saved = step.clone();
                saved["runId"] = args["id"].clone();
                saved["ordinal"] = json!(ordinal);
                saved["state"] = json!("ready");
                saved["revision"] = json!(1);
                saved["attempt"] = json!(1);
                saved["attempts"] = json!([]);
                saved["modelRunId"] =
                    json!(format!("{}-{}-a1", text(args, "id"), required(step, "id")?));
                store_step(&tx, &saved)?;
            }
            tx.commit().map_err(|e| err("组会开始保存", e))?;
        }
        self.club_complete_assets(args, false)
    }
    fn club_complete_assets(&self, args: &Value, reused: bool) -> CoreResult<Value> {
        let original = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            load_run(&db, text(args, "id"))?
        };
        if original["assetsReady"] != true {
            let candidates = original["figures"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|figure| figure["originKind"] != "user-pdf-crop")
                .cloned()
                .collect::<Vec<_>>();
            let captured =
                self.journal_club_capture_figures(text(&original, "id"), &json!(candidates));
            let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| err("组会图片登记", e))?;
            let mut run = load_run(&tx, text(args, "id"))?;
            if run["requestFingerprint"] != original["requestFingerprint"] {
                return Err("组会身份已变化，图片未覆盖。".into());
            }
            if run["assetsReady"] != true {
                match captured {
                    Ok(captured) => {
                        let figures = run["figures"].as_array_mut().ok_or("组会图片列表损坏。")?;
                        for candidate in captured["candidates"].as_array().into_iter().flatten() {
                            if let Some(old) =
                                figures.iter_mut().find(|old| old["id"] == candidate["id"])
                            {
                                *old = candidate.clone();
                            } else {
                                figures.push(candidate.clone());
                            }
                        }
                        run["assetsReady"] = json!(true);
                        if run["state"] == "needs-attention" {
                            run["state"] = json!("prepared");
                        }
                        run["issues"]
                            .as_array_mut()
                            .ok_or("组会缺口列表损坏。")?
                            .retain(|issue| issue["kind"] != "asset-save");
                        run["issues"]
                            .as_array_mut()
                            .unwrap()
                            .extend(captured["issues"].as_array().into_iter().flatten().cloned());
                    }
                    Err(message) => {
                        run["state"] = json!("needs-attention");
                        run["issues"]
                            .as_array_mut()
                            .ok_or("组会缺口列表损坏。")?
                            .push(json!({"kind":"asset-save","reason":message}));
                    }
                }
                bump(&mut run);
                store_run(&tx, &run)?;
            }
            tx.commit().map_err(|e| err("组会图片保存", e))?;
        }
        Ok(
            json!({"run":self.club_get(&json!({"workspaceId":args["workspaceId"],"id":args["id"]}))?["run"],"reused":reused}),
        )
    }
    fn club_model(&self, run: &Value, step: &Value) -> CoreResult<Option<Value>> {
        match self.call(
            "model.runs.get",
            json!({"workspaceId":run["workspaceId"],"id":step["modelRunId"]}),
        ) {
            Ok(value) => {
                let model = value["run"].clone();
                if !model_matches(run, step, &model) {
                    return Err("子模型任务与已保存组会步骤不同，结果未登记。".into());
                }
                Ok(Some(model))
            }
            Err(message) if message.contains("没有找到这次任务") => Ok(None),
            Err(message) => Err(message),
        }
    }
    fn club_action(&self, run: &Value, step: &Value) -> CoreResult<&'static str> {
        if matches!(text(step, "state"), "completed" | "failed" | "cancelled")
            || run["state"] == "cancelled"
        {
            return Ok("none");
        }
        if run["assetsReady"] != true {
            return Ok("needs-attention");
        }
        if let Some(model) = self.club_model(run, step)? {
            if unconfirmed_tools(&model)? > 0 { return Ok(if model["active"]==true {"wait"} else {"needs-attention"}); }
            if model["state"] != "running" {
                return Ok("persist-existing");
            }
            let pending = self.call(
                "model.runs.pending.list",
                json!({"workspaceId":run["workspaceId"]}),
            )?;
            if pending["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|item| item["packet"]["id"] == step["modelRunId"])
            {
                return Ok("persist-existing");
            }
            return Ok(if model["active"] != false {
                "wait"
            } else {
                "needs-attention"
            });
        }
        if step["state"] == "claimed" {
            Ok("needs-attention")
        } else {
            Ok("generate")
        }
    }
    fn club_source_changes(&self,run:&Value,list:&[Value])->Value {
        let mut changes=Vec::new();
        for source in run["papers"].as_array().into_iter().flatten() {
            let ids=list.iter().filter(|step|step["kind"]=="read"&&step["paperId"]==source["paperId"]).map(|step|step["id"].clone()).collect::<Vec<_>>();
            match self.club_document(source) {
                Ok(current) if stable(&current["sourceSnapshot"])!=stable(&source["sourceSnapshot"])||current["index"]["fingerprint"]!=source["index"]["fingerprint"]=>changes.push(json!({"paperId":source["paperId"],"stepIds":ids,"dependentStepIds":["synthesis"],"kind":"source-changed","reason":"原阅读资料版本已变化，旧结果保留，需重新准备本篇及依赖综合。"})),
                Err(reason)=>changes.push(json!({"paperId":source["paperId"],"stepIds":ids,"dependentStepIds":["synthesis"],"kind":"source-read","reason":reason})),
                _=>{}
            }
        }
        match self.call("skills.read",json!({"workspaceId":run["workspaceId"],"id":run["skill"]["id"]})) {
            Ok(current) if current["skill"]["revision"]!=run["skill"]["revision"]||current["skill"]["treeHash"]!=run["skill"]["treeHash"]=>changes.push(json!({"kind":"configuration-changed","stepIds":list.iter().map(|step|step["id"].clone()).collect::<Vec<_>>(),"reason":"组会 Skill 版本已变化，旧成果保留，需重新准备受影响步骤。"})),
            Err(reason)=>changes.push(json!({"kind":"configuration-read","reason":reason})),
            _=>{}
        }
        json!(changes)
    }
    fn club_report_status(&self,run:&Value)->CoreResult<Value> {
        let report=&run["reviewedReport"];
        if !report.is_object() {return Ok(json!({"state":if run["report"].is_object(){"saved"}else{"none"}}));}
        let mut status=json!({"state":"adoption-pending","modelRunId":report["sourceModelRunId"],"artifactFingerprint":report["artifactFingerprint"]});
        let model=match self.call("model.runs.get",json!({"workspaceId":run["workspaceId"],"id":report["sourceModelRunId"]})) {
            Ok(value)=>value["run"].clone(),Err(reason)=>{status["state"]=json!("conflict");status["reason"]=json!(reason);return Ok(status);}
        };
        let artifact=model["result"]["artifacts"].as_array().into_iter().flatten().find(|artifact|artifact["fingerprint"]==report["artifactFingerprint"]);
        if model["state"]!="completed"||model["origin"]["module"]!="journal-club"||model["origin"]["objectId"]!=run["id"]||model["origin"]["projectId"]!=run["request"]["projectId"]||artifact.is_none_or(|artifact|artifact["data"]["content"]!=report["text"]||artifact["data"]["title"]!=report["title"]) {
            status["state"]=json!("conflict");status["reason"]=json!("已保存修订与原成果身份或正文不一致，当前内容保留。");return Ok(status);
        }
        if let Some(review)=model["artifactReviews"].as_array().into_iter().flatten().rev().find(|review|review["artifactFingerprint"]==report["artifactFingerprint"]) {
            if review["decision"]=="accepted"&&review["target"]["kind"]=="journal-club"&&review["target"]["id"]==run["id"]&&review["receipt"]["contentFingerprint"]==fingerprint(&report["text"]) {
                status["state"]=json!("adopted");status["review"]=review.clone();
            }else if matches!(text(review,"decision"),"rejected"|"continue-requested"|"accepted") {status["state"]=json!("conflict");status["reason"]=json!("原成果已有其他审核决定，保留已保存修订并重新核对。");}
        }
        Ok(status)
    }
    fn club_get(&self, args: &Value) -> CoreResult<Value> {
        self.club_workspace(args)?;
        let id = required(args, "id")?;
        let (mut run, mut list) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            (load_run(&db, id)?, steps(&db, id)?)
        };
        if run["workspaceId"] != args["workspaceId"] {
            return Err("组会记录属于另一工作区。".into());
        }
        for step in &mut list {
            step["nextAction"] = json!(self.club_action(&run, step)?);
            let model=self.club_model(&run,step)?;
            step["active"]=model.as_ref().map(|model|model["active"].clone()).unwrap_or(json!(false));
            step["activityUnknown"]=json!(model.as_ref().is_some_and(|model|!model["active"].is_boolean()));
            step["unconfirmedToolCalls"]=json!(model.as_ref().map(unconfirmed_tools).transpose()?.unwrap_or(0));
            step["checkpoint"]=json!({"inputFingerprint":input_fingerprint(&run,step),"sourceFingerprint":fingerprint(&stable(&step["context"]["sources"])),"modelRunId":step["modelRunId"],"sourceModelRunId":step["sourceModelRunId"],"resultFingerprint":step["resultFingerprint"],"resultSaved":step["sourceModelRunId"].is_string(),"modelResponseSaved":model.as_ref().is_some_and(|model| model["state"]!="running"&&model["result"]["text"].is_string()),"resultHandoff":step["nextAction"]=="persist-existing"&&model.as_ref().is_some_and(|model|model["state"]=="running")});
            if step["nextAction"] == "needs-attention" && step["state"] == "claimed" {
                step["state"] = json!("needs-attention");
            }
        }
        run["coverage"] = coverage(&run, &list);
        run["active"]=if list.iter().any(|step|step["active"]==true){json!(true)}else if list.iter().any(|step|step["activityUnknown"]==true){Value::Null}else{json!(false)};
        run["executionState"]=json!(if run["active"]==true {"active"} else if run["active"].is_null()||list.iter().any(|step|step["nextAction"]=="needs-attention") {"interrupted"} else if run["state"]=="running" {"ready"} else {text(&run,"state")});
        run["reportPersistence"]=self.club_report_status(&run)?;
        run["sourceChanges"]=self.club_source_changes(&run,&list);
        if run["recoveryBudget"].is_object() {
            let reservations=run["recoveryBudget"]["reservations"].as_array().cloned().unwrap_or_default();
            run["recoveryBudget"]["preparedInputCharacters"]=json!(reservations.iter().map(|item|item["preparedInputCharacters"].as_u64().unwrap_or(0)).sum::<u64>());
            run["recoveryBudget"]["reservedAttempts"]=json!(reservations.len());
            run["recoveryBudget"]["actualTokens"]=Value::Null;run["recoveryBudget"]["cost"]=Value::Null;
        }
        run["steps"] = json!(list);
        Ok(json!({"run":run}))
    }
    fn club_deck_save(&self, args: &Value) -> CoreResult<Value> {
        self.club_workspace(args)?;
        if args["confirmed"] != true || !args["expectedRevision"].is_u64() || !args["expectedUpdatedAt"].is_string() {
            return Err("保存组会页计划需要确认及当前运行版本。".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| err("组会页计划事务", e))?;
        let mut run = load_run(&tx, required(args, "runId")?)?;
        if run["workspaceId"] != args["workspaceId"] || run["revision"] != args["expectedRevision"] || run["updatedAt"] != args["expectedUpdatedAt"] {
            return Err("组会记录已变化，页计划未覆盖当前记录。".into());
        }
        if !matches!(text(&run, "state"), "completed" | "partial") || !run["report"].is_object() {
            return Err("请先保存组会报告，再审核页计划。".into());
        }
        let mut plan = args["plan"].clone();
        size(&plan, MAX_RECORD / 2)?;
        let pages = plan["pages"].as_array().filter(|pages| !pages.is_empty() && pages.len() <= 30).ok_or("页计划需要1至30页。")?;
        if plan["formatVersion"] != 1 || plan["runId"] != run["id"] || plan["workspaceId"] != run["workspaceId"] || pages[0]["kind"] != "cover" {
            return Err("页计划版本、封面或运行身份不一致。".into());
        }
        let list = steps(&tx, text(&run, "id"))?;
        let references = list.iter().filter(|step| step["state"] == "completed" && (step["kind"] == "read" || step["context"]["figureRecommendationPlan"].is_object())).flat_map(|step| step["coverage"]["providedReferences"].as_array().into_iter().flatten()).filter_map(Value::as_str).collect::<HashSet<_>>();
        let mut ids = HashSet::new();
        for (index, page) in pages.iter().enumerate() {
            if !ids.insert(required(page, "id")?) || !matches!(text(page, "kind"), "cover" | "text" | "figure") || index > 0 && page["kind"] == "cover"
                || text(page, "title").trim().is_empty() || text(page, "title").chars().count() > 300
                || !page["body"].is_string() || text(page, "body").chars().count() > 12000 || !page["caption"].is_string()
                || text(page, "caption").chars().count() > 500 {
                return Err("页计划包含无效、重复或超长页面。".into());
            }
            if page["sourceReferences"].as_array().ok_or("页面来源引用必须为列表。")?.iter().any(|id| id.as_str().is_none_or(|id| !references.contains(id))) {
                return Err("页计划包含未取得的原文引用。".into());
            }
            if page["figure"].is_object() {
                if page["kind"] != "figure" { return Err("图资产只能绑定图页。".into()); }
                let image = &page["figure"];
                let candidate = run["figures"].as_array().into_iter().flatten().find(|candidate| candidate["id"] == image["candidateId"]).ok_or("图片不属于当前组会。")?;
                let asset = &candidate["assetRef"];
                if !asset.is_object() || asset["runId"] != run["id"] || asset["id"] != image["assetId"] || asset["sha256"] != image["sha256"]
                    || asset["width"] != image["width"] || asset["height"] != image["height"] || asset["mime"] != image["mime"]
                    || ["paperId", "attachmentKey", "sourceSha256", "page", "figureNumber"].iter().any(|key| candidate[key] != image[key])
                    || !deck_crop_matches(&candidate["crop"], &image["crop"]) {
                    return Err("页计划的附件版本、物理页、裁剪或图资产身份已变化。".into());
                }
            } else if page["kind"] == "figure" && page["imageSkipped"] != true {
                return Err("缺失图片需要明确跳过，或重新选择已核图资产。".into());
            }
        }
        let mut history = run["deckHistory"].as_array().cloned().unwrap_or_default();
        if let Some(previous) = run.get("deckPlan").filter(|plan| plan.is_object()) {
            if history.len() >= 50 { return Err("页计划历史已达上限，旧稿保留。".into()); }
            history.push(previous.clone());
        }
        bump(&mut run);
        plan["baseRevision"] = run["revision"].clone();
        plan["reviewedAt"] = json!(now());
        run["deckPlan"] = plan;
        run["deckHistory"] = json!(history);
        store_run(&tx, &run)?;
        tx.commit().map_err(|e| err("组会页计划保存", e))?;
        drop(db);
        self.club_get(&json!({"workspaceId": args["workspaceId"], "id": args["runId"]}))
    }
    fn club_report_save(&self, args: &Value) -> CoreResult<Value> {
        self.club_workspace(args)?;
        size(args, MAX_RECORD)?;
        if args["confirmed"] != true || args.as_object().is_none_or(|fields|fields.keys().any(|key|!["workspaceId","id","expectedRevision","expectedUpdatedAt","modelRunId","artifactFingerprint","confirmed"].contains(&key.as_str()))) {return Err("组会成果保存需要明确审核和支持的参数。".into());}
        let mut db=self.db.lock().map_err(|_|"SQLite锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("组会成果采用事务",e))?;
        let mut run=load_run(&tx,required(args,"id")?)?;
        let raw:String=tx.query_row("SELECT data FROM model_runs WHERE id=?1",[required(args,"modelRunId")?],|row|row.get(0)).map_err(|e|err("组会候选档案读取",e))?;
        let model:Value=serde_json::from_str(&raw).map_err(|e|err("组会候选档案",e))?;
        if run["workspaceId"]!=args["workspaceId"]||model["workspaceId"]!=run["workspaceId"]||model["state"]!="completed"||model["origin"]["module"]!="journal-club"||model["origin"]["objectId"]!=run["id"]||model["origin"]["projectId"]!=run["request"]["projectId"] {return Err("组会候选与当前工作区、项目或汇报对象不同。".into());}
        let artifact=model["result"]["artifacts"].as_array().into_iter().flatten().find(|artifact|artifact["fingerprint"]==args["artifactFingerprint"]&&artifact["kind"]=="journal-club").ok_or("没有找到对应的完整组会候选。")?;
        crate::business_tools::validate_artifact(artifact,&model)?;
        crate::business_tools::validate_research_data(artifact,&model)?;
        if run["reviewedReport"]["sourceModelRunId"]==model["id"]&&run["reviewedReport"]["artifactFingerprint"]==artifact["fingerprint"] {
            tx.commit().map_err(|e|err("组会成果重取提交",e))?;drop(db);
            let mut saved=self.club_get(&json!({"workspaceId":args["workspaceId"],"id":run["id"]}))?;saved["localSaved"]=json!(true);saved["reused"]=json!(true);return Ok(saved);
        }
        if run["revision"]!=args["expectedRevision"]||run["updatedAt"]!=args["expectedUpdatedAt"] {return Err("组会报告已变化，请重新读取并审核。".into());}
        if !matches!(text(&run,"state"),"completed"|"partial")||!run["report"].is_object() {return Err("请先完成原组会工作流，再采用报告修订。".into());}
        let grant=&model["request"]["businessTools"]["object"];
        if grant["kind"]!="journal-club"||grant["id"]!=run["id"]||grant["expectedVersion"]!=run["revision"]||grant["expectedUpdatedAt"]!=run["updatedAt"] {return Err("候选没有绑定本次报告的冻结版本，请重新准备任务。".into());}
        if model["artifactReviews"].as_array().into_iter().flatten().rev().find(|review|review["artifactFingerprint"]==artifact["fingerprint"]).is_some_and(|review|matches!(text(review,"decision"),"rejected"|"continue-requested")) {return Err("候选已拒绝或要求继续修改，不能采用旧成果。".into());}
        let sections=&artifact["data"]["sections"];
        let figures=run["figures"].as_array().into_iter().flatten().map(|figure|&figure["id"]).collect::<Vec<_>>();
        let references=artifact["sources"].as_array().into_iter().flatten().filter(|source|source["verification"]=="retrieved").map(|source|&source["id"]).collect::<Vec<_>>();
        for section in sections.as_array().unwrap() {
            if section["figureIds"].as_array().unwrap().iter().any(|id|!figures.contains(&id))||section["sourceReferences"].as_array().unwrap().iter().any(|id|!references.contains(&id)) {return Err("组会修订包含未实际取得的图片或来源。".into());}
        }
        let ordered=SECTION_IDS.iter().map(|id|sections.as_array().unwrap().iter().find(|section|section["id"]==*id).unwrap()).collect::<Vec<_>>();
        let content=ordered.iter().map(|section|format!("## {}\n\n{}",text(section,"title"),text(section,"text"))).collect::<Vec<_>>().join("\n\n");
        if artifact["data"]["content"]!=content {return Err("完整汇报正文与九节内容不一致，未采用。".into());}
        let list=steps(&tx,text(&run,"id"))?;
        let report=json!({"title":artifact["data"]["title"],"text":content,"sections":ordered,"sourceModelRunId":model["id"],"artifactFingerprint":artifact["fingerprint"],"originalReportFingerprint":crate::model_runs::fingerprint(&run["report"]),"coverage":coverage(&run,&list),"reviewedAt":now()});
        let mut history=run["reportAdoptions"].as_array().cloned().unwrap_or_default();
        if history.len()>=100 {return Err("组会修订历史已达上限，原报告保留。".into());}
        history.push(report.clone());run["reportAdoptions"]=json!(history);run["reviewedReport"]=report;
        run["revision"]=json!(run["revision"].as_u64().unwrap()+1);run["updatedAt"]=json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos,true));
        store_run(&tx,&run)?;tx.commit().map_err(|e|err("组会成果采用提交",e))?;
        drop(db);
        let mut saved=self.club_get(&json!({"workspaceId":args["workspaceId"],"id":run["id"]}))?;
        saved["localSaved"]=json!(true);saved["reused"]=json!(false);Ok(saved)
    }
    fn club_reprepare(&self,args:&Value)->CoreResult<Value> {
        self.club_workspace(args)?;
        if args["confirmed"]!=true||!args["expectedRevision"].is_u64() {return Err("重新准备变化资料需要明确确认及当前任务版本。".into());}
        let (mut run,list)={let db=self.db.lock().map_err(|_|"SQLite锁失效")?;(load_run(&db,required(args,"id")?)?,steps(&db,text(args,"id"))?)};
        if run["workspaceId"]!=args["workspaceId"] {return Err("重新准备属于另一工作区。".into());}
        check_revisions(args,&run,None)?;
        if run["state"]=="cancelled"&&args["resumeCancelled"]!=true {return Err("已取消任务需要明确恢复授权；原成果保留。".into());}
        self.model_pending_guard()?;
        for step in &list {if self.club_model(&run,step)?.is_some_and(|model|model["active"]!=false) {return Err("仍有活动或活动状态未知的模型尝试，未重新准备资料。".into());}}
        check_recovery_capacity(&run)?;
        let prepared=self.club_prepare(&run["request"])?["prepared"].clone();
        if prepared["canRun"]!=true {return Err("变化后的资料仍不可读，旧任务与成果保留。".into());}
        let fresh=prepared["steps"].as_array().ok_or("新资料缺少步骤。")?;
        if fresh.len()!=list.len()||!fresh.iter().zip(&list).all(|(new,old)|new["id"]==old["id"]&&new["kind"]==old["kind"]) {return Err("资料变化改变了阅读分组，当前局部恢复不支持改变步骤集合；请另准备新任务，旧步骤及成果保留。".into());}
        let skill_changed=prepared["skill"]!=run["skill"];
        let mut changed=list.iter().zip(fresh).filter(|(old,new)|old["kind"]=="read"&&(skill_changed||old["prompt"]!=new["prompt"]||stable(&old["context"])!=stable(&new["context"]))).map(|(old,_)|old["id"].clone()).collect::<Vec<_>>();
        if changed.is_empty() {let mut saved=self.club_get(args)?;saved["reused"]=json!(true);saved["repreparedStepIds"]=json!([]);return Ok(saved);}
        changed.push(json!("synthesis"));
        let mut updated=Vec::new();
        for (old,new) in list.iter().zip(fresh) {
            if !changed.contains(&old["id"]) {continue;}
            let mut step=old.clone();reset_step(&run,&mut step,"来源或专项配置变化，仅重新准备直接步骤及依赖综合")?;
            for key in ["prompt","context","purpose","sectionIds"] {step[key]=new[key].clone();}
            step["coverage"]=new["coverage"].clone();updated.push(step);
        }
        let mut history=run["inputRevisions"].as_array().cloned().unwrap_or_default();
        if history.len()>=100 {return Err("任务资料版本历史已达上限，原成果保留。".into());}
        history.push(json!({"preparedFingerprint":run["preparedFingerprint"],"newPreparedFingerprint":prepared["fingerprint"],"stepIds":changed,"changedAt":now()}));run["inputRevisions"]=json!(history);
        if run["report"].is_object()||run["reviewedReport"].is_object() {
            let mut reports=run["reportHistory"].as_array().cloned().unwrap_or_default();
            reports.push(json!({"preparedFingerprint":run["preparedFingerprint"],"report":run["report"],"reviewedReport":run["reviewedReport"],"reportAdoptions":run["reportAdoptions"],"figures":run["figures"],"selections":run["selections"],"reason":"资料变化后的旧成果","savedAt":now()}));run["reportHistory"]=json!(reports);
        }
        let changed_papers=updated.iter().filter(|step|step["kind"]=="read").map(|step|step["paperId"].clone()).collect::<Vec<_>>();
        for source in run["papers"].as_array_mut().ok_or("原资料列表损坏。")? {if changed_papers.contains(&source["paperId"]) {if let Some(new)=prepared["papers"].as_array().into_iter().flatten().find(|new|new["paperId"]==source["paperId"]) {*source=new.clone();}}}
        run["skill"]=prepared["skill"].clone();run["preparedFingerprint"]=prepared["fingerprint"].clone();run["figures"]=prepared["figures"].clone();run["issues"]=prepared["issues"].clone();run["assetsReady"]=json!(false);run["selections"]=json!([]);
        for key in ["report","reviewedReport"] {run[key]=Value::Null;}run.as_object_mut().unwrap().remove("reportAdoptions");
        run["state"]=json!("prepared");bump(&mut run);
        {
            let mut db=self.db.lock().map_err(|_|"SQLite锁失效")?;let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("变化资料保存事务",e))?;
            let current=load_run(&tx,text(&run,"id"))?;check_revisions(args,&current,None)?;
            for step in &updated {store_step(&tx,step)?;}store_run(&tx,&run)?;tx.commit().map_err(|e|err("变化资料保存",e))?;
        }
        let mut saved=self.club_complete_assets(args,false)?;saved["repreparedStepIds"]=json!(changed);saved["modelCalls"]=json!(0);Ok(saved)
    }
    fn club_report_recover(&self,args:&Value)->CoreResult<Value> {
        self.club_workspace(args)?;
        if args["confirmed"]!=true||!args["expectedRevision"].is_u64() {return Err("补登记采用需要明确确认及当前报告版本。".into());}
        let run={let db=self.db.lock().map_err(|_|"SQLite锁失效")?;load_run(&db,required(args,"id")?)?};
        if run["workspaceId"]!=args["workspaceId"] {return Err("恢复报告属于另一工作区。".into());}
        check_revisions(args,&run,None)?;
        let status=self.club_report_status(&run)?;
        if status["state"]=="adopted" {let mut saved=self.club_get(args)?;saved["reused"]=json!(true);saved["localSaved"]=json!(true);return Ok(saved);}
        if status["state"]!="adoption-pending" {return Err(status["reason"].as_str().unwrap_or("本汇报没有可补登记的已保存修订。").into());}
        let list={let db=self.db.lock().map_err(|_|"SQLite锁失效")?;steps(&db,text(&run,"id"))?};
        if !self.club_source_changes(&run,&list).as_array().is_some_and(|items|items.is_empty()) {return Err("报告来源或配置已变化/未能核验，已保存正文保留；本次未自动登记采用。".into());}
        let model=self.call("model.runs.get",json!({"workspaceId":args["workspaceId"],"id":status["modelRunId"]}))?["run"].clone();
        if model["active"]!=false {return Err("原模型活动状态尚未确认结束，未继续登记。".into());}
        let reviewed=self.call("model.runs.artifact.review",json!({"workspaceId":args["workspaceId"],"id":model["id"],"expectedRevision":model["revision"],"artifactFingerprint":status["artifactFingerprint"],"decision":"accepted","confirmed":true,"target":{"kind":"journal-club","id":run["id"],"expectedRevision":run["revision"],"expectedUpdatedAt":run["updatedAt"]}}))?;
        let mut saved=self.club_get(args)?;saved["localSaved"]=json!(true);saved["reused"]=reviewed["reused"].clone();Ok(saved)
    }
    fn club_list(&self, args: &Value) -> CoreResult<Value> {
        self.club_workspace(args)?;
        let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let limit = args["limit"].as_u64().unwrap_or(30).clamp(1, 100);
        let mut q=db.prepare("SELECT id FROM journal_club_runs WHERE workspace_id=?1 ORDER BY updated_at DESC,id DESC LIMIT ?2").map_err(|e|err("组会历史",e))?;
        let ids = q
            .query_map(params![text(args, "workspaceId"), limit], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| err("组会历史", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| err("组会历史", e))?;
        let items=ids.iter().map(|id|load_run(&db,id).map(|run|json!({"id":run["id"],"state":run["state"],"createdAt":run["createdAt"],"updatedAt":run["updatedAt"],"focus":run["request"]["focus"],"paperCount":run["papers"].as_array().map(Vec::len).unwrap_or(0),"hasReport":run["report"].is_object()}))).collect::<CoreResult<Vec<_>>>()?;
        Ok(json!({"items":items}))
    }
    fn club_claim(&self, args: &Value) -> CoreResult<Value> {
        self.club_workspace(args)?;
        let run_id = required(args, "runId")?;
        let step_id = required(args, "stepId")?;
        let (mut run, list) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            (load_run(&db, run_id)?, steps(&db, run_id)?)
        };
        if run["workspaceId"] != args["workspaceId"] {
            return Err("组会步骤属于另一工作区。".into());
        }
        let mut step = list
            .iter()
            .find(|step| step["id"] == step_id)
            .cloned()
            .ok_or("没有找到组会步骤。")?;
        check_revisions(args,&run,Some(&step))?;
        let action = self.club_action(&run, &step)?;
        if action != "generate" {
            return Ok(
                json!({"runId":run_id,"step":step,"modelRunId":step["modelRunId"],"nextAction":action}),
            );
        }
        self.model_pending_guard()?;
        if list.iter().any(|other|other["ordinal"].as_u64()<step["ordinal"].as_u64()&&!matches!(text(other,"state"),"completed"|"failed"|"cancelled")) {return Err("前一步尚未核对完成，未启动下一步骤。".into());}
        if step["kind"] == "synthesis" {
            if self.club_source_changes(&run,&list).as_array().is_none_or(|items|!items.is_empty()) {return Err("综合依赖的资料或配置已变化/未能核验，请重新准备受影响步骤，旧阅读结果保留。".into());}
            if list.iter().any(|item| {
                item["kind"] == "read"
                    && !matches!(text(item, "state"), "completed" | "failed" | "cancelled")
            }) {
                return Err("逐章节阅读尚未结束，不能生成综合汇报。".into());
            }
            if step["state"] == "ready" {
                let (prompt, context) = synthesis_request(&run, &list)?;
                step["prompt"] = json!(prompt);
                step["coverage"]["plannedCharacters"] = context["characters"].clone();
                step["context"] = context;
            }
        } else {
            let source = run["papers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|paper| paper["paperId"] == step["paperId"])
                .ok_or("步骤文献来源丢失。")?;
            let current = self.club_document(source)?;
            if stable(&current["sourceSnapshot"]) != stable(&source["sourceSnapshot"])
                || current["index"]["fingerprint"] != source["index"]["fingerprint"]
            {
                return Err("待阅读文献来源已变化，请重新准备本篇与依赖综合；旧任务和成果保留。".into());
            }
        }
        reserve_input(&mut run,&step)?;
        step["state"] = json!("claimed");
        step["revision"] = json!(step["revision"].as_u64().unwrap_or(0) + 1);
        run["state"] = json!("running");
        bump(&mut run);
        {
            let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            save_update(&mut db, &run, &step)?;
        }
        let mut request = run["generation"].as_object().cloned().unwrap_or_default();
        for (key, value) in [
            ("requestId", step["modelRunId"].clone()),
            ("prompt", step["prompt"].clone()),
            ("context", step["context"].clone()),
            ("purpose", step["purpose"].clone()),
            ("route", run["route"].clone()),
            ("cwd", run["cwd"].clone()),
            ("cwdAudit", run["cwdAudit"].clone()),
            ("generationSelection", run["generationSelection"].clone()),
            ("configurationSource", run["configurationSource"].clone()),
            ("generationPrepared", json!(true)),
            ("preparedWorkspaceId", run["workspaceId"].clone()),
            ("conversation", json!("fresh")),
            (
                "origin",
                json!({"module":"journal-club","objectId":run_id,"projectId":run["request"]["projectId"],"cwd":run["cwd"]}),
            ),
        ] {
            request.insert(key.into(), value);
        }
        Ok(
            json!({"runId":run_id,"step":step,"modelRunId":step["modelRunId"],"nextAction":"generate","request":request}),
        )
    }
    fn club_record(&self, args: &Value) -> CoreResult<Value> {
        if args.as_object().is_none_or(|object| {
            object.keys().any(|key| {
                !["workspaceId", "runId", "stepId", "modelRunId", "expectedRevision", "expectedStepRevision"].contains(&key.as_str())
            })
        }) {
            return Err("组会登记只接受已保存模型任务身份，不接受外部回答正文。".into());
        }
        self.club_workspace(args)?;
        let run_id = required(args, "runId")?;
        let step_id = required(args, "stepId")?;
        let (mut run, list) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            (load_run(&db, run_id)?, steps(&db, run_id)?)
        };
        let mut step = list
            .iter()
            .find(|step| step["id"] == step_id)
            .cloned()
            .ok_or("没有找到组会步骤。")?;
        if run["workspaceId"] != args["workspaceId"] || step["modelRunId"] != args["modelRunId"] {
            return Err("模型结果不属于该组会步骤。".into());
        }
        check_revisions(args,&run,Some(&step))?;
        if matches!(text(&step, "state"), "completed" | "failed" | "cancelled") {
            return Ok(
                json!({"run":self.club_get(&json!({"workspaceId":args["workspaceId"],"id":run_id}))?["run"],"step":step,"nextAction":"none","reused":true}),
            );
        }
        let model = self
            .club_model(&run, &step)?
            .ok_or("子模型任务尚未登记，没有可保存的回答。")?;
        if unconfirmed_tools(&model)?>0 {return Err("原模型有工具结果待核对，已保存回答保留；请先对账或明确重新运行新尝试。".into());}
        if model["state"] == "running" {
            return Ok(
                json!({"run":self.club_get(&json!({"workspaceId":args["workspaceId"],"id":run_id}))?["run"],"step":step,"nextAction":self.club_action(&run,&step)?}),
            );
        }
        step["sourceModelRunId"] = model["id"].clone();
        step["resultFingerprint"] = json!(fingerprint(&model["result"]));
        step["resultText"] = model["result"]["text"].clone();
        step["error"] = model["error"].clone();
        step["evidenceReceipt"] = model["result"]["evidenceReceipt"].clone();
        step["state"] = json!(match text(&model, "state") {
            "completed" => "completed",
            "cancelled" => "cancelled",
            _ => "failed",
        });
        if model["toolReconciliations"].as_array().into_iter().flatten().any(|receipt|receipt["state"]=="failed") {
            step["state"]=json!("failed");step["error"]=json!({"category":"source-read","message":"原工具调用结果未知；恢复后的只读对账失败，已保存模型结果保留。"});
        }
        step["coverage"] = step_coverage(&step, &model["result"]["evidenceReceipt"]);
        if step["kind"] == "synthesis" && step["state"] == "completed" {
            let report_steps = list
                .iter()
                .map(|item| {
                    if item["id"] == step["id"] {
                        step.clone()
                    } else {
                        item.clone()
                    }
                })
                .collect::<Vec<_>>();
            match parse_report(text(&model["result"], "text"), &run, &report_steps) {
                Ok(mut report) => {
                    let report_coverage = coverage(&run, &report_steps);
                    report["sourceModelRunId"] = model["id"].clone();
                    if let Some(recommendations) = report["figureRecommendations"].as_array_mut() {
                        for recommendation in recommendations {
                            recommendation["sourceModelRunId"] = model["id"].clone();
                        }
                    }
                    report["coverage"] = report_coverage.clone();
                    run["report"] = report;
                    if run["state"] != "cancelled" {
                        run["state"] = json!(if report_coverage["partial"] == true {
                            "partial"
                        } else {
                            "completed"
                        });
                    }
                }
                Err(message) => {
                    step["state"] = json!("failed");
                    step["error"] = json!(message);
                    if run["state"] != "cancelled" {
                        run["state"] = json!("needs-attention");
                    }
                }
            }
        }
        step["revision"] = json!(step["revision"].as_u64().unwrap_or(0) + 1);
        bump(&mut run);
        {
            let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            save_update(&mut db, &run, &step)?;
        }
        Ok(
            json!({"run":self.club_get(&json!({"workspaceId":args["workspaceId"],"id":run_id}))?["run"],"step":step,"nextAction":"none"}),
        )
    }
    fn club_retry(&self, args: &Value) -> CoreResult<Value> {
        self.club_workspace(args)?;
        if args["confirmed"] != true {
            return Err("重新生成需明确确认，原结果保留。".into());
        }
        let run_id = required(args, "runId")?;
        let step_id = required(args, "stepId")?;
        let (mut run, list) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            (load_run(&db, run_id)?, steps(&db, run_id)?)
        };
        let mut step = list
            .iter()
            .find(|step| step["id"] == step_id)
            .cloned()
            .ok_or("没有找到组会步骤。")?;
        if run["workspaceId"] != args["workspaceId"] {
            return Err("重试属于另一工作区。".into());
        }
        check_revisions(args,&run,Some(&step))?;
        if run["state"]=="cancelled"&&args["resumeCancelled"]!=true {return Err("本任务已明确停止，继续新尝试需要明确恢复已取消任务。".into());}
        if step["kind"] == "read" {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let mut frozen = run["report"].is_object();
            for synthesis in list.iter().filter(|item| item["kind"] == "synthesis") {
                frozen |= !synthesis["context"].is_null()
                    || matches!(text(synthesis, "state"), "claimed" | "completed" | "failed")
                    || synthesis["sourceModelRunId"].is_string()
                    || synthesis["attempt"].as_u64().is_some_and(|attempt| attempt > 1)
                    || synthesis["attempts"].as_array().is_some_and(|attempts| !attempts.is_empty());
                if !frozen {
                    frozen = db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM model_runs WHERE id=?1)",
                        [text(synthesis, "modelRunId")],
                        |row| row.get::<_, bool>(0),
                    ).map_err(|e| err("综合模型档案核验", e))?;
                }
            }
            if frozen {
                return Err("本次综合输入已冻结，请保留原链并准备新的汇报；旧阅读与综合结果没有覆盖。".into());
            }
        }
        let model = self.club_model(&run, &step)?;
        let unknown=step["state"]=="claimed"&&args["resultUnknownConfirmed"]==true;
        if !matches!(text(&step,"state"),"failed"|"cancelled")&&!unknown
            || model.as_ref().is_some_and(|model|model["active"]!=false)
            || model.as_ref().is_some_and(|model|model["state"]=="running")&&!unknown {
            return Err("结果状态尚未确认，不能自动重复推理。".into());
        }
        self.model_pending_guard()?;
        if self.club_source_changes(&run,&list).as_array().into_iter().flatten().any(|change|change["stepIds"].as_array().is_some_and(|ids|ids.contains(&step["id"]))||text(change,"kind").starts_with("configuration")) {return Err("此步骤的资料或配置已变化，请只重新准备受影响步骤，旧成果保留。".into());}
        check_recovery_capacity(&run)?;
        reset_step(&run,&mut step,if unknown {"明确确认结果未知后新建尝试"}else{"明确重试失败或取消步骤"})?;
        let mut resumed=vec![step.clone()];
        if run["state"]=="cancelled"&&args["resumeCancelled"]==true {
            for old in list.iter().filter(|old|old["id"]!=step["id"]&&old["state"]=="cancelled"&&old["sourceModelRunId"].is_null()) {
                if self.club_model(&run,old)?.is_none() {let mut next=old.clone();reset_step(&run,&mut next,"明确恢复任务时重新准备未启动的取消步骤")?;resumed.push(next);}
            }
        }
        run["state"] = json!("prepared");
        bump(&mut run);
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        save_updates(&mut db, &run, &resumed)?;
        drop(db);
        Ok(
            json!({"run":self.club_get(&json!({"workspaceId":args["workspaceId"],"id":run_id}))?["run"],"step":step,"nextAction":"generate"}),
        )
    }
    fn club_cancel(&self, args: &Value) -> CoreResult<Value> {
        self.club_workspace(args)?;
        let id = required(args, "runId")?;
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("组会取消登记", e))?;
        let mut run = load_run(&tx, id)?;
        if run["workspaceId"] != args["workspaceId"] {
            return Err("取消属于另一工作区。".into());
        }
        for mut step in steps(&tx, id)? {
            if step["state"] == "ready" {
                step["state"] = json!("cancelled");
                step["revision"] = json!(step["revision"].as_u64().unwrap_or(0) + 1);
                store_step(&tx, &step)?;
            }
        }
        run["state"] = json!("cancelled");
        bump(&mut run);
        store_run(&tx, &run)?;
        tx.commit().map_err(|e| err("组会取消登记", e))?;
        drop(db);
        Ok(
            json!({"run":self.club_get(&json!({"workspaceId":args["workspaceId"],"id":id}))?["run"]}),
        )
    }
}
