//! Explicit reconciliation preserves the old call's unknown outcome and terminal result.
use super::*;

fn replay_policy(run: &Value, claim: &Value) -> CoreResult<()> {
    let scope = &run["request"]["businessTools"];
    let object = &scope["object"];
    let args = &claim["arguments"];
    match text(claim, "toolId") {
        "business.object.read" if matches!(text(args, "kind"), "note" | "project")
            && args["id"] == object["id"] && args["kind"] == object["kind"]
            && !text(object, "expectedUpdatedAt").is_empty() => Ok(()),
        "business.task.read" if args["kind"] == "journal-club" && args["id"] == object["id"]
            && object["expectedVersion"].as_u64().is_some()
            && !text(object, "expectedUpdatedAt").is_empty() => Ok(()),
        _ => Err("该调用缺少本版可读回的冻结对象版本，或属于提案、网络调用；原执行结果仍待核对，未自动重放。".into()),
    }
}

fn validate_readback_result(run: &Value, receipt: &Value) -> CoreResult<()> {
    let args = &receipt["arguments"];
    let guard = &run["request"]["businessTools"]["object"];
    if receipt["state"] == "failed" {
        if receipt["recovery"]["sourceVerified"] != false
            || text(&receipt["error"], "code").is_empty()
            || text(&receipt["error"], "message").is_empty()
        {
            return Err("失败读回缺少准确错误或来源状态。".into());
        }
        return Ok(());
    }
    let result = &receipt["result"];
    let valid = if receipt["toolId"] == "business.object.read" {
        result["kind"] == args["kind"]
            && result["id"] == args["id"]
            && result["object"]["id"] == args["id"]
            && result["object"]["updatedAt"] == guard["expectedUpdatedAt"]
    } else {
        result["run"]["id"] == args["id"]
            && result["run"]["workspaceId"] == run["workspaceId"]
            && result["run"]["revision"] == guard["expectedVersion"]
            && result["run"]["updatedAt"] == guard["expectedUpdatedAt"]
    };
    if !valid {
        return Err("读回结果与原冻结对象或版本不同。".into());
    }
    Ok(())
}

pub(crate) fn validate_reconciliations(run: &Value) -> CoreResult<()> {
    if run["toolReconciliations"].is_null() {
        return Ok(());
    }
    let records = run["toolReconciliations"]
        .as_array()
        .ok_or("工具对账记录必须为列表。")?;
    let claims = run["toolClaims"]
        .as_array()
        .ok_or("工具对账缺少原调用记录。")?;
    let scope = &run["request"]["businessTools"];
    let mut ids = BTreeSet::new();
    if claims.len() + records.len() > scope["maxCalls"].as_u64().unwrap_or(0) as usize {
        return Err("工具对账超出原任务累计调用预算。".into());
    }
    for receipt in records {
        receipt_valid(receipt)?;
        let matching: Vec<_> = claims
            .iter()
            .filter(|claim| claim["callId"] == receipt["callId"])
            .collect();
        if run["origin"]["module"] != "journal-club"
            || receipt["formatVersion"] != 1
            || receipt["workspaceId"] != run["workspaceId"]
            || receipt["runId"] != run["id"]
            || !ids.insert(text(receipt, "callId"))
            || matching.len() != 1
            || !matches!(text(receipt, "state"), "completed" | "failed")
            || receipt["recovery"]["kind"] != "read-only-replay"
            || receipt["recovery"]["originalResult"] != "unknown"
            || text(&receipt["recovery"], "confirmedAt").is_empty()
            || (receipt["state"] == "completed" && receipt["recovery"]["sourceVerified"] != true)
            || run["toolTrace"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|old| old["callId"] == receipt["callId"])
        {
            return Err("工具对账与原任务、调用或恢复结果不一致。".into());
        }
        let claim = matching[0];
        if claim["toolId"] != receipt["toolId"]
            || claim["arguments"] != receipt["arguments"]
            || claim["startedAt"] != receipt["startedAt"]
        {
            return Err("工具对账不能重绑原调用参数或时间。".into());
        }
        let spec = definitions()
            .into_iter()
            .find(|tool| tool["id"] == claim["toolId"])
            .ok_or("未知对账工具。")?;
        if spec["effect"] != "read"
            || spec["network"] != false
            || !scope["toolIds"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|id| id == &claim["toolId"])
        {
            return Err("工具对账不属于原任务的本地读取授权。".into());
        }
        validate_value(&claim["arguments"], &spec["inputSchema"])?;
        replay_policy(run, claim)?;
        validate_readback_result(run, receipt)?;
    }
    Ok(())
}

