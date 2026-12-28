//! Shared staged analysis. Parents live in a namespaced settings envelope; every answer
//! is the immutable result of an existing ModelRun, never a caller-supplied text outcome.
use crate::{err, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::HashSet;
#[path = "context_analysis_sources.rs"]
mod sources;
#[cfg(test)]
#[path = "context_analysis_tests.rs"]
mod tests;

const PREFIX: &str = "context-analysis:";
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_STEPS: usize = 512;
fn fingerprint(value: &Value) -> String {
    crate::model_runs::fingerprint(value)
}
fn size(value: &Value) -> CoreResult<()> {
    if value.to_string().len() > MAX_BYTES {
        return Err("分段分析超过 16MB 保存上限，请缩小资料范围；原结果保留。".into());
    }
    Ok(())
}
fn required<'a>(args: &'a Value, field: &str) -> CoreResult<&'a str> {
    let value = text(args, field);
    if !crate::reading::valid_id(value) {
        return Err(format!("分段分析 {field} 标识无效。"));
    }
    Ok(value)
}
fn list(run: &Value) -> CoreResult<&Vec<Value>> {
    run["steps"]
        .as_array()
        .ok_or_else(|| "分段步骤列表损坏。".into())
}
fn step_index(run: &Value, id: &str) -> CoreResult<usize> {
    list(run)?
        .iter()
        .position(|step| step["id"] == id)
        .ok_or_else(|| "没有找到分段步骤。".into())
}
fn bump(run: &mut Value) {
    run["revision"] = json!(run["revision"].as_u64().unwrap_or(0) + 1);
    run["updatedAt"] = json!(now());
}
fn load(db: &Connection, id: &str) -> CoreResult<(Value, String)> {
    let raw: String = db
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [format!("{PREFIX}{id}")],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| err("分段分析读取", e))?
        .ok_or("没有找到分段分析记录。")?;
    let run: Value =
        serde_json::from_str(&raw).map_err(|e| err("分段分析记录损坏，原件保留", e))?;
    validate_envelope(&run, id)?;
    validate_models(db, &run)?;
    Ok((run, raw))
}
fn validate_envelope(run: &Value, id: &str) -> CoreResult<()> {
    size(run)?;
    if run["formatVersion"] != 1
        || run["id"] != id
        || !crate::workspaces::valid_workspace_id(text(run, "workspaceId"))
        || run["revision"]
            .as_u64()
            .is_none_or(|revision| revision == 0)
        || !matches!(
            text(run, "state"),
            "prepared" | "running" | "completed" | "partial" | "cancelled" | "needs-attention"
        )
        || run["requestFingerprint"] != fingerprint(&run["frozenInput"])
        || run["planFingerprint"] != run["frozenInput"]["preparedFingerprint"]
        || run["frozenInput"]["sourcesFingerprint"] != fingerprint(&run["sources"])
        || run["frozenInput"]["scopeStateFingerprint"] != fingerprint(&run["scopeState"])
        || run["scope"] != run["request"]["scope"]
        || run["question"] != run["request"]["question"]
    {
        return Err("分段分析版本、身份或冻结请求不一致，原记录保留。".into());
    }
    for key in [
        "request",
        "origin",
        "route",
        "generation",
        "generationSelection",
        "configurationSource",
        "cwd",
        "cwdAudit",
    ] {
        if run[key] != run["frozenInput"][key] {
            return Err(format!("分段分析冻结字段 {key} 不一致，原记录保留。"));
        }
    }
    let mut ids = HashSet::new();
    let mut models = HashSet::new();
    if list(run)?.is_empty() || list(run)?.len() > MAX_STEPS {
        return Err("分段分析步骤数量无效。".into());
    }
    for step in list(run)? {
        required(step, "id")?;
        required(step, "modelRunId")?;
        if step["runId"] != run["id"]
            || !(step["sourceModelRunId"].is_null() || step["sourceModelRunId"].is_string())
            || !ids.insert(text(step, "id"))
            || !models.insert(text(step, "modelRunId"))
            || step["attempt"].as_u64().is_none_or(|value| value == 0)
            || !matches!(text(step, "kind"), "read" | "reduce" | "synthesis")
            || !matches!(
                text(step, "state"),
                "ready" | "claimed" | "completed" | "failed" | "cancelled"
            )
        {
            return Err("分段分析步骤身份或状态不一致。".into());
        }
        let attempt = step["attempt"].as_u64().ok_or("步骤尝试版本损坏。")?;
        if step["modelRunId"] != format!("{id}-{}-a{attempt}", text(step, "id"))
            || step["attempts"]
                .as_array()
                .is_none_or(|history| history.len() + 1 != attempt as usize)
        {
            return Err("分析尝试历史或模型 ID 不一致。".into());
        }
        if (step["state"] == "claimed" || step["sourceModelRunId"].is_string())
            && step["requestFingerprint"]
                != fingerprint(
                    &json!({"prompt":step["prompt"],"context":step["context"],"modelRunId":step["modelRunId"],"attempt":step["attempt"]}),
                )
        {
            return Err("分段分析已领取请求指纹不一致。".into());
        }
        for (index, history) in step["attempts"]
            .as_array()
            .ok_or("原尝试历史损坏。")?
            .iter()
            .enumerate()
        {
            if history["attempt"] != index + 1
                || !matches!(text(history, "state"), "failed" | "cancelled")
                || !history["sourceModelRunId"].is_string()
                || history["requestFingerprint"]
                    != fingerprint(
                        &json!({"prompt":history["prompt"],"context":history["context"],"modelRunId":history["modelRunId"],"attempt":history["attempt"]}),
                    )
            {
                return Err("原尝试历史状态或版本不同。".into());
            }
        }
    }
    validate_initial_plan(run)?;
    validate_integration_plan(run)?;
    let finals = list(run)?
        .iter()
        .filter(|step| step["kind"] == "synthesis")
        .collect::<Vec<_>>();
    if finals.len() != 1 {
        return Err("综合步骤缺失或重复。".into());
    }
    let final_step = finals[0];
    if matches!(text(run, "state"), "completed" | "partial") && final_step["state"] != "completed" {
        return Err("父运行完成状态缺少原综合终态。".into());
    }
    if final_step["state"] == "completed" {
        let expected_state = if coverage(run)["partial"] == true {
            "partial"
        } else {
            "completed"
        };
        if run["state"] != "cancelled" && run["state"] != expected_state {
            return Err("父运行进度与原综合终态不同，原记录保留。".into());
        }
        if run["result"] != final_result(run, final_step) {
            return Err("综合结果与原分析步骤不同，原记录保留。".into());
        }
    } else if !run["result"].is_null() {
        return Err("未完成综合步骤不能保存综合结果。".into());
    }
    Ok(())
}
fn store(db: &Connection, run: &Value, before: Option<&str>) -> CoreResult<()> {
    validate_envelope(run, text(run, "id"))?;
    let serialized = run.to_string();
    let changed = match before {
        Some(before) => db.execute(
            "UPDATE settings SET value=?1,updated_at=?2 WHERE key=?3 AND value=?4",
            params![
                serialized,
                text(run, "updatedAt"),
                format!("{PREFIX}{}", text(run, "id")),
                before
            ],
        ),
        None => db.execute(
            "INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,?3)",
            params![
                format!("{PREFIX}{}", text(run, "id")),
                serialized,
                text(run, "updatedAt")
            ],
        ),
    }
    .map_err(|e| err("分段分析事务保存", e))?;
    if changed != 1 {
        return Err("分段任务已被另一操作更新，请重读当前记录；原结果未覆盖。".into());
    }
    Ok(())
}
fn split(body: &str, limit: usize) -> Vec<(usize, usize, String)> {
    let chars = body.chars().collect::<Vec<_>>();
    let mut output = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let mut end = (start + limit).min(chars.len());
        if end < chars.len() {
            if let Some(boundary) = (start + limit / 2..end)
                .rev()
                .find(|index| matches!(chars[*index], '\n' | '.' | '。' | ';' | '；'))
            {
                end = boundary + 1;
            }
        }
        output.push((start, end, chars[start..end].iter().collect()));
        start = end;
    }
    output
}
fn new_step(id: String, kind: &str, purpose: String, context: Value, prompt: String) -> Value {
    let chars = context["characters"].as_u64().unwrap_or(0);
    json!({"id":id,"kind":kind,"purpose":purpose,"prompt":prompt,"context":context,"sectionIds":[],"state":"ready","revision":1,"attempt":1,"attempts":[],"dependsOn":[],"coverage":{"plannedCharacters":chars,"sentCharacters":null,"omittedCharacters":null,"receiptKnown":false,"complete":false}})
}
fn step_context(request: &Value, items: Vec<Value>, limit: usize) -> Value {
    let chars = items
        .iter()
        .map(|item| text(item, "quote").chars().count())
        .sum::<usize>();
    let references = items
        .iter()
        .map(|item| item["sourceReference"].clone())
        .collect::<Vec<_>>();
    json!({"bundleKind":"context-analysis","scope":request["scope"],"question":request["question"],"items":items,"sourceReferences":references,"characters":chars,"maxCharacters":limit,"partialCoverage":false,"coverage":{"sources":references.len()},"notice":"只使用本次实际发送资料；前序分析结果不是论文原文。引用页码和来源核验状态保持原值。"})
}
fn read_step(request: &Value, items: Vec<Value>, ordinal: usize, limit: usize) -> Value {
    let title = items
        .first()
        .map(|item| text(item, "paperTitle"))
        .unwrap_or("资料")
        .chars()
        .take(140)
        .collect::<String>();
    let references = items
        .iter()
        .map(|item| format!("[{}]", text(item, "reference")))
        .collect::<Vec<_>>()
        .join("、");
    let section_ids = items
        .iter()
        .map(|item| item["sectionId"].clone())
        .filter(|value| value.is_string())
        .collect::<Vec<_>>();
    let source_keys = items
        .iter()
        .map(|item| item["sourceReference"]["sourceKey"].clone())
        .collect::<Vec<_>>();
    let context = step_context(request, items, limit);
    let prompt=format!("分段阅读资料《{title}》，本组按章节和原始顺序保留连续片段。\n研究问题：{}\n只分析本组实际提供的资料，保留原公式、数值和单位，使用 {references} 指向本段来源。说明本组对问题的贡献和仍需其他章节确认的事项；前序或后续未发送内容不算已读取。输出简洁中文阅读记录，建议不超过 2000 字符。",text(request,"question"));
    let mut step = new_step(
        format!("read-{}", ordinal + 1),
        "read",
        format!("分段阅读 · {title}"),
        context,
        prompt,
    );
    step["sectionIds"] = json!(section_ids);
    step["sourceKeys"] = json!(source_keys);
    step["sourceKey"] = step["sourceKeys"][0].clone();
    step
}
fn receipt_coverage(step: &Value, receipt: &Value) -> Value {
    let items = step["context"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let planned = items
        .iter()
        .map(|item| text(item, "quote").chars().count())
        .sum::<usize>();
    let expected = items
        .iter()
        .map(|item| text(item, "reference"))
        .collect::<HashSet<_>>();
    let budget = &receipt["readingBudget"];
    let provided = budget["providedReferences"].as_array();
    let omitted = budget["omittedReferences"].as_array();
    let partial = budget["omittedPassageReferences"].as_array();
    let valid_refs = |entries: Option<&Vec<Value>>| {
        entries.is_some_and(|entries| {
            let mut unique = HashSet::new();
            entries.iter().all(|entry| {
                entry
                    .as_str()
                    .is_some_and(|entry| expected.contains(entry) && unique.insert(entry))
            })
        })
    };
    let provided_set = provided
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<HashSet<_>>();
    let omitted_set = omitted
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<HashSet<_>>();
    let counts = budget["scientificCharacters"]
        .as_u64()
        .zip(budget["omittedCharacters"].as_u64());
    let references_valid = valid_refs(provided)
        && valid_refs(omitted)
        && partial.is_none_or(|values| {
            values.iter().all(|value| {
                value
                    .as_str()
                    .is_some_and(|value| provided_set.contains(value))
            })
        })
        && provided_set.is_disjoint(&omitted_set)
        && provided_set.union(&omitted_set).count() == expected.len();
    let known = references_valid && counts.is_some_and(|(sent, cut)| sent + cut == planned as u64);
    let partial_set = partial
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<HashSet<_>>();
    let complete = known
        && counts == Some((planned as u64, 0))
        && provided_set == expected
        && partial.is_none_or(Vec::is_empty);
    let sorted = |set: &HashSet<&str>| {
        let mut references = set
            .iter()
            .map(|reference| reference.to_string())
            .collect::<Vec<_>>();
        references.sort();
        references
    };
    json!({"plannedCharacters":planned,"sentCharacters":if known{budget["scientificCharacters"].clone()}else{Value::Null},"omittedCharacters":if known{budget["omittedCharacters"].clone()}else{Value::Null},"receiptKnown":known,"complete":complete,"providedReferences":sorted(&provided_set),"omittedReferences":sorted(&omitted_set),"partialReferences":sorted(&partial_set),"sourceReferences":if known{json!(items.iter().filter(|item|provided_set.contains(text(item,"reference"))&&!partial_set.contains(text(item,"reference"))).map(|item|item["sourceReference"].clone()).collect::<Vec<_>>())}else{json!([])}})
}
fn coverage_equal(saved: &Value, derived: &Value) -> bool {
    let normalize = |value: &Value| {
        let mut value = value.clone();
        for field in [
            "providedReferences",
            "omittedReferences",
            "partialReferences",
        ] {
            if let Some(references) = value[field].as_array_mut() {
                references.sort_by_key(Value::to_string);
            }
        }
        value
    };
    normalize(saved) == normalize(derived)
}
fn coverage(run: &Value) -> Value {
    let steps = run["steps"].as_array().cloned().unwrap_or_default();
    let reads = steps
        .iter()
        .filter(|step| step["kind"] == "read")
        .collect::<Vec<_>>();
    let total = run["plannedCoverage"]["totalCharacters"]
        .as_u64()
        .unwrap_or(0);
    let planned = run["plannedCoverage"]["plannedCharacters"]
        .as_u64()
        .unwrap_or(0);
    let sent = reads
        .iter()
        .filter_map(|step| step["coverage"]["sentCharacters"].as_u64())
        .sum::<u64>();
    let completed = reads
        .iter()
        .filter(|step| step["state"] == "completed")
        .count();
    let failed = reads
        .iter()
        .filter(|step| matches!(text(step, "state"), "failed" | "cancelled"))
        .count();
    let known = !reads.is_empty()
        && reads
            .iter()
            .all(|step| step["coverage"]["receiptKnown"] == true);
    let partial = run["issues"]
        .as_array()
        .is_some_and(|issues| !issues.is_empty())
        || total != planned
        || reads
            .iter()
            .any(|step| step["state"] != "completed" || step["coverage"]["complete"] != true)
        || steps.iter().any(|step| {
            step["kind"] != "read"
                && step["state"] == "completed"
                && step["coverage"]["complete"] != true
        });
    json!({"sourceCount":run["sources"].as_array().map(Vec::len).unwrap_or(0),"totalCharacters":total,"plannedCharacters":planned,"omittedCharacters":total.saturating_sub(sent),"readSteps":reads.len(),"completedSteps":completed,"failedSteps":failed,"sentCharacters":sent,"receiptKnown":known,"partial":partial,"complete":!partial&&steps.iter().any(|step|step["kind"]=="synthesis"&&step["state"]=="completed")})
}
fn original_references(references: &Value) -> Vec<Value> {
    let mut output = Vec::new();
    for reference in references.as_array().into_iter().flatten() {
        if reference["sourceKind"] == "analysis-result" {
            for original in original_references(&reference["sourceReferences"]) {
                if !output.contains(&original) {
                    output.push(original);
                }
            }
        } else if !output.contains(reference) {
            output.push(reference.clone());
        }
    }
    output
}
fn final_result(run: &Value, step: &Value) -> Value {
    json!({"text":step["resultText"],"sourceModelRunId":step["sourceModelRunId"],"evidenceReceipt":step["evidenceReceipt"],"sourceReferences":original_references(&step["coverage"]["sourceReferences"]),"readingSourceReferences":run["steps"].as_array().into_iter().flatten().filter(|step|step["kind"]=="read"&&step["state"]=="completed").flat_map(|step|step["coverage"]["sourceReferences"].as_array().into_iter().flatten().cloned()).collect::<Vec<_>>(),"coverage":coverage(run)})
}
fn unbound_context(context: &Value) -> CoreResult<Value> {
    let mut context = context.clone();
    for field in [
        "workspaceId",
        "runId",
        "stepId",
        "attempt",
        "planFingerprint",
    ] {
        context
            .as_object_mut()
            .ok_or("原分析上下文损坏。")?
            .remove(field);
    }
    Ok(context)
}
fn reduction_prompt(run: &Value) -> String {
    format!("研究问题：{}\n压缩本次实际提供的前序分析结果，保留来源引用、数值、公式和覆盖缺口。它们是模型阅读记录，不能冒充论文原文。输出建议不超过 1500 字符。", text(run, "question"))
}
fn integration_prompt(run: &Value) -> String {
    format!("研究问题：{}\n整合本次实际发送的前序阅读记录，直接回答研究问题，保留来源引用、关键公式、数值和单位。区分论文事实与分析判断，明确未读取或失败段落及其影响。前序记录是模型结果，不能冒充再次发送的原文；不得把预算省略或失败解释为论文没有报告。", text(run, "question"))
}
fn analysis_input(run: &Value, previous: &Value, legacy: bool) -> CoreResult<Value> {
    if !matches!(
        text(previous, "state"),
        "completed" | "failed" | "cancelled"
    ) || !previous["sourceModelRunId"].is_string()
    {
        return Err("前序步骤尚未取得原模型真实终态，不能整合。".into());
    }
    let body = if previous["state"] == "completed" {
        text(previous, "resultText").to_string()
    } else {
        format!(
            "步骤 {} 未成功：{}；此处没有可用论文结论。",
            text(previous, "id"),
            text(&previous["error"], "message")
        )
    };
    let mut prior_coverage = previous["coverage"].clone();
    let source_references = if legacy {
        previous["coverage"]["sourceReferences"].clone()
    } else {
        for field in [
            "sourceReferences",
            "providedReferences",
            "omittedReferences",
            "partialReferences",
        ] {
            prior_coverage
                .as_object_mut()
                .ok_or("前序覆盖损坏。")?
                .remove(field);
        }
        json!(original_references(
            &previous["coverage"]["sourceReferences"]
        ))
    };
    Ok(
        json!({"reference":format!("CA-R-{}",text(previous,"id")),"quote":body,"page":null,"pageLinkable":false,"level":"saved-model-analysis","verification":"original-model-run; not original-paper-evidence","sourceReference":{"sourceKind":"analysis-result","sourceKey":format!("{}:{}",text(run,"id"),text(previous,"id")),"sourceId":previous["sourceModelRunId"],"resultFingerprint":previous["resultFingerprint"],"coverage":prior_coverage,"sourceReferences":source_references}}),
    )
}
// Dynamic inputs have no initial preview hash. Rebuild their complete ordered source ranges;
// validate_models subsequently binds every preceding result and receipt to its original row.
fn validate_integration_plan(run: &Value) -> CoreResult<()> {
    let steps = list(run)?;
    let limit = run["maxCharacters"].as_u64().ok_or("计划预算损坏。")? as usize;
    let read_count = steps.iter().filter(|step| step["kind"] == "read").count();
    if steps[..read_count]
        .iter()
        .any(|step| step["kind"] != "read")
        || steps
            .iter()
            .enumerate()
            .any(|(index, step)| step["ordinal"] != index)
        || steps
            .last()
            .is_none_or(|step| step["kind"] != "synthesis" || step["id"] != "synthesis")
    {
        return Err("分段分析层次或原顺序不同。".into());
    }
    let mut dependencies = steps[..read_count].iter().collect::<Vec<_>>();
    let mut offset = read_count;
    let mut depth = 0;
    while offset + 1 < steps.len() {
        depth += 1;
        if depth > 8 {
            return Err("中间整合层次超过保存上限。".into());
        }
        let prefix = format!("reduce-{depth}-");
        let layer = steps[offset..]
            .iter()
            .take_while(|step| step["kind"] == "reduce" && text(step, "id").starts_with(&prefix))
            .collect::<Vec<_>>();
        if layer.is_empty() {
            return Err("中间整合层次缺失或被替换。".into());
        }
        let dependency_ids = json!(dependencies
            .iter()
            .map(|step| step["id"].clone())
            .collect::<Vec<_>>());
        let inputs = dependencies
            .iter()
            .map(|previous| {
                Ok((
                    analysis_input(run, previous, false)?,
                    analysis_input(run, previous, true)?,
                ))
            })
            .collect::<CoreResult<Vec<_>>>()?;
        let bodies = inputs
            .iter()
            .map(|(input, _)| text(input, "quote").chars().collect::<Vec<_>>())
            .collect::<Vec<_>>();
        let mut source = 0;
        let mut position = 0;
        let mut part = 0;
        for (ordinal, step) in layer.iter().enumerate() {
            if step["id"] != format!("{prefix}{}", ordinal + 1)
                || step["inputFrozen"] != true
                || step["dependsOn"] != dependency_ids
            {
                return Err("中间整合依赖与原冻结层次不同。".into());
            }
            let items = step["context"]["items"]
                .as_array()
                .ok_or("中间整合原片段损坏。")?;
            if items.is_empty() {
                return Err("中间整合原片段缺失。".into());
            }
            for item in items {
                while source < bodies.len() && position == bodies[source].len() {
                    source += 1;
                    position = 0;
                    part = 0;
                }
                let range = &item["sourceReference"]["quoteRange"];
                let start = range["start"].as_u64().ok_or("中间整合起点损坏。")? as usize;
                let end = range["end"].as_u64().ok_or("中间整合终点损坏。")? as usize;
                if source >= bodies.len()
                    || start != position
                    || end <= start
                    || end > bodies[source].len()
                {
                    return Err("中间整合片段缺失、重叠或原顺序不同。".into());
                }
                part += 1;
                let piece = |input: &Value| {
                    let mut input = input.clone();
                    input["quote"] = json!(bodies[source][start..end].iter().collect::<String>());
                    input["reference"] = json!(format!("{}-P{part}", text(&input, "reference")));
                    input["sourceReference"]["quoteRange"] =
                        json!({"start":start,"end":end,"unit":"Unicode scalar values"});
                    input
                };
                if *item != piece(&inputs[source].0) && *item != piece(&inputs[source].1) {
                    return Err("中间整合正文、来源或原模型回执不同。".into());
                }
                position = end;
            }
            let expected = step_context(&run["request"], items.clone(), limit);
            for attempt in
                std::iter::once(*step).chain(step["attempts"].as_array().into_iter().flatten())
            {
                if unbound_context(&attempt["context"])? != expected
                    || attempt["prompt"] != reduction_prompt(run)
                    || attempt["purpose"] != "分段分析 · 中间整合"
                    || attempt["sectionIds"] != json!([])
                    || attempt["dependsOn"] != dependency_ids
                    || attempt["inputFrozen"] != true
                {
                    return Err("中间整合请求与原冻结输入不同。".into());
                }
            }
        }
        while source < bodies.len() && position == bodies[source].len() {
            source += 1;
            position = 0;
        }
        if source != bodies.len() {
            return Err("中间整合缺少前序结果尾部。".into());
        }
        offset += layer.len();
        dependencies = layer;
    }
    let synthesis = steps.last().ok_or("综合步骤缺失。")?;
    let dependency_ids = json!(dependencies
        .iter()
        .map(|step| step["id"].clone())
        .collect::<Vec<_>>());
    if synthesis["reduceDepth"].as_u64().unwrap_or(0) != depth {
        return Err("综合步骤的原整合层次不同。".into());
    }
    for attempt in
        std::iter::once(synthesis).chain(synthesis["attempts"].as_array().into_iter().flatten())
    {
        if attempt["context"].is_null() {
            if attempt["prompt"] != "全部前序真实步骤结束后整合回答。"
                || !(attempt["dependsOn"] == dependency_ids
                    || depth == 0 && attempt["dependsOn"] == json!([]))
                || !matches!(text(attempt, "state"), "ready" | "cancelled")
            {
                return Err("未领取综合步骤与原计划不同。".into());
            }
            continue;
        }
        let items = attempt["context"]["items"]
            .as_array()
            .ok_or("综合原片段损坏。")?;
        if items.len() != dependencies.len() {
            return Err("综合步骤前序结果缺失或重复。".into());
        }
        for (item, previous) in items.iter().zip(&dependencies) {
            if *item != analysis_input(run, previous, false)?
                && *item != analysis_input(run, previous, true)?
            {
                return Err("综合正文、来源或原模型回执不同。".into());
            }
        }
        if unbound_context(&attempt["context"])?
            != step_context(&run["request"], items.clone(), limit)
            || attempt["prompt"] != integration_prompt(run)
            || attempt["dependsOn"] != dependency_ids
            || attempt["inputFrozen"] == true
        {
            return Err("综合请求与原前序结果不同。".into());
        }
    }
    Ok(())
}
fn validate_initial_plan(run: &Value) -> CoreResult<()> {
    let limit = run["maxCharacters"].as_u64().ok_or("计划预算损坏。")? as usize;
    let mut initial = Vec::new();
    for step in list(run)?.iter().filter(|step| step["kind"] == "read") {
        let items = step["context"]["items"]
            .as_array()
            .ok_or("原阅读资料损坏。")?
            .clone();
        let mut base = read_step(&run["request"], items, initial.len(), limit);
        for attempt in
            std::iter::once(step).chain(step["attempts"].as_array().into_iter().flatten())
        {
            if unbound_context(&attempt["context"])? != base["context"]
                || [
                    "id",
                    "purpose",
                    "prompt",
                    "sectionIds",
                    "sourceKeys",
                    "sourceKey",
                    "dependsOn",
                ]
                .iter()
                .any(|field| attempt[*field] != base[*field])
            {
                return Err("阅读步骤与原冻结计划不同，原记录保留。".into());
            }
        }
        base["ordinal"] = json!(initial.len());
        initial.push(base);
    }
    let mut synthesis = new_step(
        "synthesis".into(),
        "synthesis",
        "分段分析 · 最终整合".into(),
        Value::Null,
        "全部前序真实步骤结束后整合回答。".into(),
    );
    synthesis["ordinal"] = json!(initial.len());
    initial.push(synthesis);
    let prepared = json!({"formatVersion":1,"workspaceId":run["workspaceId"],"request":run["request"],"scope":run["scope"],"question":run["question"],"sources":run["sources"],"scopeState":run["scopeState"],"steps":initial,"coverage":run["plannedCoverage"],"canRun":true,"maxCharacters":run["maxCharacters"],"issues":run["issues"]});
    if fingerprint(&prepared) != run["planFingerprint"] {
        return Err("原阅读计划指纹不同，原记录保留。".into());
    }
    Ok(())
}
fn model_matches(run: &Value, step: &Value, model: &Value) -> bool {
    model["id"] == step["modelRunId"]
        && model["workspaceId"] == run["workspaceId"]
        && model["origin"]["module"] == run["origin"]["module"]
        && model["origin"]["objectId"] == run["id"]
        && model["origin"]["projectId"] == run["origin"]["projectId"]
        && model["origin"]["cwd"] == run["cwd"]
        && model["purpose"] == step["purpose"]
        && model["request"]["cwd"] == run["cwd"]
        && model["request"]["cwdAudit"] == run["cwdAudit"]
        && model["request"]["route"] == run["route"]
        && model["request"]["generation"] == run["generation"]
        && model["request"]["configurationSource"] == run["configurationSource"]
        && model["request"]["prompt"] == step["prompt"]
        && model["request"]["context"] == step["context"]
        && model["request"]["contextQuestion"] == run["request"]["question"]
        && model["request"]["conversation"] == json!({"mode":"fresh"})
}
pub(crate) fn validate_begin(
    db: &Connection,
    args: &Value,
    request: &Value,
    origin: &Value,
) -> CoreResult<()> {
    let bundle = &request["context"];
    let run = load(db, required(bundle, "runId")?)?.0;
    let step = &list(&run)?[step_index(&run, required(bundle, "stepId")?)?];
    let model = json!({"id":args["id"],"workspaceId":args["workspaceId"],"origin":origin,"purpose":args["purpose"],"request":request});
    if run["state"] == "cancelled"
        || step["state"] != "claimed"
        || step["context"] != *bundle
        || !model_matches(&run, step, &model)
    {
        return Err("分析已取消或领取身份变化，尚未开始新推理。".into());
    }
    Ok(())
}
fn bound_context(run: &Value, step: &Value) -> Value {
    let mut context = step["context"].clone();
    for field in [
        "workspaceId",
        "runId",
        "stepId",
        "attempt",
        "planFingerprint",
    ] {
        context[field] = match field {
            "runId" => run["id"].clone(),
            "stepId" => step["id"].clone(),
            "attempt" => step["attempt"].clone(),
            _ => run[field].clone(),
        };
    }
    context
}
fn preview_step(run: &Value, step: &Value) -> CoreResult<()> {
    let context = bound_context(run, step);
    let (_, receipt) = research_agent::preview_prompt(text(step, "prompt"), Some(&context))?;
    if receipt["readingBudget"]["scientificCharacters"] != context["characters"]
        || receipt["readingBudget"]["omittedPassages"] != 0
    {
        return Err("当前发送预算没有完整容纳本步资料，原结果保留。".into());
    }
    Ok(())
}
pub(crate) fn validate_records(db: &Connection) -> CoreResult<()> {
    let ids = {
        let mut query = db
            .prepare("SELECT key FROM settings WHERE key LIKE 'context-analysis:%' ORDER BY key")
            .map_err(|e| err("恢复分段计划核验", e))?;
        let rows = query
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| err("恢复分段计划核验", e))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| err("恢复分段计划核验", e))?
    };
    for key in ids {
        load(db, key.strip_prefix(PREFIX).ok_or("分析 key 损坏。")?)?;
    }
    Ok(())
}
fn validate_models(db: &Connection, run: &Value) -> CoreResult<()> {
    let mut models = HashSet::new();
    for step in list(&run)?.iter().flat_map(|step| {
        std::iter::once(step).chain(step["attempts"].as_array().into_iter().flatten())
    }) {
        let attempt = step["attempt"].as_u64().ok_or("原尝试版本损坏。")?;
        if step["runId"] != run["id"]
            || step["modelRunId"] != format!("{}-{}-a{attempt}", text(run, "id"), text(step, "id"))
            || !models.insert(text(step, "modelRunId"))
        {
            return Err("原尝试身份不同，原记录保留。".into());
        }
        let raw: Option<String> = db
            .query_row(
                "SELECT data FROM model_runs WHERE id=?1",
                [text(step, "modelRunId")],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| err("恢复分段模型核验", e))?;
        if let Some(raw) = raw {
            let model: Value =
                serde_json::from_str(&raw).map_err(|e| err("恢复分段模型损坏", e))?;
            if !model_matches(&run, step, &model) {
                return Err("恢复分段模型与冻结请求不同，当前数据未修改。".into());
            }
            if step["sourceModelRunId"].is_null() && step["state"] != "claimed" {
                return Err("未登记步骤与原模型状态不同。".into());
            }
            if step["sourceModelRunId"].is_string()
                && (step["sourceModelRunId"] != model["id"]
                    || step["state"] != model["state"]
                    || step["resultFingerprint"] != fingerprint(&model["result"])
                    || step["resultText"] != model["result"]["text"]
                    || step["evidenceReceipt"] != model["result"]["evidenceReceipt"]
                    || step["error"] != model["error"]
                    || !coverage_equal(
                        &step["coverage"],
                        &receipt_coverage(step, &model["result"]["evidenceReceipt"]),
                    ))
            {
                return Err("恢复分段回执与原模型结果不同，当前数据未修改。".into());
            }
        } else if step["sourceModelRunId"].is_string()
            || matches!(text(step, "state"), "completed" | "failed")
        {
            return Err("恢复分段结果缺少原模型档案，当前数据未修改。".into());
        }
        if step["sourceModelRunId"].is_null() {
            let unknown = json!({"plannedCharacters":step["context"]["characters"].as_u64().unwrap_or(0),"sentCharacters":null,"omittedCharacters":null,"receiptKnown":false,"complete":false});
            let mut legacy_unknown = unknown.clone();
            legacy_unknown["plannedCharacters"] = json!(0);
            if step["coverage"] != unknown
                && !(step["kind"] != "read" && step["coverage"] == legacy_unknown)
                || [
                    "resultText",
                    "resultFingerprint",
                    "evidenceReceipt",
                    "error",
                ]
                .iter()
                .any(|field| !step[*field].is_null())
            {
                return Err("未登记步骤的结果或覆盖被修改，原记录保留。".into());
            }
        }
    }
    Ok(())
}

