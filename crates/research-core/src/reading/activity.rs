//! Optional execution observations attached to the existing immutable reading attempt.
use crate::{text, CoreResult};
use serde_json::{json, Value};

fn time(value: &Value) -> CoreResult<f64> {
    value.as_f64().filter(|number| number.is_finite() && *number >= 0.0)
        .ok_or_else(|| "执行过程：时间必须为非负有限数值".into())
}

fn phase(value: &Value) -> bool {
    matches!(value.as_str(), Some("starting" | "waiting" | "processing" | "receiving"))
}

fn execution_stage(value: &Value) -> bool {
    matches!(value.as_str(), Some("preparing" | "sending" | "generating" | "verifying" | "saving" | "terminal"))
}

fn execution_status(value: &Value) -> bool {
    matches!(value.as_str(), Some("running" | "completed" | "partial" | "failed" | "cancelled"))
}

fn summary_fields(value: &Value, allowed: &[&str]) -> CoreResult<()> {
    let fields = value.as_object().ok_or("执行汇总：公开字段必须为对象")?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) { return Err("执行汇总：包含公开契约以外的字段".into()); }
    Ok(())
}

fn text_measure(value: &Value, reads: bool) -> CoreResult<()> {
    if value.is_null() { return Ok(()); }
    summary_fields(value, &["utf8Bytes", "unicodeCharacters", "javascriptLength", "estimatedTokens", "estimateMethod", "successCount", "uniqueCount", "repeatedCount"])?;
    for key in ["utf8Bytes", "unicodeCharacters", "javascriptLength", "estimatedTokens"] {
        if value[key].as_u64().is_none() { return Err("执行计量：规模必须为非负整数".into()); }
    }
    if value["estimateMethod"] != "unicode-characters/4" { return Err("执行计量：估算方法无效".into()); }
    for key in ["successCount", "uniqueCount", "repeatedCount"] {
        if (reads || value.get(key).is_some()) && value[key].as_u64().is_none() { return Err("执行计量：读取计数无效".into()); }
    }
    Ok(())
}

fn context_meter(meter: &Value) -> CoreResult<()> {
    if meter.to_string().len() > 32 * 1024 { return Err("执行计量：超过32KiB上限".into()); }
    summary_fields(meter, &["formatVersion", "initial", "history", "rules", "toolOutput", "currentInput", "modelOutput", "cumulativeInput", "cumulativeOutput", "reads", "actualTokens", "budget"])?;
    if meter["formatVersion"] != 1 { return Err("执行计量：版本无效".into()); }
    for key in ["initial", "history", "rules", "toolOutput", "currentInput", "modelOutput", "cumulativeInput", "cumulativeOutput", "reads"] { text_measure(&meter[key], key == "reads")?; }
    summary_fields(&meter["actualTokens"], &["promptTokens", "completionTokens", "totalTokens"])?;
    for key in ["promptTokens", "completionTokens", "totalTokens"] {
        if !meter["actualTokens"][key].is_null() && meter["actualTokens"][key].as_u64().is_none() { return Err("执行计量：真实Token数无效".into()); }
    }
    if let Some(budget) = meter.get("budget") {
        context_budget(budget)?;
        for key in ["currentInput", "cumulativeInput", "cumulativeOutput"] {
            if meter.get(key).is_some_and(|measure| measure != &budget[key]) { return Err("执行预算：计量与供给回执不一致".into()); }
        }
    }
    Ok(())
}

