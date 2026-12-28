//! Fresh, generic release defaults shared by GUI and CLI through research-core.
//! Existing user settings are overlaid by research_roles, never rewritten here.
use serde_json::Value;

pub const PROFILE_JSON: &str = include_str!("../../../release-defaults/research-profile.default.json");
pub const GROUPS_JSON: &str = include_str!("../../../release-defaults/weekly-search-groups.default.json");
pub const JOURNALS_JSON: &str = include_str!("../../../release-defaults/journal-rules.default.json");
pub const EXTENSION_JSON: &str = include_str!("../../../release-defaults/extended-reading-rules.default.json");

pub struct ReleaseDefaults {
    pub profile: Value,
    pub groups: Value,
    pub journals: Value,
    pub extension: Value,
}

fn required_text(value: &Value, key: &str, maximum: usize) -> Result<(), String> {
    match value[key].as_str() {
        Some(text) if !text.trim().is_empty() && text.chars().count() <= maximum && !text.contains('\0') => Ok(()),
        _ => Err(format!("Invalid release default text: {key}")),
    }
}

fn unsigned(value: &Value, key: &str, low: u64, high: u64) -> Result<(), String> {
    if value[key].as_u64().is_some_and(|number| (low..=high).contains(&number)) {
        Ok(())
    } else {
        Err(format!("Invalid release default number: {key}"))
    }
}

fn groups(value: &Value) -> Result<(), String> {
    let rows = value.as_array().ok_or("Query groups must be an array")?;
    if rows.is_empty() || rows.len() > 30 { return Err("Query group count is invalid".into()); }
    let mut ids = std::collections::HashSet::new();
    for group in rows {
        required_text(group, "id", 120)?;
        required_text(group, "label", 200)?;
        if !ids.insert(group["id"].as_str().unwrap()) { return Err("Duplicate query group id".into()); }
        let terms = group["terms"].as_array().ok_or("Query terms must be an array")?;
        if terms.is_empty() || terms.len() > 40 || terms.iter().any(|term|
            !term.as_str().is_some_and(|text| !text.trim().is_empty() && text.chars().count() <= 300)) {
            return Err("Query terms are invalid".into());
        }
        if !group["ranking_weight"].as_f64().is_some_and(|weight| weight.is_finite() && (0.0..=5.0).contains(&weight)) {
            return Err("Query group weight is invalid".into());
        }
        unsigned(group, "candidate_budget", 1, 1000)?;
        for source in ["OpenAlex", "Crossref"] {
            unsigned(&group["minimum_queries"], source, 0, terms.len() as u64)?;
        }
        if !group["deferred"].is_boolean() { return Err("Query group deferred must be boolean".into()); }
    }
    Ok(())
}