fn saved_receipt(run: &Value, call_id: &str) -> Option<Value> {
    ["toolTrace", "toolReconciliations"]
        .into_iter()
        .flat_map(|key| run[key].as_array().into_iter().flatten())
        .find(|receipt| receipt["callId"] == call_id)
        .cloned()
}

fn response(run: &Value, call_id: &str, receipt: Value, reused: bool) -> Value {
    json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":call_id,
        "state":receipt["state"],"active":false,"reused":reused,"replayed":!receipt["recovery"].is_null(),
        "nextAction":"none","receipt":receipt})
}

fn verify_saved_object(
    db: &rusqlite::Connection,
    claim: &Value,
    receipt: &Value,
) -> CoreResult<()> {
    let args = &claim["arguments"];
    let object = &receipt["result"]["object"];
    match (text(claim, "toolId"), text(args, "kind")) {
        ("business.object.read", "note") => {
            if crate::local_lifecycle::deleted(db, "note", text(args, "id"))? {
                return Err("笔记已删除，未恢复或认领旧对象。".into());
            }
            let current: Option<Value> = db.query_row("SELECT id,paper_id,title,content,updated_at FROM notes WHERE id=?1", [text(args, "id")],
                |row| Ok(json!({"id":row.get::<_,String>(0)?,"paperId":row.get::<_,String>(1)?,"title":row.get::<_,String>(2)?,"content":row.get::<_,String>(3)?,"updatedAt":row.get::<_,String>(4)?})))
                .optional().map_err(|error| err("对账笔记读回", error))?;
            let current = current.ok_or("笔记已不存在，原调用结果保持待核对。")?;
            if ["id", "paperId", "title", "content", "updatedAt"]
                .iter()
                .any(|key| current[*key] != object[*key])
            {
                return Err("对账期间笔记已更新，未覆盖人工内容或登记旧读回。".into());
            }
        }
        ("business.object.read", "project") => {
            if crate::local_lifecycle::deleted(db, "project", text(args, "id"))? {
                return Err("项目已删除，原调用结果保持待核对。".into());
            }
            let raw: Option<String> = db
                .query_row(
                    "SELECT data FROM projects WHERE id=?1",
                    [text(args, "id")],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| err("对账项目读回", error))?;
            let current: Value = serde_json::from_str(&raw.ok_or("项目已不存在。")?)
                .map_err(|error| err("对账项目JSON", error))?;
            if &current != object {
                return Err("对账期间项目已更新，原结果没有覆盖新版本。".into());
            }
        }
        ("business.task.read", "journal-club") => {
            let current = crate::journal_club::load_run(db, text(args, "id"))?;
            let read = &receipt["result"]["run"];
            if current["revision"] != read["revision"] || current["updatedAt"] != read["updatedAt"]
            {
                return Err("对账期间组会任务已更新，请核对当前记录。".into());
            }
        }
        _ => return Err("此工具不支持对象读回对账。".into()),
    }
    Ok(())
}

impl Core {
    fn reconciliation_activity(&self, args: &Value) -> CoreResult<()> {
        let model = self.call(
            "model.runs.get",
            json!({"workspaceId":args["workspaceId"],"id":args["runId"]}),
        )?;
        if model["run"]["active"] != false {
            return Err("原任务仍在执行或活动归属尚未确认，未重放工具调用。".into());
        }
        Ok(())
    }