fn context_budget(value: &Value) -> CoreResult<()> {
    summary_fields(value, &["formatVersion", "workspaceId", "taskId", "attemptId", "turnId", "policyId", "status", "limits", "roundCount", "currentInput", "localInputFingerprint", "cumulativeInput", "cumulativeOutput", "readCharacters", "nativeThreadInputTokens", "capacityBasis", "remainingEstimatedTokens", "reason"])?;
    let count = |field: &Value| field.as_u64().is_some_and(|number| number <= 9_007_199_254_740_991);
    if value["formatVersion"] != 1 || !matches!(value["policyId"].as_str(), Some("paper-reading" | "project-question"))
        || !matches!(value["status"].as_str(), Some("ready" | "blocked" | "cancelled"))
        || !matches!(value["capacityBasis"].as_str(), Some("unavailable" | "estimated-local-input" | "reported-thread-input")) {
        return Err("执行预算：版本、策略或状态无效".into());
    }
    for key in ["workspaceId", "taskId", "attemptId", "turnId"] {
        if value[key].as_str().is_none_or(|id| id.is_empty() || id.len() > 200 || id.chars().any(char::is_control)) {
            return Err("执行预算：缺少有效工作区、任务与attempt身份".into());
        }
    }
    if value["localInputFingerprint"].as_str().is_none_or(|fingerprint| fingerprint.len() != 16 || !fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit())) {
        return Err("执行预算：本地发送回合指纹无效".into());
    }
    let limits = &value["limits"];
    summary_fields(limits, &["roundInputCharacters", "taskInputCharacters", "readCharacters", "maxRounds", "contextWindowTokens", "outputReserveTokens", "futureRoundReserveTokens"])?;
    for key in ["roundInputCharacters", "taskInputCharacters", "readCharacters", "maxRounds"] {
        if !count(&limits[key]) || limits[key] == 0 { return Err("执行预算：本地限额无效".into()); }
    }
    if limits["maxRounds"].as_u64().unwrap_or(0) > 65 || !count(&value["roundCount"]) || value["roundCount"].as_u64().unwrap_or(0) > 66 {
        return Err("执行预算：回合数量无效".into());
    }
    for key in ["contextWindowTokens", "outputReserveTokens", "futureRoundReserveTokens"] {
        if !limits[key].is_null() && !count(&limits[key]) { return Err("执行预算：模型能力或预留值无效".into()); }
    }
    for key in ["readCharacters", "nativeThreadInputTokens"] {
        if !value[key].is_null() && !count(&value[key]) { return Err("执行预算：实际读取与原生线程用量无效".into()); }
    }
    if !value["remainingEstimatedTokens"].is_null() && value["remainingEstimatedTokens"].as_i64().is_none_or(|number| number.unsigned_abs() > 9_007_199_254_740_991) {
        return Err("执行预算：剩余估算无效".into());
    }
    for key in ["currentInput", "cumulativeInput", "cumulativeOutput"] { text_measure(&value[key], false)?; }
    if value["currentInput"].is_null() || value["cumulativeInput"].is_null() {
        return Err("执行预算：缺少实际发送计量".into());
    }
    if value.get("reason").is_some_and(|reason| reason.as_str().is_none_or(|text| text.chars().count() > 1800)) {
        return Err("执行预算：错误说明超过有限契约".into());
    }
    if value["status"] == "ready" && (value["currentInput"]["unicodeCharacters"].as_u64() > limits["roundInputCharacters"].as_u64()
        || value["cumulativeInput"]["unicodeCharacters"].as_u64() > limits["taskInputCharacters"].as_u64()
        || value["roundCount"].as_u64() > limits["maxRounds"].as_u64()
        || value["remainingEstimatedTokens"].as_i64().is_some_and(|number| number < 0)
        || !value["readCharacters"].is_null() && value["readCharacters"].as_u64() > limits["readCharacters"].as_u64()) {
        return Err("执行预算：已超硬限的回执不能声明允许发送".into());
    }
    Ok(())
}

