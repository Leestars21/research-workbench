//! Closed schemas and typed arguments for the two implemented fixture tools.
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;

const MAX_LIMIT: usize = 20;
const DEFAULT_LIMIT: usize = 10;
const MAX_LABEL: usize = 200;
const MIN_CURSOR: usize = 22;
const MAX_CURSOR: usize = 256;
const SCHEMA: &str = "https://json-schema.org/draft/2020-12/schema";
const ERROR_CODES: &[&str] = &[
    "INVALID_ARGUMENT", "AUTH_REQUIRED", "NOT_AVAILABLE", "INVALID_CURSOR",
    "SOURCE_UNAVAILABLE", "NOT_INDEXED", "STALE_SOURCE", "SCHEMA_UNSUPPORTED",
    "LIMIT_EXCEEDED", "RATE_LIMITED", "TIMEOUT", "INTERNAL",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool { Projects, Papers }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin { Any, ZoteroCached }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arguments { Projects(ProjectArgs), Papers(PaperArgs) }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectArgs {
    pub project_id: Option<String>,
    pub limit: usize,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaperArgs {
    pub project_id: String,
    pub paper_id: Option<String>,
    pub origin: Origin,
    pub limit: usize,
    pub cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawProjectArgs {
    project_id: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawPaperArgs {
    project_id: String,
    paper_id: Option<String>,
    origin: Option<Origin>,
    limit: Option<usize>,
    cursor: Option<String>,
}

pub fn tool(name: &str) -> Option<Tool> {
    match name {
        "wb_projects" => Some(Tool::Projects),
        "wb_papers" => Some(Tool::Papers),
        _ => None,
    }
}

fn base64url(value: &str) -> bool {
    value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn valid_id(value: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('_');
    prefix.len() == 2 && prefix.bytes().all(|b| b.is_ascii_lowercase())
        && value.len() == 25 && value.starts_with(prefix)
        && value.as_bytes()[2] == b'_' && base64url(&value[3..])
}

fn valid_cursor(value: &str) -> bool {
    (MIN_CURSOR..=MAX_CURSOR).contains(&value.len()) && base64url(value)
}

fn valid_limit(limit: usize) -> bool { (1..=MAX_LIMIT).contains(&limit) }

pub fn parse_arguments(tool: Tool, value: Value) -> Result<Arguments, ()> {
    // Optional means omitted, never an explicit null or a type conversion.
    let object = value.as_object().ok_or(())?;
    if object.values().any(Value::is_null) { return Err(()); }
    match tool {
        Tool::Projects => {
            let raw: RawProjectArgs = serde_json::from_value(value).map_err(|_| ())?;
            let limit = raw.limit.unwrap_or(DEFAULT_LIMIT);
            if !valid_limit(limit)
                || raw.project_id.as_ref().is_some_and(|v| !valid_id(v, "pr"))
                || raw.cursor.as_ref().is_some_and(|v| !valid_cursor(v)) { return Err(()); }
            Ok(Arguments::Projects(ProjectArgs { project_id: raw.project_id, limit, cursor: raw.cursor }))
        }
        Tool::Papers => {
            let raw: RawPaperArgs = serde_json::from_value(value).map_err(|_| ())?;
            let limit = raw.limit.unwrap_or(DEFAULT_LIMIT);
            if !valid_id(&raw.project_id, "pr") || !valid_limit(limit)
                || raw.paper_id.as_ref().is_some_and(|v| !valid_id(v, "pa"))
                || raw.cursor.as_ref().is_some_and(|v| !valid_cursor(v)) { return Err(()); }
            Ok(Arguments::Papers(PaperArgs {
                project_id: raw.project_id, paper_id: raw.paper_id,
                origin: raw.origin.unwrap_or(Origin::Any), limit, cursor: raw.cursor,
            }))
        }
    }
}

fn closed(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})
}

fn id_schema(prefix: &str) -> Value {
    json!({"type":"string","minLength":25,"maxLength":25,"pattern":format!("^{}_[A-Za-z0-9_-]{{22}}$", prefix)})
}

fn cursor_schema() -> Value {
    json!({"type":"string","minLength":MIN_CURSOR,"maxLength":MAX_CURSOR,"pattern":"^[A-Za-z0-9_-]+$","not":{"pattern":"[^A-Za-z0-9_-]"}})
}

fn timestamp_schema() -> Value {
    json!({"type":"string","minLength":20,"maxLength":30,"format":"date-time",
        "pattern":"^\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}:\\d{2}(\\.\\d{1,9})?Z$",
        "not":{"pattern":"[\\u0000-\\u001F\\u007F-\\u009F]"}})
}

fn nullable(schema: Value) -> Value { json!({"anyOf":[schema,{"type":"null"}]}) }

fn label_schema() -> Value {
    json!({"type":"string","minLength":1,"maxLength":MAX_LABEL,"not":{"pattern":"[\\u0000-\\u001F\\u007F-\\u009F]"}})
}

fn input_schema(tool: Tool) -> Value {
    let mut properties = json!({
        "projectId":id_schema("pr"),
        "limit":{"type":"integer","minimum":1,"maximum":MAX_LIMIT,"default":DEFAULT_LIMIT},
        "cursor":cursor_schema()
    });
    let required = match tool {
        Tool::Projects => vec![],
        Tool::Papers => {
            properties["paperId"] = id_schema("pa");
            properties["origin"] = json!({"type":"string","enum":["any","zotero_cached"],"default":"any"});
            vec!["projectId"]
        }
    };
    let mut schema = closed(properties, &required);
    schema["$schema"] = json!(SCHEMA);
    schema
}

fn provenance_schema(tool: Tool) -> Value {
    let (source, prefix) = match tool { Tool::Projects => ("project", "pr"), Tool::Papers => ("workbench_cache", "pa") };
    closed(json!({
        "source":{"const":source}, "sourceId":id_schema(prefix),
        "version":{"type":"null"}, "updatedAt":nullable(timestamp_schema()),
        "verification":{"const":"not_applicable"}, "location":{"type":"null"},
        "truncated":{"const":false}
    }), &["source","sourceId","version","updatedAt","verification","location","truncated"])
}

fn item_schema(tool: Tool) -> Value {
    let prefix = match tool { Tool::Projects => "pr", Tool::Papers => "pa" };
    let mut properties = json!({"id":id_schema(prefix),"projectId":id_schema("pr"),"provenance":provenance_schema(tool)});
    let mut required = vec!["id", "projectId", "provenance"];
    match tool {
        Tool::Projects => { properties["name"] = label_schema(); required.push("name"); }
        Tool::Papers => {
            properties["title"] = label_schema();
            properties["cachedAt"] = nullable(timestamp_schema());
            properties["triage"] = json!({"type":"string","enum":["Inbox","To Read","Reading","Important","Reviewed","Rubbish"]});
            properties["origin"] = json!({"type":"string","enum":["zotero_cached","other","unknown"]});
            required.extend(["title","cachedAt","origin"]);
        }
    }
    closed(properties, &required)
}

fn output_schema(tool: Tool) -> Value {
    let warning_names = match tool { Tool::Projects => vec!["SNAPSHOT_ONLY"], Tool::Papers => vec!["SNAPSHOT_ONLY","CACHE_ONLY"] };
    let success = closed(json!({
        "ok":{"const":true},"schemaVersion":{"const":"1.0"},"snapshotId":id_schema("sn"),
        "asOf":timestamp_schema(),"scope":{"const":"selected_project_data"},
        "items":{"type":"array","maxItems":MAX_LIMIT,"items":item_schema(tool)},
        "nextCursor":nullable(cursor_schema()),
        "warnings":{"type":"array","minItems":warning_names.len(),"maxItems":warning_names.len(),"uniqueItems":true,"items":{"type":"string","enum":warning_names}}
    }), &["ok","schemaVersion","snapshotId","asOf","scope","items","nextCursor","warnings"]);
    let failure = closed(json!({
        "ok":{"const":false},"schemaVersion":{"const":"1.0"},
        "error":closed(json!({
            "code":{"type":"string","enum":ERROR_CODES},"retryable":{"type":"boolean"},
            "message":{"type":"string","minLength":1,"maxLength":80,"not":{"pattern":"[\\u0000-\\u001F\\u007F-\\u009F]"}}
        }), &["code","retryable","message"])
    }), &["ok","schemaVersion","error"]);
    json!({"$schema":SCHEMA,"type":"object","oneOf":[success,failure]})
}

pub fn catalog() -> Vec<Value> {
    // The directory is an exact subset. No unavailable tool or unsupported query field is advertised.
    [(Tool::Projects,"wb_projects","浏览已选项目，名称须另行确认"), (Tool::Papers,"wb_papers","浏览已选论文，题名和阅读状态按确认范围提供")]
        .into_iter().map(|(tool,name,description)| json!({
            "name":name,"description":description,"inputSchema":input_schema(tool),"outputSchema":output_schema(tool),
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        })).collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Provenance {
    source: String, source_id: String, version: Value, updated_at: Option<String>,
    verification: String, location: Value, truncated: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectItem { id: String, project_id: String, provenance: Provenance, name: String }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PaperItem {
    id: String, project_id: String, provenance: Provenance,
    title: String, cached_at: Option<String>, origin: String, triage: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Success<T> {
    ok: bool, schema_version: String, snapshot_id: String, as_of: String, scope: String,
    items: Vec<T>, next_cursor: Option<String>, warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Failure { ok: bool, schema_version: String, error: FailureDetail }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FailureDetail { code: String, retryable: bool, message: String }

fn valid_text(value: &str, maximum: usize) -> bool {
    !value.is_empty() && value.chars().count() <= maximum && !value.chars().any(char::is_control)
}

fn number(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) { return None; }
    Some(bytes.iter().fold(0, |value, b| value * 10 + u32::from(*b - b'0')))
}

pub(super) fn valid_timestamp(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() < 20 || b.len() > 30 || b[4] != b'-' || b[7] != b'-'
        || b[10] != b'T' || b[13] != b':' || b[16] != b':' || *b.last().unwrap() != b'Z' { return false; }
    if b.len() != 20 && (b[19] != b'.' || number(&b[20..b.len()-1]).is_none()) { return false; }
    let Some(year) = number(&b[0..4]) else { return false; };
    let Some(month) = number(&b[5..7]) else { return false; };
    let Some(day) = number(&b[8..10]) else { return false; };
    let Some(hour) = number(&b[11..13]) else { return false; };
    let Some(minute) = number(&b[14..16]) else { return false; };
    let Some(second) = number(&b[17..19]) else { return false; };
    if year == 0 || hour > 23 || minute > 59 || second > 59 { return false; }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month { 1|3|5|7|8|10|12 => 31, 4|6|9|11 => 30, 2 if leap => 29, 2 => 28, _ => return false };
    day >= 1 && day <= days
}

fn valid_provenance(value: &Provenance, tool: Tool, id: &str) -> bool {
    let source = match tool { Tool::Projects => "project", Tool::Papers => "workbench_cache" };
    value.source == source && value.source_id == id && value.version.is_null()
        && value.location.is_null() && value.verification == "not_applicable" && !value.truncated
        && value.updated_at.as_ref().map_or(true, |time| valid_timestamp(time))
}

fn valid_success<T>(success: &Success<T>, tool: Tool) -> bool {
    let expected = match tool { Tool::Projects => &["SNAPSHOT_ONLY"][..], Tool::Papers => &["SNAPSHOT_ONLY","CACHE_ONLY"][..] };
    let warnings: HashSet<&str> = success.warnings.iter().map(String::as_str).collect();
    success.ok && success.schema_version == "1.0" && valid_id(&success.snapshot_id, "sn")
        && valid_timestamp(&success.as_of) && success.scope == "selected_project_data"
        && success.items.len() <= MAX_LIMIT && success.next_cursor.as_ref().map_or(true, |cursor| valid_cursor(cursor))
        && warnings.len() == success.warnings.len() && warnings.len() == expected.len()
        && expected.iter().all(|warning| warnings.contains(warning))
}

// Validate presence separately: serde Option accepts an omitted key, whereas the DTO requires nullable keys.
fn required_keys(value: &Value, keys: &[&str]) -> bool {
    value.as_object().is_some_and(|object| keys.iter().all(|key| object.contains_key(*key)))
}

pub fn validate_output(tool: Tool, dto: &Value) -> Result<(), ()> {
    if dto.get("ok") == Some(&Value::Bool(false)) {
        let failure: Failure = serde_json::from_value(dto.clone()).map_err(|_| ())?;
        let retryable = matches!(failure.error.code.as_str(), "RATE_LIMITED" | "TIMEOUT");
        return if !failure.ok && failure.schema_version == "1.0"
            && ERROR_CODES.contains(&failure.error.code.as_str())
            && failure.error.retryable == retryable && valid_text(&failure.error.message, 80) { Ok(()) } else { Err(()) };
    }
    if !required_keys(dto, &["nextCursor"]) { return Err(()); }
    let items = dto.get("items").and_then(Value::as_array).ok_or(())?;
    if items.len() > MAX_LIMIT { return Err(()); }
    for item in items {
        let provenance = item.get("provenance").ok_or(())?;
        if item.get("triage").is_some_and(|v| !v.is_string()) { return Err(()); }
        if !required_keys(provenance, &["version","updatedAt","location"])
            || (tool == Tool::Papers && !required_keys(item, &["cachedAt"])) { return Err(()); }
    }
    match tool {
        Tool::Projects => {
            let success: Success<ProjectItem> = serde_json::from_value(dto.clone()).map_err(|_| ())?;
            let mut ids = HashSet::new();
            if !valid_success(&success, tool) || !success.items.iter().all(|item| {
                valid_id(&item.id, "pr") && item.project_id == item.id && valid_text(&item.name, MAX_LABEL)
                    && valid_provenance(&item.provenance, tool, &item.id) && ids.insert(&item.id)
            }) { return Err(()); }
        }
        Tool::Papers => {
            let success: Success<PaperItem> = serde_json::from_value(dto.clone()).map_err(|_| ())?;
            let mut ids = HashSet::new();
            if !valid_success(&success, tool) || !success.items.iter().all(|item| {
                valid_id(&item.id, "pa") && valid_id(&item.project_id, "pr") && valid_text(&item.title, MAX_LABEL)
                    && matches!(item.origin.as_str(), "zotero_cached" | "other" | "unknown")
                    && item.triage.as_deref().map_or(true, |t| matches!(t,"Inbox"|"To Read"|"Reading"|"Important"|"Reviewed"|"Rubbish"))
                    && item.cached_at.as_ref().map_or(true, |time| valid_timestamp(time))
                    && valid_provenance(&item.provenance, tool, &item.id) && ids.insert(&item.id)
            }) { return Err(()); }
        }
    }
    Ok(())
}
