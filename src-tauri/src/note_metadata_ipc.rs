//! The existing execute command binds both workspace envelopes before reading metadata.
use research_core::Core;
use serde_json::{json, Value};

pub(crate) const OP: &str = "projects.knowledge.note.metadata.verify";
const SCOPE_ERROR: &str = "当前版本元数据范围未确认，请在当前工作区重新核验。";

pub(crate) fn verify_scope(descriptor: &Value, core: &Core, expected: Option<&str>, args: &Value) -> Result<(), String> {
    let workspace = research_core::workspace_id(&core.paths().root);
    if workspace.is_empty() || expected != Some(workspace.as_str())
        || descriptor["id"].as_str() != Some(workspace.as_str())
        || args["workspaceId"].as_str() != Some(workspace.as_str())
    {
        return Err(SCOPE_ERROR.into());
    }
    Ok(())
}

pub(crate) fn bounded_status(result: Result<Value, String>) -> Value {
    let status = result.as_ref().ok().and_then(|value| value.as_object())
        .filter(|object| object.len() == 1).and_then(|object| object.get("status"))
        .and_then(Value::as_str).filter(|status| matches!(*status, "metadata-matches" | "changed" | "unavailable" | "unknown"))
        .unwrap_or("unknown");
    json!({"status":status})
}