/// A bounded, independently retained summary; it cannot carry raw requests or reasoning.
fn execution_summary(value: &Value) -> CoreResult<()> {
    let fields = value.as_object().ok_or("执行汇总：记录必须为对象")?;
    let allowed = ["version", "requestId", "startedAt", "updatedAt", "stage", "status", "stages", "preparationMs", "firstResponseMs", "totalMs", "failureStage", "error", "save", "selected", "sent", "confirmed", "contextMeter"];
    if value.to_string().len() > 32 * 1024 || fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("执行汇总：超过32KiB或包含未支持字段".into());
    }
    let identity = value["requestId"].as_str().ok_or("执行汇总：缺少请求标识")?;
    if value["version"] != 1 || identity.is_empty() || identity.len() > 128
        || !identity.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        || !execution_stage(&value["stage"]) || !execution_status(&value["status"]) {
        return Err("执行汇总：版本、身份或状态无效".into());
    }
    let started = time(&value["startedAt"])?;
    let updated = time(&value["updatedAt"])?;
    if updated < started { return Err("执行汇总：时间顺序无效".into()); }
    for key in ["preparationMs", "firstResponseMs", "totalMs"] {
        if let Some(number) = value.get(key) { time(number)?; }
    }
    if value.get("failureStage").is_some_and(|stage| !execution_stage(stage)) { return Err("执行汇总：失败阶段无效".into()); }
    let stages = value["stages"].as_array().ok_or("执行汇总：阶段必须为数组")?;
    if stages.is_empty() || stages.len() > 64 { return Err("执行汇总：阶段数量无效".into()); }
    let mut last = started;
    for stage in stages {
        let fields = stage.as_object().ok_or("执行汇总：阶段必须为对象")?;
        if fields.keys().any(|key| !["stage", "startedAt", "finishedAt", "status"].contains(&key.as_str()))
            || !execution_stage(&stage["stage"]) || !execution_status(&stage["status"]) { return Err("执行汇总：阶段字段无效".into()); }
        let at = time(&stage["startedAt"])?;
        if at < last || at > updated { return Err("执行汇总：阶段时间顺序无效".into()); }
        last = at;
        if let Some(finished) = stage.get("finishedAt") {
            let end = time(finished)?;
            if end < at || end > updated { return Err("执行汇总：阶段结束时间无效".into()); }
            last = end;
        }
    }
    let save = value["save"].as_object().ok_or("执行汇总：缺少保存状态")?;
    if save.keys().any(|key| !["status", "durable", "error"].contains(&key.as_str()))
        || !matches!(value["save"]["status"].as_str(), Some("not-started" | "saving" | "saved" | "pending" | "unavailable"))
        || save.get("durable").is_some_and(|field| !field.is_boolean())
        || save.get("error").is_some_and(|field| field.as_str().is_none_or(|text| text.chars().count() > 1800)) {
        return Err("执行汇总：保存状态字段无效".into());
    }
    if let Some(error) = value.get("error") {
        let fields = error.as_object().ok_or("执行汇总：错误必须为对象")?;
        if fields.keys().any(|key| !["category", "message", "retryable"].contains(&key.as_str()))
            || error["category"].as_str().is_none_or(|text| text.len() > 64)
            || error["message"].as_str().is_none_or(|text| text.chars().count() > 1800)
            || !error["retryable"].is_boolean() { return Err("执行汇总：错误字段无效".into()); }
    }
    for key in ["selected", "sent", "confirmed", "contextMeter"] {
        if value.get(key).is_some_and(|field| !field.is_object()) { return Err(format!("执行汇总：{key}必须为对象")); }
    }
    for key in ["selected", "sent"] {
        if let Some(config) = value.get(key) {
            summary_fields(config, &["route", "generation", "configurationSource", "model", "reasoningEffort", "temperature", "maxTokens", "timeoutSeconds"])?;
            if let Some(route) = config.get("route") {
                if route["kind"] == "native" {
                    summary_fields(route, &["kind", "providerId", "model", "revision", "configurationFingerprint", "protocol", "label", "toolsVerified"])?;
                    for field in ["providerId", "model", "revision", "configurationFingerprint", "protocol"] {
                        if route.get(field).is_some_and(|value| !value.is_string()) { return Err(format!("执行汇总：原生目标 {field} 必须为文本")); }
                    }
                    if route.get("label").is_some_and(|value| value.as_str().is_none_or(|label| label.chars().any(char::is_control))) {
                        return Err("执行汇总：原生目标名称无效".into());
                    }
                    if route.get("toolsVerified").is_some_and(|value| !value.is_boolean()) { return Err("执行汇总：原生工具能力状态无效".into()); }
                } else {
                    summary_fields(route, &["kind", "agentKind", "adapter", "backendInstance", "providerId", "model"])?;
                }
            }
            if let Some(generation) = config.get("generation") { summary_fields(generation, &["model", "reasoningEffort", "temperature", "maxTokens", "timeoutSeconds"])?; }
        }
    }
    if let Some(confirmed) = value.get("confirmed") {
        summary_fields(confirmed, &["model", "reasoningEffort", "temperature", "maxTokens", "timeoutSeconds", "providerId", "agentKind", "adapter"])?;
    }
    if let Some(meter) = value.get("contextMeter") {
        context_meter(meter)?;
        if meter.get("budget").is_some_and(|budget| budget["attemptId"] != value["requestId"]) {
            return Err("执行预算：回执不属于该模型attempt".into());
        }
    }
    Ok(())
}

