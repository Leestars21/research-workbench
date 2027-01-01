//! Research roles keep screening policy separate from the Agent which executes analysis.
//! All source workspace reads are read-only; this module never invokes its legacy runner.
use crate::{err, hash, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{collections::HashSet, fs, path::Path};

#[cfg(test)]
mod defaults_tests;
#[cfg(test)]
mod edge_tests;
mod library;
mod decisions;
mod review;
#[cfg(test)]
mod review_tests;
mod run;
mod scoring;
#[cfg(test)]
mod tests;
mod workflow;
#[cfg(test)]
mod workflow_tests;

const ROLE_SETTING: &str = "researchRoles";
const SOURCE_FILES: [&str; 4] = [
    "current_research_profile.json",
    "uq_query_groups.json",
    "priority_journals.json",
    "extension_reading_config.json",
];

// Only the fresh bundled policy uses generic release defaults. Explicit imports
// and persisted role objects keep their established semantics.
fn bundled_roles() -> Vec<Value> {
    let defaults = crate::release_defaults::bundled()
        .expect("Fresh generic release defaults must pass targeted validation before build");
    bundled_roles_from_defaults(&defaults)
}

fn bundled_roles_from_defaults(defaults: &crate::release_defaults::ReleaseDefaults) -> Vec<Value> {
    roles_from_source(
        &defaults.profile, &defaults.groups, &defaults.journals, &defaults.extension,
        &json!({"kind":"bundled-policy","updatedOn":defaults.profile["updated_on"],"liveLibrary":false}),
    )
    .into_iter().enumerate().map(|(index, mut role)| {
        if index == 0 {
            role["enabled"] = json!(true);
            role["name"] = defaults.profile["main_role"]["name"].clone();
        } else {
            role["name"] = defaults.extension["role"]["name"].clone();
        }
        role
    }).collect()
}

fn role_groups(value: &Value) -> Vec<Value> {
    value.as_array().into_iter().flatten().map(|group| json!({
        "id":group["id"],"label":group["label"],"terms":group["terms"],
        "enabled":group["deferred"]!=true && group["candidate_budget"].as_u64().unwrap_or(1)>0,
        "weight":group["ranking_weight"].as_f64().unwrap_or(1.0),
        "minimumQueries":group["minimum_queries"],"candidateBudget":group["candidate_budget"]
    })).collect()
}

// Source documents can use the older A/B/C spelling or the scorer's XA/XB/XC
// spelling. The explicit consumer slot wins, even if zero, and missing slots
// fall back to the neutral release defaults. Malformed supplied values remain
// visible to validate_role instead of being silently corrected.
fn extension_quotas(source: &Value, fallback: &Value) -> Value {
    let mut quotas = serde_json::Map::new();
    for (grade, legacy) in [("XA", "A"), ("XB", "B"), ("XC", "C")] {
        let value = source.get(grade).or_else(|| source.get(legacy))
            .or_else(|| fallback.get(grade)).or_else(|| fallback.get(legacy))
            .cloned().unwrap_or_else(|| json!(0));
        quotas.insert(grade.to_string(), value);
    }
    Value::Object(quotas)
}

fn configured_text_or(source: &Value, fallback: &Value) -> Value {
    if source.as_str().is_some_and(|value| !value.trim().is_empty()) {
        source.clone()
    } else {
        fallback.clone()
    }
}

fn roles_from_source(
    profile: &Value,
    groups: &Value,
    journals: &Value,
    extension: &Value,
    origin: &Value,
) -> Vec<Value> {
    let neutral = crate::release_defaults::bundled()
        .expect("Bundled release defaults must pass validation");
    let preferences = json!({"high":journals["high"],"medium":journals["medium"],"additional":journals["additional"]});
    let source = origin["path"].as_str().unwrap_or("");
    let resources = if source.is_empty() {
        Vec::new()
    } else {
        let directory = Path::new(source).join("data/runtime/exports/AI可读文献库");
        if directory.is_dir() {
            vec![directory]
        } else {
            Vec::new()
        }
    };
    let base = json!({
        "configVersion":1,"origin":origin,"sourceWorkspace":source,
        "diaryPath":if source.is_empty(){json!("")}else{profile["reading"]["diary_path"].clone()},"libraryScopes":profile["reading"]["library_scopes"],
        "localResources":resources,"includeConferences":true,"includePreprints":true,
        "journalPreferences":preferences,"impactFactorPolicy":{"mode":"advisory","minimum":null,"unknownAction":"keep"},
        "maxSourceRequests":80,"perQuery":25,"maxCandidates":400,"maxReadingTasks":profile["reading"]["maximum_tasks"].as_u64().unwrap_or(2),
        "readingCharacters":100000,"generation":{},"reportTemplate":"先说明本轮覆盖与候选，再按研究适配说明推荐理由、迁移条件和待核查问题。全文笔记采用学术阅读九节结构。",
        "background":profile["thesis_title"],"boundaries":profile["boundaries"],"stages":profile["stages"]
    });
    let mut main = base.clone();
    for (key, value) in json!({
        "id":profile["main_role"].get("id").cloned().unwrap_or_else(|| neutral.profile["main_role"]["id"].clone()),"name":neutral.profile["main_role"]["name"],"track":"main","researchFitPolicy":profile["researchFitPolicy"],
        "question":profile["thesis_title"],"primaryStage":profile["primary_stage"],
        "queryGroups":role_groups(&groups["groups"]),"lookbackDays":[365,730,1095,1825],
        "weights":profile["classification"]["weights"],"minimumCoreFit":profile["classification"]["minimum_core_fit"],
        "minimumTargets":{"A":journals["selection_policy"]["minimum_core_included_a"].as_u64().unwrap_or(2)},
        "maximumDisplay":{"A":6,"B":6,"C":0},"maximumTotalDisplay":profile["summary"]["maximum_candidates"].as_u64().unwrap_or(6),
        "maximumManualDisplay":profile["summary"]["maximum_manual_review"].as_u64().unwrap_or(5),
        "excludedTerms":[],"requiredTerms":[],"deferredTopics":profile["deferred_topics"],
        "analysisFocus":configured_text_or(&profile["main_role"]["analysis_focus"], &neutral.profile["main_role"]["analysis_focus"]),
        "sourceSchedule":{"id":"uq-2","status":"PAUSED","registered":false},
        "expandedPool":journals["expanded_pool"]
    }).as_object().unwrap() { main[key] = value.clone(); }
    let mut extra = base;
    for (key, value) in json!({
        "id":extension["role"].get("id").cloned().unwrap_or_else(|| neutral.extension["role"]["id"].clone()),"name":neutral.extension["role"]["name"],"track":"extension","researchFitPolicy":extension["researchFitPolicy"],
        "question":configured_text_or(&extension["role"]["question"], &neutral.extension["role"]["question"]),
        "primaryStage":profile["primary_stage"],"queryGroups":role_groups(&extension["query_groups"]),
        "enabled":extension["enabled"].as_bool().unwrap_or(false),
        "lookbackDays":extension["lookback_days"],"minimumTargets":extension_quotas(&extension["minimum_targets"], &neutral.extension["minimum_targets"]),
        "maximumDisplay":extension_quotas(&extension["maximum_display"], &neutral.extension["maximum_display"]),"maximumTotalDisplay":extension["maximum_total_display"],
        "maximumManualDisplay":extension["maximum_manual_display"],"weights":{"keyword":0.2,"reading_value":0.2,"research_fit":0.6},
        "minimumCoreFit":7,"requiredTerms":[],"excludedTerms":[],"deferredTopics":[],
        "analysisFocus":extension["reading_position"],"sourceSchedule":{"id":"llm-ai","status":"PAUSED","registered":false},
        "sourceLimits":extension["source_limits"],"seed":extension["seed"],"seedOnce":extension["seed_once"],
        "seedStatus":"history-check-required"
    }).as_object().unwrap() { extra[key] = value.clone(); }
    vec![main, extra]
}

fn bounded_text(value: &Value, key: &str, maximum: usize, required: bool) -> CoreResult<()> {
    let field = text(value, key);
    if (required && field.trim().is_empty())
        || field.chars().count() > maximum
        || field.contains('\0')
    {
        return Err(format!("调研角色：{key} 内容为空、过长或含无效字符"));
    }
    Ok(())
}

pub(crate) fn validate_role(role: &Value) -> CoreResult<()> {
    if !scoring::configured_policy(role) {
        return Err(scoring::POLICY_ERROR.into());
    }
    if !matches!(text(role, "track"), "main" | "extension") {
        return Err("调研角色轨道无效".into());
    }
    for (key, maximum, required) in [
        ("id", 80, true),
        ("name", 120, true),
        ("question", 3000, true),
        ("background", 10000, false),
        ("analysisFocus", 10000, false),
        ("instructions", 20000, false),
        ("reportTemplate", 20000, false),
        ("sourceWorkspace", 2000, false),
        ("diaryPath", 2000, false),
    ] {
        bounded_text(role, key, maximum, required)?;
    }
    if !text(role, "id")
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err("调研角色标识无效".into());
    }
    let windows = role["lookbackDays"]
        .as_array()
        .ok_or("请选择检索年份窗口")?;
    if windows.is_empty()
        || windows.len() > 6
        || windows
            .iter()
            .any(|w| !w.as_u64().is_some_and(|n| (1..=36525).contains(&n)))
    {
        return Err("检索窗口须为1至36525天，最多6个窗口".into());
    }
    let groups = role["queryGroups"].as_array().ok_or("请填写检索主题组")?;
    let mut group_ids = HashSet::new();
    if groups.is_empty() || groups.len() > 30 {
        return Err("调研角色需要1至30个检索组".into());
    }
    for group in groups {
        bounded_text(group, "id", 120, true).map_err(|_| {
            "检索组 id 内容为空、过长或含无效字符；它是组标识，不是应用分配的角色 id。".to_string()
        })?;
        bounded_text(group, "label", 200, true)
            .map_err(|_| "检索组 label 内容为空、过长或含无效字符。".to_string())?;
        if !group_ids.insert(text(group, "id")) {
            return Err("检索组标识重复".into());
        }
        let terms = group["terms"].as_array().ok_or("检索组需要关键词列表")?;
        if terms.is_empty()
            || terms.len() > 40
            || terms.iter().any(|t| {
                !t.as_str()
                    .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 300)
            })
        {
            return Err("每组需要1至40条查询，每条最多300字".into());
        }
        if !group["weight"]
            .as_f64()
            .is_some_and(|n| n.is_finite() && (0.0..=5.0).contains(&n))
        {
            return Err("检索组权重须为0至5".into());
        }
        for source in ["OpenAlex", "Crossref"] {
            if !group["minimumQueries"][source]
                .as_u64()
                .is_some_and(|n| n <= terms.len() as u64)
            {
                return Err(format!(
                    "{}的{source}查询数不能超过关键词数",
                    text(group, "label")
                ));
            }
        }
    }
    for (key, low, high) in [
        ("maxSourceRequests", 1, 200),
        ("perQuery", 1, 100),
        ("maxCandidates", 1, 1000),
        ("maximumTotalDisplay", 1, 20),
        ("maximumManualDisplay", 0, 20),
        ("maxReadingTasks", 0, 10),
        ("readingCharacters", 2000, 100000),
    ] {
        if !role[key]
            .as_u64()
            .is_some_and(|n| (low..=high).contains(&n))
        {
            return Err(format!("调研角色：{key}须为{low}至{high}的整数"));
        }
    }
    if text(role, "track") == "main" {
        let weights = &role["weights"];
        let values: [f64; 3] = ["keyword", "reading_value", "research_fit"]
            .map(|key| weights[key].as_f64().unwrap_or(-1.0));
        if values
            .iter()
            .any(|n| !n.is_finite() || *n < 0.0 || *n > 1.0)
            || (values.iter().sum::<f64>() - 1.0).abs() > 0.0001
        {
            return Err("评分权重须为0至100%，且总和为100%".into());
        }
    }
    let policy = &role["impactFactorPolicy"];
    if !matches!(text(policy, "mode"), "advisory" | "prefer-high" | "strict")
        || !matches!(text(policy, "unknownAction"), "keep" | "exclude")
    {
        return Err("影响因子规则无效".into());
    }
    if text(policy, "mode") == "strict"
        && !policy["minimum"]
            .as_f64()
            .is_some_and(|n| n.is_finite() && (0.0..=500.0).contains(&n))
    {
        return Err("最低影响因子须为0至500的数字".into());
    }
    for key in ["minimumTargets", "maximumDisplay"] {
        let map = role[key].as_object().ok_or("候选配额格式无效")?;
        if map.values().any(|v| !v.as_u64().is_some_and(|n| n <= 20)) {
            return Err("候选配额须为0至20的整数".into());
        }
    }
    workflow::validate_workflow(role)
}