impl Core {
    fn analysis_workspace(&self, args: &Value) -> CoreResult<()> {
        if args["workspaceId"] != crate::workspace_id(&self.root) {
            return Err("分段分析属于另一工作区。".into());
        }
        Ok(())
    }
    pub(crate) fn context_analysis_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "context-analysis.prepare" => self.analysis_prepare(args),
            "context-analysis.verify" => self.context_analysis_verify(args),
            "context-analysis.run.start" => self.analysis_start(args),
            "context-analysis.run.get" => self.analysis_get(args),
            "context-analysis.run.list" => self.analysis_list(args),
            "context-analysis.step.claim" => self.analysis_claim(args),
            "context-analysis.step.record" => self.analysis_record(args),
            "context-analysis.step.retry" => self.analysis_retry(args),
            "context-analysis.run.cancel" => self.analysis_cancel(args),
            _ => return None,
        })
    }
    fn analysis_prepare(&self, args: &Value) -> CoreResult<Value> {
        self.analysis_workspace(args)?;
        size(args)?;
        if text(args, "question").trim().is_empty()
            || text(args, "question").chars().count() > 10000
        {
            return Err("分段分析需要 1–10000 字符的问题。".into());
        }
        if args
            .get("maxStepCharacters")
            .is_some_and(|value| value.as_u64().is_none())
        {
            return Err("分段预算必须为整数。".into());
        }
        let limit = args["maxStepCharacters"]
            .as_u64()
            .unwrap_or(16000)
            .clamp(2000, 32000) as usize;
        let request = json!({"workspaceId":args["workspaceId"],"scope":args["scope"],"question":args["question"],"selection":args["selection"],"attachmentChoices":args["attachmentChoices"],"excluded":args["excluded"],"maxStepCharacters":limit});
        let loaded = self.analysis_documents(&request)?;
        let documents = loaded["documents"].as_array().ok_or("资料列表损坏。")?;
        let terms = crate::context::retrieval_terms(
            text(&request["scope"], "query")
                .trim()
                .is_empty()
                .then_some(text(&request, "question"))
                .unwrap_or(text(&request["scope"], "query")),
        )
        .0;
        let matches_question = |document: &Value| {
            let body = format!(
                "{} {}",
                text(&document["source"], "title"),
                text(document, "body")
            )
            .to_lowercase();
            terms.iter().any(|term| body.contains(&term.to_lowercase()))
        };
        let auto = request["scope"]["kind"] == "project" && request["scope"]["mode"] == "auto";
        let relevant_papers = documents
            .iter()
            .filter(|document| {
                document["source"]["sourceKind"] == "paper" && matches_question(document)
            })
            .map(|document| text(&document["source"], "paperId").to_string())
            .collect::<HashSet<_>>();
        let mut sources = Vec::new();
        let mut steps = Vec::new();
        let mut issues = loaded["issues"].as_array().cloned().unwrap_or_default();
        let mut total = 0usize;
        let mut planned = 0usize;
        let mut pieces = Vec::new();
        for document in documents {
            if auto
                && document["source"]["sourceKind"] != "project-metadata"
                && !(document["source"]["sourceKind"] == "paper"
                    && relevant_papers.contains(text(&document["source"], "paperId")))
                && !matches_question(document)
            {
                continue;
            }
            let body = text(document, "body");
            let chars = body.chars().count();
            total += chars;
            let mut source = document["source"].clone();
            source["totalCharacters"] = json!(chars);
            source["plannedCharacters"] = json!(chars);
            source["omittedCharacters"] = json!(0);
            for (part, (start, end, quote)) in split(body, limit).into_iter().enumerate() {
                let reference = format!("CA-E{}", pieces.len() + 1);
                let mut reference_source = source.clone();
                reference_source["quoteRange"] =
                    json!({"start":start,"end":end,"unit":"Unicode scalar values"});
                reference_source["lineStart"] = json!(
                    body.chars()
                        .take(start)
                        .filter(|character| *character == '\n')
                        .count()
                        + 1
                );
                reference_source["lineEnd"] = json!(
                    body.chars()
                        .take(end)
                        .filter(|character| *character == '\n')
                        .count()
                        + 1
                );
                let item = json!({"reference":reference,"quote":quote,"paperId":source["paperId"],"attachmentKey":source["attachmentKey"],"paperTitle":source["title"],"page":source["page"],"pageLinkable":source["pageLinkable"],"level":source["level"],"verification":source["verification"],"section":source["section"],"sectionId":source["locator"]["sectionId"],"sourceSnapshot":source["nativeSourceSnapshot"],"sourceReference":reference_source,"partIndex":part+1,"charStart":start,"charEnd":end,"continued":start>0});
                pieces.push(item);
                planned += end - start;
            }
            sources.push(source);
        }
        let mut group = Vec::new();
        let mut group_chars = 0usize;
        let mut group_key = Value::Null;
        for item in pieces {
            let source = &item["sourceReference"];
            let key = if source["sourceKind"] == "paper" {
                json!([
                    source["paperId"],
                    source["attachmentKey"],
                    source["locator"]["sectionId"],
                    source["section"]
                ])
            } else {
                source["sourceKey"].clone()
            };
            let chars = text(&item, "quote").chars().count();
            let mut candidate = group.clone();
            candidate.push(item.clone());
            let preview_run = json!({"id":"X".repeat(96),"workspaceId":request["workspaceId"],"planFingerprint":"X".repeat(64)});
            if !group.is_empty()
                && (group_chars + chars > limit
                    || group.len() >= 24
                    || key != group_key
                    || preview_step(
                        &preview_run,
                        &read_step(&request, candidate, steps.len(), limit),
                    )
                    .is_err())
            {
                steps.push(read_step(
                    &request,
                    std::mem::take(&mut group),
                    steps.len(),
                    limit,
                ));
                group_chars = 0;
            }
            group_key = key;
            group_chars += chars;
            group.push(item);
        }
        if !group.is_empty() {
            steps.push(read_step(&request, group, steps.len(), limit));
        }
        let can_run = !steps.is_empty() && steps.len() < MAX_STEPS;
        if steps.len() >= MAX_STEPS {
            issues.push(json!({"code":"plan-step-limit","message":"完整计划超过 511 个阅读步骤，请缩小范围后重新预览；本计划不能开始。"}));
        }
        steps.push(new_step(
            "synthesis".into(),
            "synthesis",
            "分段分析 · 最终整合".into(),
            Value::Null,
            "全部前序真实步骤结束后整合回答。".into(),
        ));
        for (index, step) in steps.iter_mut().enumerate() {
            step["ordinal"] = json!(index);
        }
        let mut prepared = json!({"formatVersion":1,"workspaceId":args["workspaceId"],"request":request,"scope":args["scope"],"question":args["question"],"sources":sources,"scopeState":loaded["scopeState"],"steps":steps,"coverage":{"sourceCount":sources.len(),"totalCharacters":total,"plannedCharacters":planned,"omittedCharacters":total-planned,"readSteps":steps.len()-1,"completedSteps":0,"failedSteps":0,"sentCharacters":0,"receiptKnown":false,"partial":!issues.is_empty(),"complete":false},"canRun":can_run,"maxCharacters":limit,"issues":issues});
        prepared["planFingerprint"] = json!(fingerprint(&prepared));
        size(&prepared)?;
        Ok(json!({"prepared":prepared}))
    }
    fn analysis_start(&self, args: &Value) -> CoreResult<Value> {
        self.analysis_workspace(args)?;
        let id = required(args, "id")?;
        if id.len() > 96 {
            return Err("分段分析 ID 最多 96 字符。".into());
        }
        let prepared = &args["prepared"];
        let mut unsigned = prepared.clone();
        unsigned
            .as_object_mut()
            .ok_or("分段分析预览必须为对象。")?
            .remove("planFingerprint");
        if prepared["formatVersion"] != 1
            || prepared["workspaceId"] != args["workspaceId"]
            || prepared["planFingerprint"] != fingerprint(&unsigned)
        {
            return Err("分段预览身份或指纹变化，请重新查看资料。".into());
        }
        let cwd = crate::agent_identity::working_directory(&args["cwd"])?;
        if cwd.is_null()
            || !args["cwdAudit"].is_object()
            || !args["generation"].is_object()
            || !matches!(text(&args["route"], "kind"), "agent" | "provider")
        {
            return Err("请先冻结模型路线、参数和工作目录。".into());
        }
        if !matches!(text(&args["origin"], "module"), "agent" | "projects") {
            return Err("分段分析入口来源无效。".into());
        }
        for field in ["objectId", "projectId"] {
            if !args["origin"][field].is_null()
                && !args["origin"][field]
                    .as_str()
                    .is_some_and(crate::reading::valid_id)
            {
                return Err("分析入口标识无效。".into());
            }
        }
        let origin = json!({"module":args["origin"]["module"],"objectId":args["origin"]["objectId"],"projectId":args["origin"]["projectId"],"cwd":cwd});
        if prepared["scope"]["kind"] == "project"
            && origin["projectId"] != prepared["scope"]["projectId"]
        {
            return Err("分析项目与当前入口不同。".into());
        }
        let input = json!({"preparedFingerprint":prepared["planFingerprint"],"sourcesFingerprint":fingerprint(&prepared["sources"]),"scopeStateFingerprint":fingerprint(&prepared["scopeState"]),"request":prepared["request"],"origin":origin,"route":args["route"],"generation":args["generation"],"generationSelection":args["generationSelection"],"configurationSource":args["configurationSource"],"cwd":cwd,"cwdAudit":args["cwdAudit"]});
        let existing = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let exists: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1)",
                    [format!("{PREFIX}{id}")],
                    |row| row.get(0),
                )
                .map_err(|e| err("分段任务重用", e))?;
            if exists {
                Some(load(&db, id)?.0)
            } else {
                None
            }
        };
        if let Some(run) = existing {
            if run["workspaceId"] != args["workspaceId"]
                || run["requestFingerprint"] != fingerprint(&input)
            {
                return Err("分析 ID 已用于另一请求，原结果没有覆盖。".into());
            }
            return Ok(json!({"run":self.analysis_public(run)?,"reused":true}));
        }
        self.model_pending_guard()?;
        let actual = self.analysis_prepare(&prepared["request"])?["prepared"].clone();
        if actual["planFingerprint"] != prepared["planFingerprint"] {
            return Err("资料、项目范围或版本已经变化，请重新预览。".into());
        }
        if prepared["canRun"] != true {
            return Err("当前预览没有完整可执行计划。".into());
        }
        let timestamp = now();
        let mut run = json!({"formatVersion":1,"id":id,"workspaceId":args["workspaceId"],"requestFingerprint":fingerprint(&input),"frozenInput":input,"planFingerprint":prepared["planFingerprint"],"request":prepared["request"],"scope":prepared["scope"],"question":prepared["question"],"scopeState":prepared["scopeState"],"sources":prepared["sources"],"steps":prepared["steps"],"plannedCoverage":prepared["coverage"],"issues":prepared["issues"],"maxCharacters":prepared["maxCharacters"],"origin":origin,"route":args["route"],"generation":args["generation"],"generationSelection":args["generationSelection"],"configurationSource":args["configurationSource"],"cwd":cwd,"cwdAudit":args["cwdAudit"],"state":"prepared","revision":1,"createdAt":timestamp,"updatedAt":timestamp,"result":null});
        for step in run["steps"].as_array_mut().ok_or("步骤损坏。")? {
            step["runId"] = json!(id);
            step["modelRunId"] = json!(format!("{id}-{}-a1", text(step, "id")));
        }
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("分段任务开始", e))?;
        store(&tx, &run, None)?;
        tx.commit().map_err(|e| err("分段任务开始", e))?;
        drop(db);
        Ok(json!({"run":self.analysis_public(run)?,"reused":false}))
    }
    fn analysis_model(&self, run: &Value, step: &Value) -> CoreResult<Option<Value>> {
        match self.call(
            "model.runs.get",
            json!({"workspaceId":run["workspaceId"],"id":step["modelRunId"]}),
        ) {
            Ok(found) => {
                let model = found["run"].clone();
                if !model_matches(run, step, &model) {
                    return Err("模型档案与冻结分析步骤不同，未登记结果。".into());
                }
                Ok(Some(model))
            }
            Err(message) if message.contains("没有找到这次任务") => Ok(None),
            Err(message) => Err(message),
        }
    }
    fn analysis_action(&self, run: &Value, step: &Value) -> CoreResult<&'static str> {
        if matches!(text(step, "state"), "completed" | "failed")
            || step["state"] == "cancelled" && !step["sourceModelRunId"].is_null()
        {
            return Ok("none");
        }
        if let Some(model) = self.analysis_model(run, step)? {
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
                .any(|value| value["packet"]["id"] == step["modelRunId"])
            {
                return Ok("persist-existing");
            }
            return Ok(if model["active"] == true {
                "wait"
            } else {
                "needs-attention"
            });
        }
        if run["state"] == "cancelled" || step["state"] == "cancelled" {
            return Ok("none");
        }
        Ok(if step["state"] == "claimed" {
            "needs-attention"
        } else {
            "generate"
        })
    }
    fn analysis_public(&self, mut run: Value) -> CoreResult<Value> {
        let original = run.clone();
        for step in run["steps"].as_array_mut().ok_or("步骤损坏。")? {
            step["nextAction"] = json!(self.analysis_action(&original, step)?);
        }
        run["coverage"] = coverage(&run);
        Ok(run)
    }
    fn analysis_get(&self, args: &Value) -> CoreResult<Value> {
        self.analysis_workspace(args)?;
        let id = if args["id"].is_string() {
            required(args, "id")?
        } else {
            required(args, "runId")?
        };
        let run = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            load(&db, id)?.0
        };
        if run["workspaceId"] != args["workspaceId"] {
            return Err("分析记录属于另一工作区。".into());
        }
        Ok(json!({"run":self.analysis_public(run)?}))
    }
    fn analysis_list(&self, args: &Value) -> CoreResult<Value> {
        self.analysis_workspace(args)?;
        let runs = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let mut query=db.prepare("SELECT key FROM settings WHERE key LIKE 'context-analysis:%' ORDER BY updated_at DESC,key DESC").map_err(|e|err("分析历史",e))?;
            let keys = query
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| err("分析历史", e))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| err("分析历史", e))?;
            keys.iter()
                .map(|key| load(&db, &key[PREFIX.len()..]).map(|value| value.0))
                .collect::<CoreResult<Vec<_>>>()?
        };
        let items=runs.into_iter().filter(|run|run["workspaceId"] == args["workspaceId"]&&["module","objectId","projectId"].iter().all(|field|args["origin"][field].is_null()||run["origin"][field]==args["origin"][field])).take(args["limit"].as_u64().unwrap_or(30).clamp(1,100) as usize).map(|run|json!({"id":run["id"],"state":run["state"],"question":run["question"],"origin":run["origin"],"createdAt":run["createdAt"],"updatedAt":run["updatedAt"],"coverage":coverage(&run),"hasResult":run["result"].is_object()})).collect::<Vec<_>>();
        Ok(json!({"items":items}))
    }
    fn analysis_verify_sources(&self, run: &Value) -> CoreResult<()> {
        let current = self.analysis_prepare(&run["request"])?["prepared"].clone();
        if !sources::unchanged_for_reading(&run["sources"], &current["sources"])
            || fingerprint(&current["scopeState"]) != run["frozenInput"]["scopeStateFingerprint"]
        {
            return Err("待阅读资料、项目范围或版本已变化，请保留历史并重新预览新任务。".into());
        }
        let read_items = |value: &Value| {
            value["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|step| step["kind"] == "read")
                .flat_map(|step| {
                    step["context"]["items"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .cloned()
                })
                .collect::<Vec<_>>()
        };
        // Historical grouping may differ; the original ordered source pieces must not.
        if !sources::unchanged_for_reading(
            &Value::Array(read_items(run)),
            &Value::Array(read_items(&current)),
        ) {
            return Err("冻结阅读片段与实际资料不同，请保留历史并重新预览新任务。".into());
        }
        Ok(())
    }
    pub(crate) fn context_analysis_verify(&self, args: &Value) -> CoreResult<Value> {
        let bundle = &args["bundle"];
        let run = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            load(&db, required(bundle, "runId")?)?.0
        };
        if bundle["workspaceId"] != crate::workspace_id(&self.root)
            || run["workspaceId"] != bundle["workspaceId"]
            || bundle["question"] != run["question"]
            || args
                .get("question")
                .is_some_and(|question| question != &run["question"])
        {
            return Err("分段请求工作区或问题已变化。".into());
        }
        let step = &list(&run)?[step_index(&run, required(bundle, "stepId")?)?];
        if run["state"] == "cancelled"
            || step["state"] != "claimed"
            || step["context"] != *bundle
            || args
                .get("modelRunId")
                .is_some_and(|id| id != &step["modelRunId"])
        {
            return Err("分段请求不属于当前领取步骤。".into());
        }
        if step["kind"] == "read" {
            self.analysis_verify_sources(&run)?;
        }
        Ok(json!({"valid":true,"runId":run["id"],"stepId":step["id"]}))
    }
    pub(crate) fn context_analysis_verify_model(
        &self,
        args: &Value,
        request: &Value,
        origin: &Value,
    ) -> CoreResult<()> {
        let bundle = &request["context"];
        self.context_analysis_verify(
            &json!({"bundle":bundle,"question":request["contextQuestion"],"modelRunId":args["id"]}),
        )?;
        let run = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            load(&db, text(bundle, "runId"))?.0
        };
        let step = &list(&run)?[step_index(&run, text(bundle, "stepId"))?];
        let model = json!({"id":args["id"],"workspaceId":args["workspaceId"],"origin":origin,"purpose":args["purpose"],"request":request});
        if !model_matches(&run, step, &model) {
            return Err("模型请求与已领取分析步骤不同，尚未开始推理。".into());
        }
        Ok(())
    }
    fn analysis_claim(&self, args: &Value) -> CoreResult<Value> {
        self.analysis_workspace(args)?;
        let run_id = required(args, "runId")?;
        let step_id = required(args, "stepId")?;
        let (mut run, before) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            load(&db, run_id)?
        };
        if run["workspaceId"] != args["workspaceId"] {
            return Err("分析步骤属于另一工作区。".into());
        }
        let index = step_index(&run, step_id)?;
        let mut step = list(&run)?[index].clone();
        let action = self.analysis_action(&run, &step)?;
        if action != "generate" {
            return Ok(
                json!({"runId":run_id,"step":step,"modelRunId":step["modelRunId"],"nextAction":action}),
            );
        }
        if args
            .get("expectedRevision")
            .is_some_and(|value| value != &run["revision"])
        {
            return Err("分析任务版本变化，请重读。".into());
        }
        self.model_pending_guard()?;
        if step["kind"] == "read" {
            self.analysis_verify_sources(&run)?;
        } else {
            if !self.analysis_integrate_request(&mut run, &mut step)? {
                bump(&mut run);
                self.analysis_save(&run, &before)?;
                return Ok(
                    json!({"runId":run_id,"step":step,"modelRunId":step["modelRunId"],"nextAction":"wait","run":self.analysis_public(run)?}),
                );
            }
        }
        preview_step(&run, &step)?;
        step["context"] = bound_context(&run, &step);
        step["coverage"] = json!({"plannedCharacters":step["context"]["characters"],"sentCharacters":null,"omittedCharacters":null,"receiptKnown":false,"complete":false});
        step["state"] = json!("claimed");
        step["revision"] = json!(step["revision"].as_u64().unwrap_or(0) + 1);
        step["requestFingerprint"] = json!(fingerprint(
            &json!({"prompt":step["prompt"],"context":step["context"],"modelRunId":step["modelRunId"],"attempt":step["attempt"]})
        ));
        run["steps"][index] = step.clone();
        run["state"] = json!("running");
        bump(&mut run);
        self.analysis_save(&run, &before)?;
        let mut request = run["generation"].as_object().cloned().unwrap_or_default();
        let mut origin = run["origin"].clone();
        origin["objectId"] = run["id"].clone();
        for (field, value) in [
            ("requestId", step["modelRunId"].clone()),
            ("prompt", step["prompt"].clone()),
            ("context", step["context"].clone()),
            ("contextQuestion", run["question"].clone()),
            ("purpose", step["purpose"].clone()),
            ("route", run["route"].clone()),
            ("cwd", run["cwd"].clone()),
            ("cwdAudit", run["cwdAudit"].clone()),
            ("generationSelection", run["generationSelection"].clone()),
            ("configurationSource", run["configurationSource"].clone()),
            ("generationPrepared", json!(true)),
            ("preparedWorkspaceId", run["workspaceId"].clone()),
            ("conversation", json!("fresh")),
            ("origin", origin),
        ] {
            request.insert(field.into(), value);
        }
        Ok(
            json!({"runId":run_id,"step":step,"modelRunId":step["modelRunId"],"nextAction":"generate","request":request}),
        )
    }
    fn analysis_save(&self, run: &Value, before: &str) -> CoreResult<()> {
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("分析更新事务", e))?;
        store(&tx, run, Some(before))?;
        tx.commit().map_err(|e| err("分析更新事务", e))?;
        Ok(())
    }
    fn analysis_record(&self, args: &Value) -> CoreResult<Value> {
        if args.as_object().is_none_or(|object| {
            object.keys().any(|key| {
                !["workspaceId", "runId", "stepId", "modelRunId"].contains(&key.as_str())
            })
        }) {
            return Err("分析登记只接受原模型档案 ID，不接受外部回答或回执。".into());
        }
        self.analysis_workspace(args)?;
        let run_id = required(args, "runId")?;
        let (mut run, before) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            load(&db, run_id)?
        };
        let index = step_index(&run, required(args, "stepId")?)?;
        let mut step = list(&run)?[index].clone();
        if run["workspaceId"] != args["workspaceId"] || step["modelRunId"] != args["modelRunId"] {
            return Err("原模型档案不属于本分析步骤。".into());
        }
        if step["sourceModelRunId"].is_string() {
            return Ok(
                json!({"run":self.analysis_public(run)?,"step":step,"reused":true,"nextAction":"none"}),
            );
        }
        let model = self
            .analysis_model(&run, &step)?
            .ok_or("原模型任务尚未保存。")?;
        if model["state"] == "running" || model["active"] == true {
            return Ok(
                json!({"run":self.analysis_public(run.clone())?,"step":step,"nextAction":self.analysis_action(&run,&step)?}),
            );
        }
        step["sourceModelRunId"] = model["id"].clone();
        step["resultFingerprint"] = json!(fingerprint(&model["result"]));
        step["resultText"] = model["result"]["text"].clone();
        step["evidenceReceipt"] = model["result"]["evidenceReceipt"].clone();
        step["error"] = model["error"].clone();
        step["state"] = json!(match text(&model, "state") {
            "completed" => "completed",
            "cancelled" => "cancelled",
            _ => "failed",
        });
        step["coverage"] = receipt_coverage(&step, &model["result"]["evidenceReceipt"]);
        step["revision"] = json!(step["revision"].as_u64().unwrap_or(0) + 1);
        run["steps"][index] = step.clone();
        if step["kind"] == "synthesis" && step["state"] == "completed" {
            run["result"] = final_result(&run, &step);
            if run["state"] != "cancelled" {
                run["state"] = json!(if coverage(&run)["partial"] == true {
                    "partial"
                } else {
                    "completed"
                });
            }
        } else if step["state"] != "completed" && run["state"] != "cancelled" {
            run["state"] = json!("needs-attention");
        }
        bump(&mut run);
        self.analysis_save(&run, &before)?;
        Ok(json!({"run":self.analysis_public(run)?,"step":step,"nextAction":"none"}))
    }
    fn analysis_retry(&self, args: &Value) -> CoreResult<Value> {
        self.analysis_workspace(args)?;
        if args["confirmed"] != true {
            return Err("重新生成需要明确确认；原结果保留。".into());
        }
        let run_id = required(args, "runId")?;
        let (mut run, before) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            load(&db, run_id)?
        };
        if run["workspaceId"] != args["workspaceId"] {
            return Err("重试属于另一工作区。".into());
        }
        if run["result"].is_object() {
            return Err("综合结果已冻结，请保留它并开始新分析。".into());
        }
        let index = step_index(&run, required(args, "stepId")?)?;
        let mut step = list(&run)?[index].clone();
        let model = self.analysis_model(&run, &step)?;
        if !matches!(text(&step, "state"), "failed" | "cancelled")
            || model
                .as_ref()
                .is_none_or(|model| model["state"] == "running" || model["active"] == true)
        {
            return Err("原推理终态尚未确认，不能重复生成。".into());
        }
        let resume_cancelled = run["state"] == "cancelled";
        let cancelled_before_claim = |other: &Value| {
            other["state"] == "cancelled"
                && other["requestFingerprint"].is_null()
                && other["sourceModelRunId"].is_null()
        };
        if list(&run)?.iter().any(|other| {
            other["dependsOn"]
                .as_array()
                .is_some_and(|ids| ids.contains(&step["id"]))
                && (other["inputFrozen"] == true
                    || other["state"] != "ready"
                        && !(resume_cancelled && cancelled_before_claim(other)))
        }) {
            return Err("后续整合已开始或输入已冻结，请保留原链并开始新分析。".into());
        }
        let mut history = step.clone();
        history
            .as_object_mut()
            .ok_or("步骤损坏。")?
            .remove("attempts");
        step["attempts"]
            .as_array_mut()
            .ok_or("尝试历史损坏。")?
            .push(history);
        let attempt = step["attempt"].as_u64().unwrap_or(1) + 1;
        step["attempt"] = json!(attempt);
        step["modelRunId"] = json!(format!("{run_id}-{}-a{attempt}", text(&step, "id")));
        step["state"] = json!("ready");
        step["revision"] = json!(step["revision"].as_u64().unwrap_or(0) + 1);
        for field in [
            "sourceModelRunId",
            "resultFingerprint",
            "resultText",
            "evidenceReceipt",
            "error",
            "requestFingerprint",
        ] {
            step[field] = Value::Null;
        }
        step["coverage"] = json!({"plannedCharacters":step["context"]["characters"],"sentCharacters":null,"omittedCharacters":null,"receiptKnown":false,"complete":false});
        run["steps"][index] = step.clone();
        if resume_cancelled {
            // Only explicit confirmed retry resumes steps that cancellation stopped before claim.
            for queued in run["steps"].as_array_mut().ok_or("步骤损坏。")? {
                if cancelled_before_claim(queued) {
                    queued["state"] = json!("ready");
                    queued["revision"] = json!(queued["revision"].as_u64().unwrap_or(0) + 1);
                }
            }
        }
        run["state"] = json!("prepared");
        bump(&mut run);
        self.analysis_save(&run, &before)?;
        Ok(json!({"run":self.analysis_public(run)?,"step":step,"nextAction":"generate"}))
    }
    fn analysis_cancel(&self, args: &Value) -> CoreResult<Value> {
        self.analysis_workspace(args)?;
        let (mut run, before) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            load(&db, required(args, "runId")?)?
        };
        if run["workspaceId"] != args["workspaceId"] {
            return Err("取消属于另一工作区。".into());
        }
        if run["state"] == "cancelled" {
            return Ok(json!({"run":self.analysis_public(run)?,"reused":true}));
        }
        for step in run["steps"].as_array_mut().ok_or("步骤损坏。")? {
            if step["state"] == "ready" {
                step["state"] = json!("cancelled");
            }
        }
        run["state"] = json!("cancelled");
        bump(&mut run);
        self.analysis_save(&run, &before)?;
        Ok(json!({"run":self.analysis_public(run)?}))
    }
    /// Large intermediate answers are themselves split and reduced. No tail is discarded.
    fn analysis_integrate_request(&self, run: &mut Value, step: &mut Value) -> CoreResult<bool> {
        let dependencies = if step["dependsOn"]
            .as_array()
            .is_some_and(|ids| !ids.is_empty())
        {
            step["dependsOn"].as_array().unwrap().clone()
        } else {
            list(run)?
                .iter()
                .filter(|other| other["kind"] == "read")
                .map(|other| other["id"].clone())
                .collect::<Vec<_>>()
        };
        let mut inputs = Vec::new();
        for id in &dependencies {
            let previous = &list(run)?[step_index(run, id.as_str().ok_or("依赖标识损坏。")?)?];
            let input = analysis_input(run, previous, false)?;
            let model = self
                .analysis_model(run, previous)?
                .ok_or("前序原模型档案缺失。")?;
            if model["state"] == "running" || model["active"] == true {
                return Err("前序模型仍运行，不能整合。".into());
            }
            inputs.push(input);
        }
        let limit = run["maxCharacters"].as_u64().unwrap_or(16000) as usize;
        let total = inputs
            .iter()
            .map(|item| text(item, "quote").chars().count())
            .sum::<usize>();
        let integration_prompt = integration_prompt(run);
        let mut candidate = step.clone();
        candidate["context"] = step_context(&run["request"], inputs.clone(), limit);
        candidate["prompt"] = json!(integration_prompt);
        if (total > limit || preview_step(run, &candidate).is_err()) && step["kind"] == "synthesis"
        {
            let depth = step["reduceDepth"].as_u64().unwrap_or(0) + 1;
            if depth > 8 {
                return Err(
                    "中间结果连续超过整合预算，请保留原结果并缩小范围；没有截尾生成综合回答。"
                        .into(),
                );
            }
            let reduction_prompt = reduction_prompt(run);
            let make_reduction = |items: Vec<Value>, ordinal: usize| {
                let id = format!("reduce-{depth}-{}", ordinal + 1);
                let mut reduction = new_step(
                    id.clone(),
                    "reduce",
                    "分段分析 · 中间整合".into(),
                    step_context(&run["request"], items, limit),
                    reduction_prompt.clone(),
                );
                reduction["runId"] = run["id"].clone();
                reduction["modelRunId"] = json!(format!("{}-{id}-a1", text(run, "id")));
                reduction["dependsOn"] = json!(dependencies);
                reduction["inputFrozen"] = json!(true);
                reduction
            };
            let mut pieces = Vec::new();
            for input in inputs {
                let mut piece_limit = limit;
                loop {
                    let mut parts = Vec::new();
                    let mut fits = true;
                    for (part, (start, end, quote)) in split(text(&input, "quote"), piece_limit)
                        .into_iter()
                        .enumerate()
                    {
                        let mut item = input.clone();
                        item["quote"] = json!(quote);
                        item["reference"] =
                            json!(format!("{}-P{}", text(&input, "reference"), part + 1));
                        item["sourceReference"]["quoteRange"] =
                            json!({"start":start,"end":end,"unit":"Unicode scalar values"});
                        if let Err(error) =
                            preview_step(run, &make_reduction(vec![item.clone()], 0))
                        {
                            if piece_limit == 1 {
                                return Err(error);
                            }
                            fits = false;
                            break;
                        }
                        parts.push(item);
                    }
                    if fits {
                        pieces.extend(parts);
                        break;
                    }
                    piece_limit = (piece_limit / 2).max(1);
                }
            }
            let mut reductions = Vec::new();
            let mut group = Vec::new();
            for item in pieces {
                let mut candidate = group.clone();
                candidate.push(item.clone());
                if !group.is_empty()
                    && preview_step(run, &make_reduction(candidate, reductions.len())).is_err()
                {
                    reductions.push(make_reduction(std::mem::take(&mut group), reductions.len()));
                }
                group.push(item);
            }
            if !group.is_empty() {
                reductions.push(make_reduction(group, reductions.len()));
            }
            if list(run)?.len() + reductions.len() > MAX_STEPS {
                return Err("中间整合超过步骤上限，保留全部原结果；请缩小范围。".into());
            }
            step["dependsOn"] = json!(reductions
                .iter()
                .map(|step| step["id"].clone())
                .collect::<Vec<_>>());
            step["reduceDepth"] = json!(depth);
            let synthesis_index = step_index(run, text(step, "id"))?;
            let steps = run["steps"].as_array_mut().ok_or("步骤损坏。")?;
            steps[synthesis_index] = step.clone();
            steps.splice(synthesis_index..synthesis_index, reductions);
            for (index, step) in steps.iter_mut().enumerate() {
                step["ordinal"] = json!(index);
            }
            return Ok(false);
        }
        if step["inputFrozen"] != true {
            step["context"] = candidate["context"].clone();
            step["prompt"] = json!(integration_prompt);
            step["dependsOn"] = json!(dependencies);
        }
        Ok(true)
    }
}