pub fn parse_documents(documents: [&str; 4]) -> Result<ReleaseDefaults, String> {
    let mut parsed = Vec::new();
    for (index, document) in documents.into_iter().enumerate() {
        if document.len() > 1024 * 1024 { return Err("Release default exceeds one MiB".into()); }
        let value: Value = serde_json::from_str(document)
            .map_err(|_| format!("Invalid release default JSON at index {index}"))?;
        if !value.is_object() { return Err("Release default must be a nonempty object".into()); }
        parsed.push(value);
    }
    let extension = parsed.pop().unwrap();
    let journals = parsed.pop().unwrap();
    let query_groups = parsed.pop().unwrap();
    let profile = parsed.pop().unwrap();
    if profile["schema_version"] != 1 || !matches!(query_groups["schema_version"].as_u64(), Some(1 | 2))
        || !(extension["version"].is_number() || extension["version"].is_string())
        || !extension["enabled"].is_boolean() {
        return Err("Unsupported release default version/shape".into());
    }
    // Fresh bundled roles require an explicit, versioned neutral scoring policy.
    for document in [&profile, &extension] {
        let policy = &document["researchFitPolicy"];
        if policy["mode"] != "configured" || policy["schemaVersion"].as_u64() != Some(1) {
            return Err("Bundled research-fit policy must be configured schema version 1.".into());
        }
    }
    let main_id = profile["main_role"]["id"].as_str().unwrap_or_default();
    let extension_id = extension["role"]["id"].as_str().unwrap_or_default();
    let valid_id = |id: &str| !id.is_empty() && id.len() <= 80 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !valid_id(main_id) || !valid_id(extension_id) || main_id == extension_id {
        return Err("Bundled research-role IDs must be distinct valid identifiers.".into());
    }
    required_text(&profile, "thesis_title", 3000)?;
    required_text(&profile, "primary_stage", 120)?;
    required_text(&profile["main_role"], "name", 120)?;
    required_text(&profile["main_role"], "analysis_focus", 10000)?;
    if !profile["reading"]["library_scopes"].is_array() || !profile["reading"]["diary_path"].is_string()
        || !profile["boundaries"].as_array().is_some_and(|items| !items.is_empty())
        || !profile["stages"].as_array().is_some_and(|items| !items.is_empty()) {
        return Err("Release profile context fields are invalid".into());
    }
    unsigned(&profile["reading"], "maximum_tasks", 0, 10)?;
    unsigned(&profile["summary"], "maximum_candidates", 1, 20)?;
    unsigned(&profile["summary"], "maximum_manual_review", 0, 20)?;
    let weights = &profile["classification"]["weights"];
    let values = ["keyword", "reading_value", "research_fit"]
        .map(|key| weights[key].as_f64().unwrap_or(-1.0));
    if values.iter().any(|weight| !weight.is_finite() || !(0.0..=1.0).contains(weight))
        || (values.iter().sum::<f64>() - 1.0).abs() > 0.0001 {
        return Err("Release scoring weights must sum to one".into());
    }
    groups(&query_groups["groups"])?;
    groups(&extension["query_groups"])?;
    for category in ["high", "medium", "additional"] {
        let names = journals[category].as_array().ok_or("Journal category must be an array")?;
        if names.iter().any(|name| !name.as_str().is_some_and(|name| !name.trim().is_empty())) {
            return Err("Journal preference name is invalid".into());
        }
    }
    if ["high", "medium", "additional"].iter().all(|key| journals[*key].as_array().unwrap().is_empty()) {
        return Err("Release journal rules need nonempty preferences".into());
    }
    unsigned(&journals["selection_policy"], "minimum_core_included_a", 0, 20)?;
    required_text(&extension["role"], "name", 120)?;
    required_text(&extension["role"], "question", 3000)?;
    required_text(&extension, "reading_position", 10000)?;
    let windows = extension["lookback_days"].as_array().ok_or("Reading windows must be an array")?;
    if windows.is_empty() || windows.len() > 6 || windows.iter().any(|window|
        !window.as_u64().is_some_and(|days| (1..=36525).contains(&days))) {
        return Err("Reading windows are invalid".into());
    }
    for key in ["minimum_targets", "maximum_display"] {
        let limits = extension[key].as_object().ok_or("Reading quotas must be an object")?;
        if limits.values().any(|value| !value.as_u64().is_some_and(|limit| limit <= 20)) {
            return Err("Reading quotas are invalid".into());
        }
    }
    unsigned(&extension, "maximum_total_display", 1, 20)?;
    unsigned(&extension, "maximum_manual_display", 0, 20)?;
    Ok(ReleaseDefaults { profile, groups: query_groups, journals, extension })
}

pub fn bundled() -> Result<ReleaseDefaults, String> {
    parse_documents([PROFILE_JSON, GROUPS_JSON, JOURNALS_JSON, EXTENSION_JSON])
}

// Same replacement/append order as the fixed product's existing settings overlay.
pub fn overlay_saved_roles(mut defaults: Vec<Value>, saved: Vec<Value>) -> Vec<Value> {
    for role in saved {
        if let Some(index) = defaults.iter().position(|known| known["id"] == role["id"]) {
            defaults[index] = role;
        } else {
            defaults.push(role);
        }
    }
    defaults
}

