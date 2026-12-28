//! Configuration edits share ModelRun ownership and transaction boundaries.
use crate::{err, id, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub(crate) fn config_fingerprint(value: &Value) -> String {
    let mut value = value.clone();
    if let Some(object) = value.as_object_mut() {
        for key in ["configFingerprint", "history", "historyError", "isDefault"] {
            object.remove(key);
        }
    }
    crate::model_runs::fingerprint(&value)
}

pub(crate) fn supported(kind: &str) -> bool {
    matches!(
        kind,
        "template" | "research-role" | "automation-task" | "research-graph"
    )
}

fn allowed_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "template" => &[
            "name",
            "description",
            "mode",
            "language",
            "maxCharacters",
            "steps",
            "merge",
        ],
        "research-role" => &[
            "name",
            "track",
            "question",
            "background",
            "analysisFocus",
            "instructions",
            "reportTemplate",
            "generation",
            "generationByAgent",
            "sourceWorkspace",
            "diaryPath",
            "localResources",
            "libraryScopes",
            "lookbackDays",
            "queryGroups",
            "maxSourceRequests",
            "perQuery",
            "maxCandidates",
            "maxReadingTasks",
            "readingCharacters",
            "weights",
            "minimumTargets",
            "maximumDisplay",
            "maximumTotalDisplay",
            "maximumManualDisplay",
            "minimumCoreFit",
            "impactFactorPolicy",
            "journalPreferences",
            "includeConferences",
            "includePreprints",
            "requiredTerms",
            "excludedTerms",
            "deferredTopics",
            "primaryStage",
            "boundaries",
            "stages",
            "workflowInputs",
            "specialRules",
            "calendarYears",
            "earlyPaperExceptions",
            "researchFitPolicy",
        ],
        "automation-task" => &[
            "name",
            "query",
            "schedule",
            "windowDays",
            "days",
            "limit",
            "queries",
            "workingDirectory",
        ],
        "research-graph" => &["nodes", "edges"],
        _ => &[],
    }
}