fn scrub_content(value: &mut Value) {
    if value.get("type").and_then(Value::as_str) == Some("raw_analysis") {
        *value = json!("[内部推理内容未记录]");
        return;
    }
    match value {
        Value::Array(items) => items.iter_mut().for_each(scrub_content),
        Value::Object(fields) => {
            let reasoning = fields.get("type").and_then(Value::as_str) == Some("reasoning");
            for (key, entry) in fields.iter_mut() {
                let normalized = key.to_lowercase().replace(['_', '-'], "");
                if matches!(normalized.as_str(), "arguments" | "rawinput" | "input" | "prompt" | "instructions" | "requestbody" | "requestheaders" | "rawanalysis" | "chainofthought" | "internalreasoning") {
                    *entry = json!("[请求内容未记录]");
                } else if (reasoning && key == "content") || entry.get("type").and_then(Value::as_str) == Some("raw_analysis") {
                    *entry = json!("[内部推理内容未记录]");
                } else {
                    scrub_content(entry);
                }
            }
        }
        Value::String(content) => {
            static INLINE_SECRET: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
            let pattern = INLINE_SECRET.get_or_init(|| regex::Regex::new(r#"(?i)\b(client_secret|refresh_token|access_token|password|api[_-]?key|apikey|passwd|secret|token|authorization|cookie)["']?\s*([=:])\s*(?:"[^"]*"|'[^']*'|[^\s&"',;)#]+)"#).expect("fixed credential pattern"));
            *content = pattern.replace_all(content, "$1$2***").into_owned();
            static URL_SECRET: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
            let pattern = URL_SECRET.get_or_init(|| regex::Regex::new(r"(?i)(https?://)[^\s/@:]+:[^\s/@]+@").expect("fixed URL credential pattern"));
            *content = pattern.replace_all(content, "$1***@").into_owned();
        }
        _ => {}
    }
}

pub(super) fn stream_activity(value: &Value, attempt: &Value) -> CoreResult<Value> {
    let object = value.as_object().ok_or("执行过程：记录必须为对象")?;
    if value.to_string().len() > 2 * 1024 * 1024 { return Err("执行过程：记录超过2MB上限".into()); }
    let started = time(&value["startedAt"])?;
    let updated = time(&value["updatedAt"])?;
    if updated < started || !phase(&value["phase"]) { return Err("执行过程：阶段或时间顺序无效".into()); }
    if let Some(finished) = value.get("finishedAt") {
        if time(finished)? < updated { return Err("执行过程：结束时间早于最后事件".into()); }
    }
    if let Some(identity) = value.get("operationId") {
        let operation = identity.as_str().ok_or("执行过程：请求标识无效")?;
        if operation != text(attempt, "id") && operation != text(attempt, "uiOperationId") {
            return Err("执行过程：记录不属于该生成请求".into());
        }
    }
    for key in ["operationId", "threadId", "turnId", "adapter", "status"] {
        if let Some(field) = value.get(key) {
            if field.as_str().is_none_or(|content| content.len() > 200 || content.chars().any(char::is_control)) {
                return Err(format!("执行过程：{key} 字段无效"));
            }
        }
    }
    if value.get("status").is_some_and(|status| !matches!(status.as_str(), Some("generating" | "running" | "completed" | "failed" | "cancelled" | "interrupted" | "superseded" | "partial"))) {
        return Err("执行过程：运行状态无效".into());
    }
    for key in ["summary", "error", "observability"] {
        if value.get(key).is_some_and(|field| !field.is_string()) { return Err(format!("执行过程：{key} 必须为文本")); }
    }
    if let Some(summary) = value.get("execution") { execution_summary(summary)?; }
    if let Some(meter) = value.get("contextMeter") {
        context_meter(meter)?;
    }
    let milestones = value["milestones"].as_array().ok_or("执行过程：阶段记录必须为数组")?;
    if milestones.len() > 8 { return Err("执行过程：阶段记录超过上限".into()); }
    let mut last_time = started;
    for milestone in milestones {
        let at = time(&milestone["at"])?;
        if !phase(&milestone["phase"]) || at < last_time || at > updated { return Err("执行过程：阶段记录顺序无效".into()); }
        last_time = at;
    }
    if let Some(events) = value.get("events") {
        let events = events.as_array().ok_or("执行过程：事件记录必须为数组")?;
        if events.len() > 120 { return Err("执行过程：事件记录超过120条上限".into()); }
        let mut last_sequence = 0;
        last_time = started;
        for event in events {
            let sequence = event["sequence"].as_u64().filter(|sequence| *sequence > last_sequence).ok_or("执行过程：事件序号必须递增")?;
            let at = time(&event["at"])?;
            if at < last_time || at > updated || !matches!(event["kind"].as_str(), Some("progress" | "tool" | "file" | "usage" | "approval" | "error" | "status")) {
                return Err("执行过程：事件种类或时间无效".into());
            }
            if event["label"].as_str().is_none_or(|content| content.chars().count() > 300) { return Err("执行过程：事件摘要无效".into()); }
            if event.get("detail").is_some_and(|detail| detail.as_str().is_none_or(|content| content.chars().count() > 1800)) { return Err("执行过程：事件详情无效".into()); }
            last_sequence = sequence; last_time = at;
        }
        if value.get("eventCount").is_some_and(|count| count.as_u64().is_none_or(|count| count < last_sequence)) { return Err("执行过程：事件计数无效".into()); }
    }
    let allowed = ["startedAt", "updatedAt", "phase", "milestones", "summary", "summaryExcerpted", "events", "eventCount", "droppedEvents", "operationId", "threadId", "turnId", "adapter", "status", "finishedAt", "error", "usage", "generation", "observability", "execution", "contextMeter"];
    let mut clean = Value::Object(object.iter().filter(|(key, _)| allowed.contains(&key.as_str())).map(|(key, value)| (key.clone(), value.clone())).collect());
    scrub_content(&mut clean);
    crate::diagnostics::sanitize(&mut clean, &[]);
    if let Some(events) = clean.get_mut("events").and_then(Value::as_array_mut) {
        for event in events {
            if let Some(fields) = event.as_object_mut() {
                fields.retain(|key, _| ["sequence", "at", "kind", "label", "detail", "diagnostic"].contains(&key.as_str()));
            }
            if let Some(diagnostic) = event.get_mut("diagnostic") {
                if !diagnostic.is_object() { return Err("执行过程：诊断必须为对象".into()); }
                let serialized = diagnostic.to_string();
                if serialized.chars().count() > 4000 {
                    *diagnostic = json!({"excerpt":serialized.chars().take(4000).collect::<String>(),"truncated":true});
                }
            }
        }
    }
    for (key, limit) in [("summary", 12000), ("error", 1800), ("observability", 500)] {
        if let Some(content) = clean.get(key).and_then(Value::as_str).map(str::to_string) {
            let excerpt = if key == "summary" { content.chars().rev().take(limit).collect::<String>().chars().rev().collect::<String>() }
                else { content.chars().take(limit).collect::<String>() };
            if key == "summary" && content.chars().count() > limit { clean["summaryExcerpted"] = json!(true); }
            clean[key] = json!(excerpt);
        }
    }
    Ok(clean)
}

/// Validates and redacts several operation shapes; callers bind the enclosing run/backend.
pub(crate) fn model_activity(value: &Value) -> CoreResult<Value> {
    if value.to_string().len() > 512 * 1024 { return Err("执行过程：模型活动超过保存上限".into()); }
    let validate = |entry: &Value| stream_activity(entry, &json!({"id":entry["operationId"]}));
    let mut clean = validate(value)?;
    if let Some(history) = value.get("operations") {
        let history = history.as_array().ok_or("执行过程：操作历史必须为数组")?;
        if history.len() > 1000 { return Err("执行过程：操作历史超过保存上限".into()); }
        clean["operations"] = json!(history.iter().map(validate).collect::<CoreResult<Vec<_>>>()?);
    }
    Ok(clean)
}
