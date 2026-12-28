use serde_json::{json,Value};

pub(crate) fn ensure_no_pending(record: &Value) -> Result<(), String> {
    if record["status"] == "requested" {
        return Err("原生压缩尚未确认完成，请等待或取消后再发送、创建或恢复线程。".into());
    }
    Ok(())
}

pub(crate) fn observe(record:&mut Value,method:&str,params:&Value) {
    if record["threadId"] != params["threadId"] || record["operationId"].as_str().is_none() {return;}
    if method=="thread/tokenUsage/updated" {
        let mut usage=json!({});
        for section in ["total","last"] {
            let mut counts=json!({});
            for key in ["inputTokens","cachedInputTokens","outputTokens","reasoningOutputTokens","totalTokens"] {
                if let Some(count)=params["tokenUsage"][section][key].as_u64() {counts[key]=json!(count);}
            }
            usage[section]=counts;
        }
        usage["modelContextWindow"]=params["tokenUsage"]["modelContextWindow"].as_u64().map_or(Value::Null,|count|json!(count));
        record["tokenUsage"]=usage;return;
    }
    if record["status"]!="requested" || params["item"]["type"]!="contextCompaction" {return;}
    if method=="item/started" {
        record["itemId"]=params["item"]["id"].clone();record["turnId"]=params["turnId"].clone();
    } else if method=="item/completed" && !record["itemId"].is_null() && record["itemId"]==params["item"]["id"] && record["turnId"]==params["turnId"] {
        record["status"]=json!("completed");record["confirmation"]=json!("item/completed:contextCompaction");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_compaction_blocks_followup_and_thread_changes_until_terminal() {
        assert!(ensure_no_pending(&json!({"status":"requested"})).is_err());
        for record in [Value::Null,json!({"status":"completed"}),json!({"status":"failed"}),json!({"status":"cancelled"})] {
            assert!(ensure_no_pending(&record).is_ok());
        }
    }
    #[test]
    fn compaction_acknowledgement_is_not_completion_and_foreign_items_cannot_confirm() {
        let mut record=json!({"operationId":"compact-fixture","threadId":"thread-fixture","status":"requested","confirmation":null,"tokenUsage":null});
        observe(&mut record,"item/completed",&json!({"threadId":"thread-fixture","turnId":"turn-fixture","item":{"type":"contextCompaction","id":"item-fixture"}}));
        assert_eq!(record["status"],"requested");
        observe(&mut record,"item/started",&json!({"threadId":"thread-fixture","turnId":"turn-fixture","item":{"type":"contextCompaction","id":"item-fixture"}}));
        observe(&mut record,"item/completed",&json!({"threadId":"foreign-thread","turnId":"turn-fixture","item":{"type":"contextCompaction","id":"item-fixture"}}));
        observe(&mut record,"item/completed",&json!({"threadId":"thread-fixture","turnId":"turn-fixture","item":{"type":"contextCompaction","id":"foreign-item"}}));
        assert_eq!(record["status"],"requested");
        observe(&mut record,"item/completed",&json!({"threadId":"thread-fixture","turnId":"turn-fixture","item":{"type":"contextCompaction","id":"item-fixture"}}));
        assert_eq!(record["status"],"completed");assert_eq!(record["confirmation"],"item/completed:contextCompaction");assert_eq!(record["tokenUsage"],Value::Null);
        observe(&mut record,"thread/tokenUsage/updated",&json!({"threadId":"thread-fixture","tokenUsage":{"total":{"inputTokens":200,"outputTokens":20,"secret":"excluded"},"last":{"inputTokens":30},"modelContextWindow":1024}}));
        assert_eq!(record["tokenUsage"]["total"]["inputTokens"],200);assert!(record["tokenUsage"]["total"].get("secret").is_none());
    }
}