pub(crate) fn role_proposal_schema(mode: &str) -> Value {
    let mut after = serde_json::Map::new();
    for key in allowed_fields("research-role") {
        after.insert((*key).into(), json!({}));
    }
    for (key, maximum) in [("name", 120), ("question", 3000)] {
        after.insert(
            key.into(),
            json!({"type":"string","minLength":1,"maxLength":maximum,"format":"multiline"}),
        );
    }
    after.insert(
        "instructions".into(),
        json!({"type":"string","maxLength":20000,"format":"multiline"}),
    );
    let generation = json!({"type":"object","additionalProperties":false,"properties":{
        "model":{"type":["string","null"],"maxLength":120},
        "reasoningEffort":{"type":["string","null"],"maxLength":40},
        "timeoutSeconds":{"type":"integer","minimum":5,"maximum":600},
        "temperature":{"type":"number","minimum":0,"maximum":2},
        "maxTokens":{"type":"integer","minimum":1,"maximum":200000}
    },"description":"仅为当前角色保存公开生成参数；null 模型或思考程度表示使用当前后端默认值，不变更连接或登录。"});
    after.insert("generation".into(), generation.clone());
    after.insert(
        "generationByAgent".into(),
        json!({"type":"object","additionalProperties":false,
        "properties":{"codex":generation,"claude-code":generation}}),
    );
    after.insert(
        "calendarYears".into(),
        json!({"type":"integer","minimum":1,"maximum":100}),
    );
    after.insert(
        "researchFitPolicy".into(),
        json!({"type":"object","additionalProperties":false,
        "required":["mode"],"properties":{"mode":{"type":"string","enum":["configured"]}}}),
    );
    after.insert("workflowInputs".into(), json!({"type":"array","maxItems":24,"items":{
        "type":"object","additionalProperties":false,"required":["id","kind","path"],"properties":{
            "id":{"type":"string","minLength":1,"maxLength":80},
            "label":{"type":"string","maxLength":200,"format":"multiline"},
            "kind":{"type":"string","enum":["profile","rules","history","context","readable-index"]},
            "path":{"type":"string","minLength":1,"maxLength":2000,"description":"已明确选择的科研文本绝对路径；提交和保存不读取该文件。"},
            "required":{"type":"boolean"},"lineStart":{"type":"integer","minimum":1},"lineEnd":{"type":"integer","minimum":1}
        }
    }}));
    after.insert("earlyPaperExceptions".into(), json!({"type":"array","maxItems":30,"items":{
        "type":"object","additionalProperties":false,"required":["reason"],"properties":{
            "doi":{"type":"string","maxLength":2000},"title":{"type":"string","maxLength":2000,"format":"multiline"},
            "reason":{"type":"string","minLength":1,"maxLength":1000,"format":"multiline"}
        },"description":"提供 DOI 或题名及具体方法价值依据；早期论文不占新核心配额。"
    }}));
    for (key, minimum, maximum) in [
        ("maxSourceRequests", 1, 200),
        ("perQuery", 1, 100),
        ("maxCandidates", 1, 1000),
        ("maximumTotalDisplay", 1, 20),
        ("maximumManualDisplay", 0, 20),
        ("maxReadingTasks", 0, 10),
        ("readingCharacters", 2000, 100000),
    ] {
        after.insert(
            key.into(),
            json!({"type":"integer","minimum":minimum,"maximum":maximum}),
        );
    }
    after.insert("queryGroups".into(), json!({"type":"array","minItems":1,"maxItems":30,"items":{
        "type":"object","additionalProperties":false,
        "properties":{
            "id":{"type":"string","minLength":1,"maxLength":120,"format":"multiline","description":"检索组标识；不同组必须使用不同标识，区别于应用分配的角色身份 after.id"},
            "label":{"type":"string","minLength":1,"maxLength":200,"format":"multiline"},
            "terms":{"type":"array","minItems":1,"maxItems":40,"items":{"type":"string","minLength":1,"maxLength":300,"format":"multiline"}},
            "weight":{"type":"number","minimum":0,"maximum":5},
            "minimumQueries":{"type":"object","additionalProperties":false,"required":["OpenAlex","Crossref"],
                "description":"两个来源的查询数均为非负整数，且各自不能超过本组 terms 的数量；0 保留为明确的零查询预算",
                "properties":{"OpenAlex":{"type":"integer","minimum":0,"maximum":40},"Crossref":{"type":"integer","minimum":0,"maximum":40}}},
            "enabled":{"type":"boolean"},"candidateBudget":{"type":"integer","minimum":0,"maximum":1000}
        },"required":["id","label","terms","weight","minimumQueries"]
    }}));
    let mut rules = after.clone();
    for key in [
        "track",
        "specialRules",
        "workflowInputs",
        "sourceWorkspace",
        "diaryPath",
        "localResources",
    ] {
        rules.remove(key);
    }
    after.insert("specialRules".into(), json!({"type":"object","additionalProperties":false,"properties":rules,
        "description":"专项配置覆盖。不能更改角色身份、轨道、资料入口、连接或执行状态，也不能嵌套 specialRules。"}));
    json!({"type":"object","additionalProperties":false,"properties":{
        "kind":{"type":"string","enum":["research-role"]},"mode":{"type":"string","enum":[mode]},
        "after":{"type":"object","properties":after,"additionalProperties":false,
            "description":"仅提供配置字段。角色身份 after.id、版本、来源登记和运行状态由应用管理，禁止提供；修改 queryGroups 时提供完整列表。",
            "required":if mode=="create"{json!(["name","question","queryGroups"])}else{json!([])}},
        "explanation":{"type":"string","format":"multiline"}
    },"required":["kind","mode","after"]})
}

fn fields(value: &Value, allowed: &[&str], label: &str) -> CoreResult<()> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("{label}必须为对象。"))?;
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("{label}含有未支持或受保护的字段。"));
    }
    Ok(())
}

