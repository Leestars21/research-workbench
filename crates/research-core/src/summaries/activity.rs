//! Cross-paper activity and an explicit, idempotent import into continuous reading.
use crate::{err, hash, now, text, Core, CoreResult};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

/// Keep only identity and retention metadata supplied by the model adapter. A provider
/// API call cannot create a Codex conversation by attaching arbitrary extra fields.
pub(super) fn conversation(value: &Value) -> Option<Value> {
    crate::agent_identity::conversation(value)
}

fn elapsed(run: &Value) -> Option<i64> {
    let started = chrono::DateTime::parse_from_rfc3339(text(run, "createdAt")).ok()?;
    let end = if run["status"] == "running" {
        text(run, "finishedAt")
    } else {
        run["finishedAt"]
            .as_str()
            .unwrap_or_else(|| text(run, "updatedAt"))
    };
    let ended = chrono::DateTime::parse_from_rfc3339(end)
        .unwrap_or_else(|_| chrono::Utc::now().fixed_offset());
    Some((ended - started).num_milliseconds().max(0))
}

/// Reading a result or linking its note changes storage metadata, not the result the
/// user has already seen. Only generation state and recorded step outcomes advance it.
fn notification_version(run: &Value, status: &str, steps: &[Value]) -> String {
    let finished = run["finishedAt"]
        .as_str()
        .unwrap_or_else(|| text(run, "createdAt"));
    let outcomes: Vec<Value> = steps
        .iter()
        .map(|step| {
            json!({
                "id":step["id"],"status":step["status"],"attempts":step["attempts"],
                "finishedAt":step["finishedAt"].as_str().unwrap_or_else(||text(run,"createdAt")),
                "outputHash":hash(text(step,"text").as_bytes()),"truncated":step["truncated"],
                "error":step["error"]
            })
        })
        .collect();
    hash(
        json!({"id":run["id"],"status":status,"finishedAt":finished,"steps":outcomes})
            .to_string()
            .as_bytes(),
    )
}

