use crate::{text, reading::valid_id};
use serde_json::{json, Value};

pub(crate) fn working_directory(value: &Value) -> crate::CoreResult<Value> {
    if value.is_null() { return Ok(Value::Null); }
    let directory=value.as_str().ok_or("Agent 工作目录必须为文本或空值。")?.trim();
    if directory.is_empty() { return Ok(Value::Null); }
    if directory.len()>2048 || directory.chars().any(char::is_control) { return Err("Agent 工作目录格式无效。".into()); }
    let path=std::path::Path::new(directory);
    if !path.is_absolute() { return Err("Agent 工作目录需要绝对路径。".into()); }
    if !path.is_dir() { return Err("Agent 工作目录不存在或不是文件夹。".into()); }
    std::fs::read_dir(path).map_err(|error|crate::err("Agent 工作目录不可读取",error))?;
    Ok(json!(directory))
}

/// Only public adapter identity and confirmed session properties are persisted.
pub(crate) fn conversation(value: &Value) -> Option<Value> {
    let adapter = text(value,"adapter");
    if !matches!(adapter,"app-server"|"acp"|"claude-cli") || !valid_id(text(value,"threadId"))
        || !matches!(text(value,"retention"),"retained"|"temporary") { return None; }
    let kind = if adapter=="claude-cli" {"claude-code"}else{"codex"};
    if value["agentKind"].is_string() && text(value,"agentKind")!=kind { return None; }
    let mut result=json!({"agentKind":kind,"adapter":adapter,"threadId":value["threadId"],"retention":value["retention"],"confirmedRetention":null});
    if matches!(text(value,"confirmedRetention"),"retained"|"temporary") { result["confirmedRetention"]=value["confirmedRetention"].clone(); }
    for key in ["backendInstance","codexHome","cwd","requestedCwd","cwdSource","connectionDefaultCwd","title","requestedTitle","titleError"] {
        if let Some(value)=value[key].as_str().filter(|value|value.len()<=2048&&!value.chars().any(char::is_control)) {result[key]=json!(value);}
    }
    for key in ["ephemeral","titleConfirmed","resumeConfirmed","identityConfirmed","cwdConfirmed"] {
        if let Some(value)=value[key].as_bool() {result[key]=json!(value);}
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_codex_and_claude_have_separate_public_identities() {
        let old=conversation(&json!({"adapter":"app-server","threadId":"old-thread","retention":"retained"})).unwrap();
        assert_eq!(old["agentKind"],"codex"); assert!(old["confirmedRetention"].is_null());
        let claude=conversation(&json!({"adapter":"claude-cli","agentKind":"claude-code","backendInstance":"claude-instance","threadId":"real-session","retention":"temporary","confirmedRetention":"temporary","identityConfirmed":true,"credential":"do-not-store"})).unwrap();
        assert_eq!(claude["agentKind"],"claude-code"); assert_eq!(claude["identityConfirmed"],true); assert!(claude.get("credential").is_none());
        assert!(conversation(&json!({"adapter":"claude-cli","agentKind":"codex","threadId":"real-session","retention":"retained"})).is_none());
    }
}