fn merge_fields(before: &Value, after: &Value, kind: &str) -> CoreResult<Value> {
    fields(after, allowed_fields(kind), "配置建议")?;
    if after.as_object().is_some_and(|object| object.is_empty()) {
        return Err("配置建议没有修改字段。".into());
    }
    let mut merged = before.clone();
    for (key, value) in after.as_object().unwrap() {
        merged[key] = value.clone();
    }
    Ok(merged)
}

fn new_role(object_id: &str) -> Value {
    json!({"id":object_id,"track":"main","background":"","analysisFocus":"","reportTemplate":"",
        "sourceWorkspace":"","diaryPath":"","localResources":[],"libraryScopes":[],"lookbackDays":[365],
        "maxSourceRequests":20,"perQuery":25,"maxCandidates":100,"maxReadingTasks":0,"readingCharacters":100000,
        "weights":{"keyword":0.2,"reading_value":0.2,"research_fit":0.6},"minimumTargets":{"A":0},
        "maximumDisplay":{"A":6,"B":6,"C":0},"maximumTotalDisplay":6,"maximumManualDisplay":5,"minimumCoreFit":7,
        "impactFactorPolicy":{"mode":"advisory","minimum":null,"unknownAction":"keep"},
        "journalPreferences":{"high":[],"medium":[],"additional":[]},"includeConferences":true,"includePreprints":true,
        "requiredTerms":[],"excludedTerms":[],"deferredTopics":[],"primaryStage":"","boundaries":[],"stages":[],
        "origin":{"kind":"local-user-policy","liveLibrary":false},"sourceSchedule":{"status":"PAUSED","registered":false}})
}