impl Core {
    pub(super) fn summary_activity(&self, args: &Value) -> CoreResult<Value> {
        let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 200);
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut statement = db
            .prepare("SELECT data FROM summary_runs ORDER BY updated_at DESC LIMIT ?1")
            .map_err(|error| err("近期任务", error))?;
        let rows = statement
            .query_map([limit], |row| row.get::<_, String>(0))
            .map_err(|error| err("近期任务", error))?;
        let mut items = Vec::new();
        for data in rows {
            let data = data.map_err(|error| err("近期任务", error))?;
            let run: Value =
                serde_json::from_str(&data).map_err(|error| err("近期任务记录", error))?;
            let steps = run["steps"].as_array().cloned().unwrap_or_default();
            let alive = crate::reading::owner_alive(&run);
            let stored = text(&run, "status");
            let (status, activity, reason) = match (stored, alive) {
                ("running", Some(true)) => ("running", "running", ""),
                ("running", Some(false)) => (
                    "interrupted",
                    "interrupted",
                    "运行实例已经退出，已保存的步骤仍保留",
                ),
                ("running", None) => (
                    "interrupted",
                    "unknown",
                    "未确认原运行实例仍在生成；这条记录保留为未完成",
                ),
                _ => (stored, stored, ""),
            };
            let current = steps
                .iter()
                .position(|step| step["status"] == "running")
                .or_else(|| steps.iter().position(|step| step["status"] != "done"));
            let current_step = current.map(|index| json!({"id":steps[index]["id"],"title":steps[index]["title"],"status":steps[index]["status"],"index":index}));
            let error = steps
                .iter()
                .rev()
                .find_map(|step| step["error"]["message"].as_str())
                .unwrap_or(reason);
            let resumable = !matches!(stored, "done" | "superseded")
                && !(stored == "running" && alive == Some(true))
                && (run["evidence"].is_object()
                    || steps.iter().any(|step| step["context"].is_object()));
            items.push(json!({"id":run["id"],"runId":run["id"],"paperId":run["paperId"],"title":run["paper"]["title"],"paper":run["paper"],"template":run["template"],"attachmentKey":run["source"]["consideredAttachmentKey"],"status":status,"storedStatus":stored,"activityState":activity,"reason":reason,"createdAt":run["createdAt"],"startedAt":run["createdAt"],"updatedAt":run["updatedAt"],"elapsedMs":elapsed(&run),"stepCount":steps.len(),"totalSteps":steps.len(),"completedSteps":steps.iter().filter(|step| step["status"]=="done").count(),"currentStep":current_step,"summaryId":run["summaryId"],"conversation":run["conversation"],"readingSessionId":run["readingSessionId"],"canResume":resumable,"error":error,"readingPlan":run["readingPlan"],"notificationVersion":notification_version(&run,status,&steps)}));
        }
        Ok(json!({"items":items}))
    }

    pub(super) fn summary_conversation_open(&self, args: &Value) -> CoreResult<Value> {
        let run_id = text(args, "runId");
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("总结会话导入", error))?;
        let data: String = tx
            .query_row(
                "SELECT data FROM summary_runs WHERE id=?1",
                [run_id],
                |row| row.get(0),
            )
            .map_err(|error| err("总结会话读取", error))?;
        let mut run: Value =
            serde_json::from_str(&data).map_err(|error| err("总结会话记录", error))?;
        let linked = text(&run, "readingSessionId");
        if !linked.is_empty() {
            let session = crate::reading::session_row(&tx, linked)?;
            return Ok(
                json!({"sessionId":linked,"session":session,"runId":run_id,"conversation":run["conversation"],"importedSteps":session["summaryImport"]["stepIds"].as_array().map(Vec::len).unwrap_or(0),"reused":true}),
            );
        }
        if run["status"] == "running" && crate::reading::owner_alive(&run) == Some(true) {
            return Err("总结会话：任务仍在生成，请完成或停止后再打开问答记录。".into());
        }
        let steps: Vec<Value> = run["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|step| step["status"] == "done" && !text(step, "text").is_empty())
            .cloned()
            .collect();
        if steps.is_empty() {
            return Err("总结会话：还没有已完成的回答可打开。".into());
        }
        let bytes: usize = steps
            .iter()
            .map(|step| text(step, "text").len() + text(step, "prompt").len())
            .sum();
        if bytes > 8 * 1024 * 1024 {
            return Err(
                "总结会话：问答记录超过 8MB，已完整保留在总结生成记录中；没有裁剪或导入。".into(),
            );
        }
        let key = &hash(run_id.as_bytes())[..24];
        let session_id = format!("reading-summary-{key}");
        let note_id = format!("note-summary-{key}");
        let existing: Option<String> = tx
            .query_row(
                "SELECT data FROM agent_sessions WHERE id=?1",
                [&session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| err("总结会话检查", error))?;
        if existing.is_some() {
            return Err("总结会话：关联标识已有记录但导入关联缺失，未覆盖已有会话。".into());
        }
        let source = run["source"].clone();
        let retained = matches!(text(&run["conversation"],"adapter"),"app-server"|"claude-cli")
            && run["conversation"]["confirmedRetention"] == "retained"
            && (run["conversation"]["adapter"] != "claude-cli" || run["conversation"]["identityConfirmed"] == true);
        let complete_provider_history = retained
            && steps.iter().all(|step| {
                step["conversation"]["adapter"] == run["conversation"]["adapter"]
                    && step["conversation"]["agentKind"] == run["conversation"]["agentKind"]
                    && step["conversation"]["backendInstance"] == run["conversation"]["backendInstance"]
                    && step["conversation"]["threadId"] == run["conversation"]["threadId"]
                    && step["conversation"]["confirmedRetention"] == "retained"
                    && (step["conversation"]["adapter"] != "claude-cli" || step["conversation"]["identityConfirmed"] == true)
            });
        let provider_id = if retained {
            text(&run["conversation"], "threadId")
        } else {
            ""
        };
        let mut session = json!({"id":session_id,"workspaceId":crate::workspace_descriptor(&self.paths)["id"],"title":format!("{} · {}",text(&run["template"],"name"),text(&run["paper"],"title")),"paperId":run["paperId"],"revision":0,"draft":"","readerState":null,"providerThreadId":provider_id,"historyReplayRequired":!complete_provider_history,"noteId":note_id,"sources":[source],"scope":null,"draftConflicts":[],"createdAt":run["createdAt"],"updatedAt":now(),"sourceConversation":run["conversation"],"summaryImport":{"runId":run_id,"summaryId":run["summaryId"],"stepIds":steps.iter().map(|step| step["id"].clone()).collect::<Vec<_>>(),"runStatus":run["status"],"completeProviderHistory":complete_provider_history,"importedAt":now(),"newModelCalls":0}});
        crate::reading::store_session(&tx, &mut session)?;
        for (index, step) in steps.iter().enumerate() {
            let turn_key = &hash(format!("{run_id}:{}", text(step, "id")).as_bytes())[..24];
            let user_id = format!("message-summary-{turn_key}-user");
            let assistant_id = format!("message-summary-{turn_key}-assistant");
            let attempt_id = format!("attempt-summary-{turn_key}");
            let context = step.get("context").filter(|context| context.is_object()).cloned().unwrap_or_else(|| json!({"items":[],"sources":[source],"notice":"历史总结没有保存此步骤的完整原文上下文；未根据当前文献补造。"}));
            let prompt = step["requestPrompt"]
                .as_str()
                .unwrap_or_else(|| text(step, "prompt"));
            let generation = crate::reading::generation_audit(&Value::Null, &step["generation"]);
            let origin = json!({"kind":"summary-import","runId":run_id,"stepId":step["id"],"summaryId":run["summaryId"],"importedAt":now(),"newModelCalls":0});
            let user = json!({"id":user_id,"sessionId":session_id,"role":"user","ordinal":index*2,"text":text(step,"prompt"),"status":"completed","context":context,"sources":[source],"origin":origin,"createdAt":step["startedAt"]});
            let assistant = json!({"id":assistant_id,"sessionId":session_id,"role":"assistant","ordinal":index*2+1,"parentMessageId":user_id,"currentAttemptId":attempt_id,"text":step["text"],"status":"completed","origin":origin,"createdAt":step["finishedAt"]});
            crate::reading::store_message(&tx, &user)?;
            crate::reading::store_message(&tx, &assistant)?;
            let mut attempt = json!({"id":attempt_id,"sessionId":session_id,"messageId":assistant_id,"userMessageId":user_id,"question":text(step,"prompt"),"requestPrompt":prompt,"requestText":prompt,"requestPromptSource":if step["requestPrompt"].is_string(){"adapter-reported"}else{"core-prepared"},"context":context,"sources":[source],"generation":generation,"status":"completed","sequence":0,"revision":0,"text":step["text"],"startedAt":step["startedAt"],"endedAt":step["finishedAt"],"origin":origin,"conversation":step["conversation"],"model":step["model"],"usage":step["usage"],"elapsedMs":step["elapsedMs"]});
            crate::reading::store_attempt(&tx, &mut attempt)?;
        }
        crate::reading::notes::refresh(&tx, &session, true)?;
        run["readingSessionId"] = json!(session_id);
        run["updatedAt"] = json!(now());
        tx.execute(
            "UPDATE summary_runs SET data=?1,updated_at=?2 WHERE id=?3",
            params![run.to_string(), text(&run, "updatedAt"), run_id],
        )
        .map_err(|error| err("总结会话关联", error))?;
        tx.commit()
            .map_err(|error| err("总结会话导入提交", error))?;
        drop(db);
        let projection = self
            .project_note(&note_id)
            .unwrap_or_else(|error| json!({"status":"failed","localSaved":true,"message":error}));
        Ok(
            json!({"sessionId":session_id,"session":session,"runId":run_id,"conversation":run["conversation"],"importedSteps":steps.len(),"reused":false,"projection":projection}),
        )
    }
}