fn read_config(path: &Path) -> CoreResult<(Value, String)> {
    let metadata = fs::metadata(path).map_err(|e| err("调研来源配置", e))?;
    if !metadata.is_file() || metadata.len() > 5 * 1024 * 1024 {
        return Err("调研来源配置不是普通文件或超过5MB".into());
    }
    let bytes = fs::read(path).map_err(|e| err("调研来源配置", e))?;
    let value = serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
        .map_err(|e| err("调研来源JSON", e))?;
    Ok((value, hash(&bytes)))
}

impl Core {
    pub(crate) fn research_role_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        // Read-only history/output/cancellation stay available for frozen legacy records.
        // Every advancing role-run operation checks the actual immutable snapshot before claim, refresh or network effects.
        match op {
            "research.roles.run.library.refresh"
            | "research.roles.run.decision"
            | "research.roles.run.resume"
            | "research.roles.run.bind-generation"
            | "research.roles.run.prepare"
            | "research.roles.run.step"
            | "research.roles.run.review.prepare"
            | "research.roles.run.review.retry"
            | "research.roles.run.review.finish"
            | "research.roles.run.link"
            | "research.roles.run.read.prepare"
            | "research.roles.run.read.finish"
            | "research.roles.run.finish" => {
                let run = match self.role_candidate_snapshot(args) {
                    Ok(run) => run,
                    Err(error) => return Some(Err(error)),
                };
                if let Err(error) = validate_role(&run["configSnapshot"]) {
                    return Some(Err(error));
                }
            }
            "research.roles.list"
            | "research.roles.save"
            | "research.roles.copy"
            | "research.roles.delete"
            | "research.roles.history"
            | "research.roles.restore"
            | "research.roles.import"
            | "research.roles.run.start"
            | "research.roles.run.preview"
            | "research.roles.run.output"
            | "research.roles.run.output.open"
            | "research.roles.run.directory"
            | "research.roles.run.directory.open"
            | "research.roles.run.status"
            | "research.roles.run.cancel" => {},
            _ => return None,
        }
        Some(match op {
            "research.roles.list" => self.role_visible_list(args),
            "research.roles.save" => self.role_save(args),
            "research.roles.copy" => self.role_copy(args),
            "research.roles.delete" => self.role_delete(args),
            "research.roles.history" => self.role_history(args),
            "research.roles.restore" => self.role_restore(args),
            "research.roles.import" => self.role_import(args),
            "research.roles.run.start" => self.role_run_start(args),
            "research.roles.run.preview" => self.role_run_preview(args),
            "research.roles.run.output" => self.role_run_output(args),
            "research.roles.run.output.open" => {
                if args["kind"] == "directory" {
                    self.role_run_directory(args)
                } else {
                    self.role_run_output(args)
                }
            }
            "research.roles.run.directory" => self.role_run_directory(args),
            "research.roles.run.directory.open" => self.role_run_directory(args),
            "research.roles.run.library.refresh" => self.role_library_refresh(args),
            "research.roles.run.decision" => self.role_candidate_decision(args),
            "research.roles.run.resume" => self.role_run_resume(args),
            "research.roles.run.bind-generation" => self.role_bind_generation(args),
            "research.roles.run.prepare" => self.role_run_prepare(args),
            "research.roles.run.step" => self.role_run_step(args),
            "research.roles.run.review.prepare" => self.role_review_prepare(args),
            "research.roles.run.review.retry" => self.role_review_retry(args),
            "research.roles.run.review.finish" => self.role_review_finish(args),
            "research.roles.run.link" => self.role_link(args),
            "research.roles.run.read.prepare" => self.role_read_prepare(args),
            "research.roles.run.read.finish" => self.role_read_finish(args),
            "research.roles.run.finish" => self.role_run_finish(args),
            "research.roles.run.status" => self.role_candidate_snapshot(args),
            "research.roles.run.cancel" => self.discovery_cancel(args),
            _ => return None,
        })
    }

    fn role_list(&self) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        self.role_list_in_transaction(&db)
    }

    fn role_visible_list(&self, args: &Value) -> CoreResult<Value> {
        let mut result = self.role_list()?;
        if args["includeArchived"] != true {
            result["items"] = json!(result["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|role| role["deleted"] != true && role["archived"] != true)
                .cloned()
                .collect::<Vec<_>>());
        }
        Ok(result)
    }

    fn role_copy(&self, args: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("复制调研角色", error))?;
        let original = self.role_by_id_in_transaction(&tx, text(args, "id"))?;
        let mut copied = original.clone();
        copied["id"] = json!(crate::id("research-role"));
        copied["name"] = json!(if text(args, "name").trim().is_empty() {
            format!(
                "{}（副本）",
                text(&original, "name")
                    .chars()
                    .take(116)
                    .collect::<String>()
            )
        } else {
            text(args, "name").to_string()
        });
        copied["enabled"] = json!(true);
        copied["copiedFrom"] = json!({"id":original["id"],"version":original["configVersion"]});
        if let Some(fields) = copied.as_object_mut() {
            fields.remove("deleted");
            fields.remove("archived");
            fields.remove("deletedAt");
        }
        let role = self.role_save_in_transaction(
            &tx,
            &json!({"role":copied,"expectedVersion":0}),
            "copy",
        )?;
        tx.commit()
            .map_err(|error| err("复制调研角色提交", error))?;
        Ok(json!({"role":role,"saved":true,"originalPreserved":true}))
    }

    fn role_delete(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("归档删除调研角色需要明确确认".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("归档调研角色", error))?;
        let mut role = self.role_by_id_in_transaction(&tx, text(args, "id"))?;
        role["deleted"] = json!(true);
        role["archived"] = json!(true);
        role["enabled"] = json!(false);
        role["deletedAt"] = json!(now());
        let mut request = args.clone();
        request["role"] = role;
        let role = self.role_save_in_transaction(&tx, &request, "archive")?;
        tx.commit()
            .map_err(|error| err("归档调研角色提交", error))?;
        Ok(json!({"role":role,"deleted":true,"recoverable":true,"historicalRunsPreserved":true}))
    }

    pub(crate) fn role_list_in_transaction(&self, db: &Connection) -> CoreResult<Value> {
        let raw: Option<String> = db
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [ROLE_SETTING],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| err("调研角色读取", error))?;
        let saved = raw
            .map(|raw| {
                serde_json::from_str::<Value>(&raw).map_err(|error| err("调研角色记录无效", error))
            })
            .transpose()?
            .and_then(|value| value["items"].as_array().cloned())
            .unwrap_or_default();
        let mut items = bundled_roles();
        for role in saved {
            if let Some(index) = items.iter().position(|known| known["id"] == role["id"]) {
                items[index] = role;
            } else {
                items.push(role);
            }
        }
        for role in &mut items {
            role["configFingerprint"] = json!(crate::config_targets::config_fingerprint(role));
        }
        Ok(
            json!({"items":items,"schedulesChanged":false,"scheduledExecutionEnabled":false,"sourceWorkspaceModified":false}),
        )
    }

    fn role_by_id(&self, id: &str) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        self.role_by_id_in_transaction(&db, id)
    }

    pub(crate) fn role_by_id_in_transaction(&self, db: &Connection, id: &str) -> CoreResult<Value> {
        self.role_list_in_transaction(db)?["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|role| text(role, "id") == id)
            .cloned()
            .ok_or("没有找到调研角色".into())
    }

    fn role_save(&self, args: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("调研角色保存事务", error))?;
        let role = self.role_save_in_transaction(&tx, args, "edit")?;
        tx.commit()
            .map_err(|error| err("调研角色保存提交", error))?;
        Ok(
            json!({"role":role,"saved":true,"sourceWorkspaceModified":false,"schedulesChanged":false}),
        )
    }

    pub(crate) fn role_save_in_transaction(
        &self,
        db: &Connection,
        args: &Value,
        reason: &str,
    ) -> CoreResult<Value> {
        let mut role = args["role"].clone();
        if let Some(object) = role.as_object_mut() {
            object.remove("configFingerprint");
        }
        validate_role(&role)?;
        let mut roles = self.role_list_in_transaction(db)?["items"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let index = roles.iter().position(|known| known["id"] == role["id"]);
        let current = index
            .map(|i| roles[i]["configVersion"].as_u64().unwrap_or(1))
            .unwrap_or(0);
        if args["expectedVersion"].as_u64() != Some(current) {
            return Err("调研角色已被更新，请重新读取后再保存；本次临时设置仍保留".into());
        }
        if let Some(index) = index {
            let before = &roles[index];
            if args
                .get("expectedUpdatedAt")
                .is_some_and(|expected| expected != &before["updatedAt"])
                || args
                    .get("expectedFingerprint")
                    .is_some_and(|expected| expected != &before["configFingerprint"])
            {
                return Err("调研角色内容已改变，请重新读取后再保存。".into());
            }
            crate::config_targets::append_history(
                db,
                "research-role",
                text(&role, "id"),
                before,
                reason,
            )?;
        }
        role["configVersion"] = json!(current + 1);
        role["updatedAt"] =
            json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true));
        if !role["sourceSchedule"].is_object() {
            role["sourceSchedule"] = json!({});
        }
        role["sourceSchedule"]["registered"] = json!(false);
        role["sourceSchedule"]["status"] = json!("PAUSED");
        if let Some(i) = index {
            roles[i] = role.clone();
        } else {
            roles.push(role.clone());
        }
        for role in &mut roles {
            if let Some(object) = role.as_object_mut() {
                object.remove("configFingerprint");
            }
        }
        let old: Option<String> = db
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [ROLE_SETTING],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| err("调研角色原配置读取", error))?;
        let mut container = old
            .map(|raw| {
                serde_json::from_str::<Value>(&raw)
                    .map_err(|error| err("调研角色原配置无效", error))
            })
            .transpose()?
            .unwrap_or_else(|| json!({}));
        if !container.is_object() {
            return Err("调研角色原配置格式无效，原记录保留。".into());
        }
        container["items"] = json!(roles);
        db.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at", params![ROLE_SETTING, container.to_string(), now()]).map_err(|error| err("调研角色保存", error))?;
        role["configFingerprint"] = json!(crate::config_targets::config_fingerprint(&role));
        Ok(role)
    }

    fn role_history(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        self.role_by_id_in_transaction(&db, text(args, "id"))?;
        Ok(json!({"items":crate::config_targets::history(&db, "research-role", text(args, "id"))?}))
    }

    fn role_restore(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("恢复调研配置需要确认。".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("调研配置恢复事务", error))?;
        let mut request = args.clone();
        request["role"] = crate::config_targets::history_configuration(
            &tx,
            "research-role",
            text(args, "id"),
            text(args, "historyId"),
        )?;
        if request["expectedVersion"].as_u64().is_none()
            || text(&request, "expectedFingerprint").is_empty()
        {
            return Err("恢复调研配置需要当前版本和指纹。".into());
        }
        let role = self.role_save_in_transaction(&tx, &request, "restore")?;
        tx.commit()
            .map_err(|error| err("调研配置恢复提交", error))?;
        Ok(
            json!({"role":role,"saved":true,"sourceWorkspaceModified":false,"schedulesChanged":false}),
        )
    }

    fn role_import(&self, args: &Value) -> CoreResult<Value> {
        let root = Path::new(text(args, "path"))
            .canonicalize()
            .map_err(|e| err("调研来源目录", e))?;
        let mut values = Vec::new();
        let mut files = Vec::new();
        for filename in SOURCE_FILES {
            let path = root.join("data/config").join(filename);
            let (config, sha) = read_config(&path)?;
            values.push(config);
            files.push(json!({"file":filename,"sha256":sha}));
        }
        let origin = json!({"kind":"source-policy-read-only","path":root,"files":files,"importedAt":now(),"liveLibrary":false});
        let mut imported =
            roles_from_source(&values[0], &values[1], &values[2], &values[3], &origin);
        let existing = self.role_list()?["items"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for role in &mut imported {
            role["sourceWorkspace"] = json!(root);
            role["configVersion"] = json!(
                existing
                    .iter()
                    .find(|r| r["id"] == role["id"])
                    .and_then(|r| r["configVersion"].as_u64())
                    .unwrap_or(0)
                    + 1
            );
            validate_role(role)?;
        }
        if args["replaceSaved"] != true
            && existing
                .iter()
                .any(|r| r["configVersion"].as_u64().unwrap_or(1) > 1)
        {
            return Err("已有自定义角色；请明确选择保留自定义或替换为当前来源规则".into());
        }
        self.put_setting(ROLE_SETTING, &json!({"items":imported}))?;
        Ok(
            json!({"items":imported,"origin":origin,"sourceWorkspaceModified":false,"schedulesChanged":false}),
        )
    }

    fn save_role_run(&self, run: &Value) -> CoreResult<()> {
        let state = text(run, "state");
        self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.execute("UPDATE discovery_runs SET data=?1,state=CASE WHEN state='cancelled' THEN 'cancelled' ELSE ?2 END,updated_at=?3 WHERE id=?4",params![run.to_string(),state,now(),text(run,"runId")]).map_err(|e|err("调研进度保存",e))?;
        Ok(())
    }
}
