use super::{err, now, Core, CoreResult};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

impl Core {
    pub(crate) fn compare_and_set_agent_preferences(&self, args: &Value) -> CoreResult<Value> {
        if args["key"] != "agentConnectionPreferences" {
            return Err("此事务仅用于 Agent 连接偏好。".into());
        }
        let expected = args.get("expected").ok_or("缺少偏好原值，未保存。")?;
        let value = args.get("value").filter(|value| value.is_object()).ok_or("Agent 偏好必须是对象。")?;
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| err("Agent 偏好事务", e))?;
        let raw: Option<String> = tx.query_row("SELECT value FROM settings WHERE key='agentConnectionPreferences'", [], |row| row.get(0)).optional().map_err(|e| err("Agent 偏好原值", e))?;
        let current = raw.map(|text| serde_json::from_str::<Value>(&text).map_err(|e| err("Agent 偏好 JSON", e))).transpose()?.unwrap_or(Value::Null);
        if &current != expected {
            return Ok(json!({"updated": false, "value": current}));
        }
        tx.execute("INSERT INTO settings(key,value,updated_at) VALUES('agentConnectionPreferences',?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at", params![value.to_string(), now()]).map_err(|e| err("保存 Agent 偏好", e))?;
        tx.commit().map_err(|e| err("提交 Agent 偏好", e))?;
        Ok(json!({"updated": true, "value": value}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_preserves_partial_false_and_other_kind_after_reopen() {
        let root = tempfile::tempdir().unwrap();
        let original = json!({"codex":{"acceptProviderCosts":false,"unknown":"kept"},"claude-code":{"mode":"existing-cli","custom":7},"future":{"flag":false}});
        let value = json!({"codex":{"mode":"subscription","acceptProviderCosts":false,"unknown":"kept"},"claude-code":{"mode":"existing-cli","custom":7},"future":{"flag":false}});
        {
            let core = Core::open(root.path()).unwrap();
            core.put_setting("agentConnectionPreferences", &original).unwrap();
            let result = core.call("settings.compareAndSet", json!({"key":"agentConnectionPreferences","expected":original,"value":value})).unwrap();
            assert_eq!(result["updated"], true);
        }
        let reopened = Core::open(root.path()).unwrap();
        assert_eq!(reopened.call("settings.get", json!({})).unwrap()["agentConnectionPreferences"], value);
    }

    #[test]
    fn stale_writer_cannot_replace_another_core_instances_update() {
        let root = tempfile::tempdir().unwrap();
        let first = Core::open(root.path()).unwrap();
        let second = Core::open(root.path()).unwrap();
        let winner = json!({"claude-code":{"mode":"existing-cli","acceptProviderCosts":false},"unknown":9});
        assert_eq!(first.call("settings.compareAndSet", json!({"key":"agentConnectionPreferences","expected":null,"value":winner})).unwrap()["updated"], true);
        let stale = second.call("settings.compareAndSet", json!({"key":"agentConnectionPreferences","expected":null,"value":{"codex":{"mode":"subscription"}}})).unwrap();
        assert_eq!(stale["updated"], false);
        assert_eq!(second.call("settings.get", json!({})).unwrap()["agentConnectionPreferences"], winner);
    }

    #[test]
    fn transaction_rejects_other_keys_and_non_object_values() {
        let root = tempfile::tempdir().unwrap();
        let core = Core::open(root.path()).unwrap();
        assert!(core.call("settings.compareAndSet", json!({"key":"appearance","expected":null,"value":{}})).is_err());
        assert!(core.call("settings.compareAndSet", json!({"key":"agentConnectionPreferences","expected":null,"value":null})).is_err());
        assert!(core.call("settings.get", json!({})).unwrap().get("agentConnectionPreferences").is_none());
    }
}