pub(crate) fn target_before(
    core: &Core,
    db: &Connection,
    target: &Value,
    origin: &Value,
) -> CoreResult<Value> {
    let kind = text(target, "kind");
    let mode = text(target, "mode");
    let module = text(origin, "module");
    let valid_module = match kind {
        "template" => matches!(module, "templates" | "summaries"),
        "research-role" => matches!(module, "discovery" | "research"),
        "automation-task" => module == "automation",
        "research-graph" => module == "research",
        _ => false,
    };
    if !valid_module {
        return Err("配置修改目标与业务模块不同。".into());
    }
    if mode == "create" && kind != "research-graph" {
        if !text(target, "id").is_empty() || origin["objectId"].is_string() {
            return Err("新配置由 Core 分配独立身份，不能覆盖已有对象。".into());
        }
        return Ok(
            json!({"kind":kind,"mode":mode,"id":id(match kind {"template"=>"custom","research-role"=>"role",_=>"task"}),"before":null,"beforeFingerprint":crate::model_runs::fingerprint(&Value::Null)}),
        );
    }
    if mode != "update" {
        return Err("该配置目标只支持修改已有对象。".into());
    }
    let object_id = text(target, "id");
    if !crate::reading::valid_id(object_id)
        || (origin["objectId"].is_string() && origin["objectId"] != object_id)
    {
        return Err("配置修改目标身份与当前业务对象不同。".into());
    }
    let mut before = read(core, db, kind, object_id)?;
    let expected = text(target, "expectedFingerprint");
    if expected.is_empty()
        || (expected != text(&before, "configFingerprint")
            && !(kind == "template" && expected == text(&before, "fingerprint")))
    {
        return Err("原配置指纹已变化，请重新读取后生成建议。".into());
    }
    if kind == "research-graph" {
        if text(target, "expectedUpdatedAt").is_empty()
            || target["expectedUpdatedAt"] != before["updatedAt"]
        {
            return Err("原图谱已更新，请重新读取。".into());
        }
    } else {
        let version = if kind == "template" {
            &before["version"]
        } else {
            &before["configVersion"]
        };
        if target["expectedVersion"].as_u64().is_none() || &target["expectedVersion"] != version {
            return Err("原配置版本已变化，请重新读取。".into());
        }
        if target
            .get("expectedUpdatedAt")
            .is_some_and(|value| value != &before["updatedAt"])
        {
            return Err("原配置保存时间已变化，请重新读取。".into());
        }
    }
    // Described templates normalise old fields; retain the raw row in the immutable snapshot.
    if kind == "template" {
        let raw: Option<String> = db
            .query_row(
                "SELECT data FROM summary_templates WHERE id=?1",
                [object_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| err("模板原始快照", error))?;
        before["storedConfiguration"] = raw
            .map(|raw| {
                serde_json::from_str::<Value>(&raw).map_err(|error| err("模板原始快照无效", error))
            })
            .transpose()?
            .unwrap_or(Value::Null);
    }
    Ok(
        json!({"kind":kind,"mode":mode,"id":object_id,"before":before,"beforeFingerprint":crate::model_runs::fingerprint(&before)}),
    )
}

fn read(core: &Core, db: &Connection, kind: &str, object_id: &str) -> CoreResult<Value> {
    match kind {
        "template" => core.summary_template_in_transaction(db, object_id),
        "research-role" => core.role_by_id_in_transaction(db, object_id),
        "automation-task" => core.task_read_in_transaction(db, object_id),
        "research-graph" => core.graph_read_in_transaction(db, object_id),
        _ => Err("配置类型无效。".into()),
    }
}

fn configuration(target: &Value, after: &Value) -> CoreResult<Value> {
    let kind = text(target, "kind");
    let before = if target["mode"] == "create" {
        if kind == "research-role" {
            new_role(text(target, "id"))
        } else {
            json!({})
        }
    } else {
        target["before"].clone()
    };
    merge_fields(&before, after, kind)
}

fn text_list(value: &Value, maximum: usize, label: &str) -> CoreResult<()> {
    let list = value
        .as_array()
        .ok_or_else(|| format!("{label}必须为文本数组。"))?;
    if list.len() > maximum
        || list.iter().any(|item| {
            !item
                .as_str()
                .is_some_and(|item| item.chars().count() <= 2000 && !item.contains('\0'))
        })
    {
        return Err(format!("{label}数量或文本格式无效。"));
    }
    Ok(())
}

fn validate_role_fields(after: &Value) -> CoreResult<()> {
    for key in [
        "name",
        "track",
        "question",
        "background",
        "analysisFocus",
        "instructions",
        "reportTemplate",
        "sourceWorkspace",
        "diaryPath",
        "primaryStage",
    ] {
        if after.get(key).is_some_and(|value| !value.is_string()) {
            return Err(format!("调研角色 {key} 必须为文本。"));
        }
    }
    for key in ["generation", "generationByAgent"] {
        if let Some(value) = after.get(key) {
            if key == "generationByAgent" {
                fields(value, &["codex", "claude-code"], "角色 Agent 生成设置")?;
                for config in value.as_object().unwrap().values() {
                    validate_role_generation(config)?;
                }
            } else {
                validate_role_generation(value)?;
            }
        }
    }
    if let Some(inputs) = after.get("workflowInputs") {
        for input in inputs.as_array().ok_or("调研资料须为文件列表")? {
            fields(
                input,
                &[
                    "id",
                    "label",
                    "kind",
                    "path",
                    "required",
                    "lineStart",
                    "lineEnd",
                ],
                "调研资料",
            )?;
            for (key, maximum) in [("id", 80), ("label", 200), ("kind", 40), ("path", 2000)] {
                if input.get(key).is_some_and(|value| {
                    !value
                        .as_str()
                        .is_some_and(|text| text.chars().count() <= maximum && !text.contains('\0'))
                }) {
                    return Err(format!("调研资料 {key} 文本无效。"));
                }
            }
        }
    }
    if let Some(policy) = after.get("researchFitPolicy") {
        fields(policy, &["mode"], "研究适配规则")?;
    }
    if let Some(exceptions) = after.get("earlyPaperExceptions") {
        for paper in exceptions.as_array().ok_or("早期论文例外须为列表")? {
            fields(paper, &["doi", "title", "reason"], "早期论文例外")?;
            for (key, maximum) in [("doi", 2000), ("title", 2000), ("reason", 1000)] {
                if paper.get(key).is_some_and(|value| {
                    !value
                        .as_str()
                        .is_some_and(|text| text.chars().count() <= maximum && !text.contains('\0'))
                }) {
                    return Err(format!("早期论文例外 {key} 文本无效。"));
                }
            }
        }
    }
    if let Some(rules) = after.get("specialRules") {
        fields(rules, allowed_fields("research-role"), "专项覆盖规则")?;
        if [
            "track",
            "specialRules",
            "workflowInputs",
            "sourceWorkspace",
            "diaryPath",
            "localResources",
        ]
        .iter()
        .any(|key| rules.get(*key).is_some())
        {
            return Err("专项覆盖规则不能更改轨道、资料入口或嵌套专项规则。".into());
        }
        validate_role_fields(rules)?;
    }
    for key in [
        "localResources",
        "requiredTerms",
        "excludedTerms",
        "deferredTopics",
        "boundaries",
    ] {
        if let Some(value) = after.get(key) {
            text_list(value, 100, key)?;
        }
    }
    for key in ["includeConferences", "includePreprints"] {
        if after.get(key).is_some_and(|value| !value.is_boolean()) {
            return Err(format!("调研角色 {key} 必须为布尔值。"));
        }
    }
    for (key, allowed) in [
        ("weights", &["keyword", "reading_value", "research_fit"][..]),
        (
            "impactFactorPolicy",
            &["mode", "minimum", "unknownAction"][..],
        ),
        ("minimumTargets", &["A", "B", "C", "XA", "XB", "XC"][..]),
        ("maximumDisplay", &["A", "B", "C", "XA", "XB", "XC"][..]),
        ("journalPreferences", &["high", "medium", "additional"][..]),
    ] {
        if let Some(value) = after.get(key) {
            fields(value, allowed, key)?;
        }
    }
    if let Some(value) = after.get("weights") {
        let values: Vec<_> = value.as_object().unwrap().values().collect();
        if values.len() != 3
            || values
                .iter()
                .any(|value| !value.as_f64().is_some_and(|n| (0.0..=1.0).contains(&n)))
            || (values
                .iter()
                .map(|value| value.as_f64().unwrap())
                .sum::<f64>()
                - 1.0)
                .abs()
                > 0.0001
        {
            return Err("评分权重须合计为100%。".into());
        }
    }
    if let Some(value) = after.get("minimumCoreFit") {
        if !value.as_f64().is_some_and(|n| (0.0..=10.0).contains(&n)) {
            return Err("研究适配阈值须为0至10。".into());
        }
    }
    if let Some(value) = after
        .get("impactFactorPolicy")
        .and_then(|value| value.get("minimum"))
    {
        if !value.is_null() && !value.as_f64().is_some_and(|n| (0.0..=500.0).contains(&n)) {
            return Err("最低影响因子无效。".into());
        }
    }
    if let Some(value) = after.get("journalPreferences") {
        for value in value.as_object().unwrap().values() {
            text_list(value, 300, "期刊列表")?;
        }
    }
    if let Some(groups) = after.get("queryGroups") {
        for group in groups.as_array().ok_or("检索主题组必须为数组。")? {
            fields(
                group,
                &[
                    "id",
                    "label",
                    "terms",
                    "weight",
                    "minimumQueries",
                    "enabled",
                    "candidateBudget",
                ],
                "检索主题组",
            )?;
            fields(
                &group["minimumQueries"],
                &["OpenAlex", "Crossref"],
                "来源查询预算",
            )?;
            if group
                .get("enabled")
                .is_some_and(|value| !value.is_boolean())
                || group
                    .get("candidateBudget")
                    .is_some_and(|value| !value.as_u64().is_some_and(|n| n <= 1000))
            {
                return Err("检索主题组执行预算无效。".into());
            }
        }
    }
    if let Some(scopes) = after.get("libraryScopes") {
        let scopes = scopes.as_array().ok_or("文献库范围必须为数组。")?;
        if scopes.len() > 100 {
            return Err("文献库范围过多。".into());
        }
        for scope in scopes {
            fields(scope, &["path", "include_descendants"], "文献库范围")?;
            if !scope["path"]
                .as_str()
                .is_some_and(|path| !path.trim().is_empty() && path.chars().count() <= 2000)
                || !scope["include_descendants"].is_boolean()
            {
                return Err("文献库范围格式无效。".into());
            }
        }
    }
    if let Some(stages) = after.get("stages") {
        let stages = stages.as_array().ok_or("研究阶段必须为数组。")?;
        if stages.len() > 30 {
            return Err("研究阶段过多。".into());
        }
        for stage in stages {
            fields(stage, &["id", "label", "priority"], "研究阶段")?;
            if !stage["id"].is_string()
                || !stage["label"].is_string()
                || !stage["priority"].as_u64().is_some_and(|n| n <= 100)
            {
                return Err("研究阶段格式无效。".into());
            }
        }
    }
    Ok(())
}

fn validate_role_generation(value: &Value) -> CoreResult<()> {
    fields(
        value,
        &[
            "model",
            "reasoningEffort",
            "timeoutSeconds",
            "temperature",
            "maxTokens",
        ],
        "角色生成设置",
    )?;
    for (key, maximum) in [("model", 120), ("reasoningEffort", 40)] {
        if let Some(value) = value.get(key).filter(|value| !value.is_null()) {
            let value = value
                .as_str()
                .ok_or("角色模型和思考程度必须为文本或默认值。")?;
            if value.chars().count() > maximum
                || value.chars().any(char::is_control)
                || key == "model"
                    && (value.to_lowercase().starts_with("sk-")
                        || value.to_lowercase().starts_with("bearer "))
            {
                return Err("角色模型或思考程度无效；认证资料不能放入生成设置。".into());
            }
        }
    }
    for (key, low, high) in [("timeoutSeconds", 5, 600), ("maxTokens", 1, 200000)] {
        if value.get(key).is_some_and(|value| {
            !value
                .as_u64()
                .is_some_and(|number| (low..=high).contains(&number))
        }) {
            return Err(format!("角色生成设置 {key} 须为 {low} 至 {high} 的整数。"));
        }
    }
    if value.get("temperature").is_some_and(|value| {
        !value
            .as_f64()
            .is_some_and(|number| (0.0..=2.0).contains(&number))
    }) {
        return Err("角色生成温度须为0至2。".into());
    }
    Ok(())
}

pub(crate) fn validate_task_config(task: &Value) -> CoreResult<()> {
    if !task.is_object() {
        return Err("自动任务配置必须为对象。".into());
    }
    for (key, maximum) in [("name", 200), ("query", 3000)] {
        if !task[key].as_str().is_some_and(|value| {
            !value.trim().is_empty() && value.chars().count() <= maximum && !value.contains('\0')
        }) {
            return Err(format!("自动任务 {key} 为空或格式无效。"));
        }
    }
    if task
        .get("schedule")
        .is_some_and(|value| !matches!(value.as_str(), Some("manual" | "daily" | "weekly")))
    {
        return Err("任务周期只支持手动、每日或每周。".into());
    }
    for (key, maximum) in [("windowDays", 1825), ("days", 1825), ("limit", 40)] {
        if task
            .get(key)
            .is_some_and(|value| !value.as_u64().is_some_and(|n| (1..=maximum).contains(&n)))
        {
            return Err(format!("自动任务 {key} 须为1至{maximum}的整数。"));
        }
    }
    if let Some(queries) = task.get("queries") {
        let queries = queries.as_array().ok_or("任务查询变体必须为数组。")?;
        if queries.len() > 3
            || queries.iter().any(|query| {
                !query.as_str().is_some_and(|query| {
                    !query.trim().is_empty()
                        && query.chars().count() <= 3000
                        && !query.contains('\0')
                })
            })
        {
            return Err("任务最多保存3个有效查询变体。".into());
        }
    }
    if task
        .get("workingDirectory")
        .is_some_and(|value| !value.is_null() && !value.is_string())
    {
        return Err("任务工作目录必须为文本或空值。".into());
    }
    Ok(())
}

pub(crate) fn merge_task_fields(task: &mut Value, after: &Value) -> CoreResult<()> {
    if let Some(value) = after.get("workingDirectory") {
        crate::agent_identity::working_directory(value)?;
    }
    *task = merge_fields(task, after, "automation-task")?;
    validate_task_config(task)
}

pub(crate) fn validate_proposal(value: &Value, target: &Value) -> CoreResult<()> {
    if value.get("sourceCompatibility").is_some() {
        return Err("普通配置建议不能提供来源兼容性登记。".into());
    }
    let kind = text(target, "kind");
    let after = &value["after"];
    let merged = configuration(target, after)?;
    match kind {
        "template" => {
            for key in ["name", "description", "mode", "language"] {
                if after.get(key).is_some_and(|value| !value.is_string()) {
                    return Err(format!("模板 {key} 必须为文本。"));
                }
            }
            if let Some(steps) = after.get("steps") {
                for step in steps.as_array().ok_or("模板步骤必须为数组。")? {
                    fields(step, &["id", "title", "prompt", "focus"], "模板步骤")?;
                    for key in ["id", "title", "prompt"] {
                        if step.get(key).is_some_and(|value| !value.is_string()) {
                            return Err(format!("模板步骤 {key} 必须为文本。"));
                        }
                    }
                    if let Some(focus) = step.get("focus") {
                        text_list(focus, 7, "模板章节范围")?;
                    }
                }
            }
            if let Some(merge) = after.get("merge").filter(|value| !value.is_null()) {
                fields(merge, &["prompt"], "模板整合步骤")?;
                if !merge["prompt"].is_string() {
                    return Err("模板整合提示词必须为文本。".into());
                }
            }
            let checked = crate::summaries::templates::check(&merged);
            if !checked.errors.is_empty() {
                return Err(format!("模板建议无效：{}", json!(checked.errors)));
            }
        }
        "research-role" => {
            validate_role_fields(after)?;
            crate::research_roles::validate_role(&merged)?;
            if let Some(rules) = merged.get("specialRules") {
                let mut effective = merged.clone();
                for (key, value) in rules.as_object().ok_or("专项覆盖规则须为对象")? {
                    effective[key] = value.clone();
                }
                crate::research_roles::validate_role(&effective)?;
            }
        }
        "automation-task" => {
            if let Some(value) = after.get("workingDirectory") {
                crate::agent_identity::working_directory(value)?;
            }
            validate_task_config(&merged)?;
        }
        "research-graph" => {
            if !after["nodes"].is_array() || !after["edges"].is_array() {
                return Err("关系图建议需要完整节点和引用边数组。".into());
            }
            let nodes = merged["nodes"].as_array().ok_or("关系图需要节点数组。")?;
            let edges = merged["edges"].as_array().ok_or("关系图需要引用边数组。")?;
            if nodes.is_empty() || nodes.len() > 300 || edges.len() > 600 {
                return Err("关系图需要1至300节点，最多600条边。".into());
            }
            for node in nodes {
                fields(node, &["id", "position"], "关系图节点")?;
                if !crate::reading::valid_id(text(node, "id")) {
                    return Err("关系图文献ID无效。".into());
                }
                if let Some(position) = node.get("position") {
                    fields(position, &["x", "y"], "关系图布局")?;
                    if ["x", "y"]
                        .iter()
                        .any(|key| !position[key].as_f64().is_some_and(f64::is_finite))
                    {
                        return Err("关系图坐标必须为有限数字。".into());
                    }
                }
            }
            for edge in edges {
                fields(edge, &["source", "target"], "关系图引用边")?;
                if !crate::reading::valid_id(text(edge, "source"))
                    || !crate::reading::valid_id(text(edge, "target"))
                {
                    return Err("关系图引用边ID无效。".into());
                }
            }
        }
        _ => return Err("配置建议类型无效。".into()),
    }
    Ok(())
}

pub(crate) fn apply_in_transaction(
    core: &Core,
    db: &Connection,
    target: &Value,
    proposal: &Value,
    origin: &Value,
) -> CoreResult<Value> {
    validate_proposal(proposal, target)?;
    let kind = text(target, "kind");
    let creating = target["mode"] == "create";
    if !creating {
        let before = &target["before"];
        let current = target_before(
            core,
            db,
            &json!({"kind":kind,"mode":"update","id":target["id"],"expectedVersion":if kind=="template"{&before["version"]}else{&before["configVersion"]},"expectedFingerprint":before["configFingerprint"],"expectedUpdatedAt":before["updatedAt"]}),
            origin,
        )?;
        if current["beforeFingerprint"] != target["beforeFingerprint"] {
            return Err("原配置内容或历史已变化，旧建议没有覆盖它。".into());
        }
    } else if origin["objectId"] != target["id"] {
        return Err("新配置的任务归属身份无效。".into());
    }
    let mut merged = configuration(target, &proposal["after"])?;
    merged["id"] = target["id"].clone();
    let before = &target["before"];
    match kind {
        "template" => {
            let args=if creating {json!({"template":merged})} else {json!({"template":merged,"agentEdit":true,"confirmed":true,"expectedVersion":before["version"],"expectedUpdatedAt":before["updatedAt"],"expectedFingerprint":before["fingerprint"]})};
            core.template_save_in_transaction(db,&args,if creating{Some(text(target,"id"))}else{None})
        }
        "research-role" => core.role_save_in_transaction(db,&json!({"role":merged,"expectedVersion":if creating{json!(0)}else{before["configVersion"].clone()},"expectedFingerprint":if creating{Value::Null}else{before["configFingerprint"].clone()}}),"agent-edit"),
        "automation-task" => core.task_save_in_transaction(db,&json!({"task":merged,"expectedVersion":before["configVersion"],"expectedFingerprint":before["configFingerprint"]}),if creating{Some(text(target,"id"))}else{None},"agent-edit"),
        "research-graph" => core.graph_save_in_transaction(db,&merged),
        _ => Err("配置建议类型无效。".into()),
    }
}

pub(crate) fn history(db: &Connection, kind: &str, object_id: &str) -> CoreResult<Vec<Value>> {
    if !matches!(kind, "research-role" | "automation-task") || !crate::reading::valid_id(object_id)
    {
        return Err("配置历史对象无效。".into());
    }
    let key = format!("configurationHistory:{kind}:{object_id}");
    let raw: Option<String> = db
        .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .map_err(|error| err("配置历史读取", error))?;
    let entries: Vec<Value> = raw
        .map(|raw| serde_json::from_str(&raw).map_err(|error| err("配置历史无效，原件保留", error)))
        .transpose()?
        .unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    for entry in &entries {
        if !crate::reading::valid_id(text(entry, "id"))
            || !seen.insert(text(entry, "id"))
            || entry["kind"] != kind
            || entry["objectId"] != object_id
            || entry["configuration"]["id"] != object_id
            || !entry["configuration"].is_object()
        {
            return Err("配置历史身份或结构无效，原件保留。".into());
        }
    }
    Ok(entries)
}

pub(crate) fn append_history(
    db: &Connection,
    kind: &str,
    object_id: &str,
    before: &Value,
    reason: &str,
) -> CoreResult<()> {
    let mut entries = history(db, kind, object_id)?;
    if before["id"] != object_id {
        return Err("配置历史与原对象身份不同。".into());
    }
    let mut configuration = before.clone();
    if let Some(object) = configuration.as_object_mut() {
        object.remove("configFingerprint");
    }
    entries.push(json!({"id":id("config-version"),"kind":kind,"objectId":object_id,"savedAt":now(),"reason":reason,"configuration":configuration}));
    db.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",params![format!("configurationHistory:{kind}:{object_id}"),serde_json::to_string(&entries).map_err(|error|err("配置历史编码",error))?,now()]).map_err(|error|err("配置历史保存",error))?;
    Ok(())
}

pub(crate) fn history_configuration(
    db: &Connection,
    kind: &str,
    object_id: &str,
    history_id: &str,
) -> CoreResult<Value> {
    history(db, kind, object_id)?
        .into_iter()
        .find(|entry| entry["id"] == history_id)
        .map(|entry| entry["configuration"].clone())
        .ok_or("没有找到该对象的历史配置。".into())
}