    pub(super) fn business_tool_reconcile(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("请明确确认核对原工具调用。".into());
        }
        let run = self.business_run(args, false)?;
        if run["origin"]["module"] != "journal-club" || text(&run["origin"], "objectId").is_empty()
        {
            return Err("本版工具对账只支持所属组会任务。".into());
        }
        if !args["expectedRevision"].is_u64() || args["expectedRevision"] != run["revision"] {
            return Err("原模型任务版本已变化，请重新核对；旧记录没有覆盖。".into());
        }
        self.reconciliation_activity(args)?;
        let call_id = text(args, "callId");
        if let Some(receipt) = saved_receipt(&run, call_id) {
            return Ok(response(&run, call_id, receipt, true));
        }
        let claims = run["toolClaims"]
            .as_array()
            .ok_or("原任务没有待核对的工具调用。")?;
        let matching: Vec<_> = claims
            .iter()
            .filter(|claim| claim["callId"] == call_id)
            .collect();
        if matching.len() != 1 {
            return Err("原工具调用不存在或身份重复，未进行重放。".into());
        }
        let claim = matching[0];
        let scope = &run["request"]["businessTools"];
        let spec = definitions()
            .into_iter()
            .find(|tool| tool["id"] == claim["toolId"])
            .ok_or("原工具身份未知。")?;
        if !scope["toolIds"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|id| id == &claim["toolId"])
        {
            return Err("原工具不在本任务授权内。".into());
        }
        validate_value(&claim["arguments"], &spec["inputSchema"])?;
        let reason = if spec["effect"] != "read" || spec["network"] != false {
            Some("提案、对象写入和网络调用的原执行结果尚未确认；本次未重复执行。".to_string())
        } else if let Err(message) = replay_policy(&run, claim) {
            Some(message)
        } else if claims.len() + run["toolReconciliations"].as_array().map_or(0, Vec::len)
            >= scope["maxCalls"].as_u64().unwrap_or(0) as usize
        {
            Some("本任务已达到累计工具调用预算，原调用结果保持待核对。".to_string())
        } else {
            None
        };
        if let Some(message) = reason {
            return Ok(
                json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":call_id,"state":"needs-attention",
                "active":false,"reused":false,"replayed":false,"nextAction":"review-result","message":message}),
            );
        }
        let confirmed_at = now();
        let result = self.business_execute(text(claim, "toolId"), &claim["arguments"], scope, &run);
        let mut receipt = json!({"formatVersion":1,"workspaceId":run["workspaceId"],"runId":run["id"],"callId":call_id,
            "toolId":claim["toolId"],"arguments":claim["arguments"],"startedAt":claim["startedAt"],"completedAt":now(),
            "recovery":{"kind":"read-only-replay","originalResult":"unknown","confirmedAt":confirmed_at,"sourceVerified":false}});
        match result {
            Ok(value) if value.to_string().len() <= MAX_TOOL_BYTES => {
                receipt["state"] = json!("completed");
                receipt["result"] = value;
                receipt["recovery"]["sourceVerified"] = json!(true);
            }
            Ok(_) => {
                receipt["state"] = json!("failed");
                receipt["error"] =
                    json!({"code":"result-budget","message":"只读恢复结果超过原工具保存预算。"});
            }
            Err(message) => {
                receipt["state"] = json!("failed");
                receipt["error"] = json!({"code":"read-replay-failed","message":message});
            }
        }
        receipt["fingerprint"] = json!(crate::model_runs::fingerprint(&receipt));
        self.reconciliation_activity(args)?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("工具对账事务", error))?;
        let mut live = persisted_run(&tx, text(args, "runId"))?;
        validate_trace(&live)?;
        validate_reconciliations(&live)?;
        if let Some(old) = saved_receipt(&live, call_id) {
            return Ok(response(&live, call_id, old, true));
        }
        if live["revision"] != run["revision"]
            || live["requestFingerprint"] != run["requestFingerprint"]
            || live["toolClaims"] != run["toolClaims"]
            || live["toolTrace"] != run["toolTrace"]
            || live["toolReconciliations"] != run["toolReconciliations"]
        {
            return Err("对账期间任务记录已变化，本次读回未覆盖旧记录。".into());
        }
        if receipt["state"] == "completed" {
            verify_saved_object(&tx, claim, &receipt)?;
        }
        let mut records = live["toolReconciliations"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        records.push(receipt.clone());
        live["toolReconciliations"] = json!(records);
        validate_reconciliations(&live)?;
        tx.execute(
            "UPDATE model_runs SET data=?1 WHERE id=?2",
            params![live.to_string(), text(args, "runId")],
        )
        .map_err(|error| err("工具对账保存", error))?;
        tx.commit().map_err(|error| err("工具对账提交", error))?;
        Ok(response(&live, call_id, receipt, false))
    }
}
