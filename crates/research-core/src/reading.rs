//! Continuous reading records are independent of the provider's running conversation.
use crate::{err, hash, id, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

pub(crate) mod notes;
mod activity;
mod continuation;
mod navigation;
pub(crate) use activity::model_activity;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod activity_tests;

const MAX_RECORD_BYTES: usize = 5 * 1024 * 1024;
const DRAFT_FIELDS: [&str; 8] = [
    "draft",
    "scope",
    "readerState",
    "title",
    "providerThreadId",
    "providerConversation",
    "historyReplayRequired",
    "cwd",
];

pub(crate) fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn required_id<'a>(args: &'a Value, key: &str) -> CoreResult<&'a str> {
    let value = text(args, key);
    if valid_id(value) {
        Ok(value)
    } else {
        Err(format!("阅读会话：{key} 标识无效"))
    }
}

fn record_size(value: &Value) -> CoreResult<()> {
    if value.to_string().len() > MAX_RECORD_BYTES {
        Err("阅读会话：单次保存超过 5MB，请缩小本次发送资料；已保存的历史不会裁剪。".into())
    } else {
        Ok(())
    }
}

fn same_budget_origin(left: &Value, right: &Value) -> bool {
    ["module", "objectId", "projectId"].iter().all(|key| text(left, key) == text(right, key))
}

fn reading_context_binding(attempt: &Value, incoming: &Value) -> CoreResult<()> {
    let original = &attempt["contextRecord"];
    if text(original, "modelRunId").is_empty() && text(incoming, "modelRunId").is_empty() {
        return Ok(());
    }
    for key in ["modelRunId", "sessionId", "question"] {
        if text(original, key) != text(incoming, key) {
            return Err(format!("执行预算：不能在事件保存时改变冻结的 {key} 关联，读取历史未覆盖。"));
        }
    }
    if original["context"] != incoming["context"] || !same_budget_origin(&original["origin"], &incoming["origin"]) {
        return Err("执行预算：不能在事件保存时改变冻结资料或业务来源，读取历史未覆盖。".into());
    }
    Ok(())
}

fn reading_budget_binding(db: &Connection, session: &Value, attempt: &Value, activity: &Value) -> CoreResult<()> {
    let mut requires_model_run = false;
    let original = &attempt["contextRecord"];
    for meter in [activity.get("contextMeter"), activity.get("execution").and_then(|summary| summary.get("contextMeter"))].into_iter().flatten() {
        let Some(budget) = meter.get("budget") else { continue; };
        if budget["workspaceId"] != session["workspaceId"] {
            return Err("执行预算：回执不属于该阅读会话的工作区。".into());
        }
        if budget["attemptId"] == attempt["id"] || budget["attemptId"] == attempt["uiOperationId"] {
            continue;
        }
        if !valid_id(text(original, "modelRunId")) || budget["attemptId"] != original["modelRunId"] {
            return Err("执行预算：回执不属于该阅读attempt或原关联模型运行。".into());
        }
        requires_model_run = true;
    }
    if !requires_model_run { return Ok(()); }
    // Use the already-held transaction and the original binding. Late save events
    // may follow inference completion; they do not authorize another model turn.
    let run = crate::model_runs::reading_budget_run(db, text(original, "modelRunId"))?;
    let frozen = &run["request"]["contextRecord"];
    let frozen_context = run["request"].get("context").filter(|value| !value.is_null()).unwrap_or(&frozen["context"]);
    let frozen_question = if text(frozen, "question").is_empty() { text(&run["request"], "contextQuestion") } else { text(frozen, "question") };
    if run["workspaceId"] != session["workspaceId"] || original["sessionId"] != session["id"]
        || frozen["sessionId"] != session["id"] || frozen["modelRunId"] != run["id"]
        || original["context"] != *frozen_context || frozen_question.is_empty()
        || text(original, "question") != frozen_question
        || !same_budget_origin(&original["origin"], &run["origin"])
        || !same_budget_origin(&frozen["origin"], &run["origin"]) {
        return Err("执行预算：原关联模型运行与该会话、问题或冻结资料不匹配，读取历史未覆盖。".into());
    }
    Ok(())
}

fn has_reading_note(db: &Connection, session_id: &str) -> CoreResult<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM reading_notes WHERE session_id=?1)",
        [session_id],
        |row| row.get(0),
    )
    .map_err(|error| err("阅读会话绑定检查", error))
}

fn expected_revision(args: &Value) -> CoreResult<u64> {
    args["expectedRevision"]
        .as_u64()
        .ok_or_else(|| "阅读会话：expectedRevision 必须为非负整数。".into())
}

fn check_revision(session: &Value, expected: u64) -> CoreResult<()> {
    if session["revision"].as_u64() != Some(expected) {
        return Err("阅读会话：其他窗口已更新该会话，请重新加载；输入草稿仍在当前窗口。".into());
    }
    Ok(())
}

fn check_draft_value(key: &str, value: &Value) -> CoreResult<()> {
    let valid = match key {
        "draft" | "title" | "providerThreadId" => value.is_string(),
        "scope" | "readerState" => value.is_null() || value.is_object(),
        "providerConversation" => value.is_null() || crate::agent_identity::conversation(value).is_some(),
        "historyReplayRequired" => value.is_boolean(),
        "cwd" => value.is_null() || value.as_str().is_some_and(|value| value.len() <= 2048 && !value.chars().any(char::is_control)),
        _ => return Err(format!("阅读草稿：不允许保存字段 {key}。")),
    };
    if !valid {
        return Err(format!("阅读草稿：字段 {key} 类型无效。"));
    }
    Ok(())
}

fn draft_fields(value: &Value, label: &str) -> CoreResult<Value> {
    let object = value
        .as_object()
        .filter(|object| !object.is_empty())
        .ok_or_else(|| format!("阅读草稿：{label} 必须是非空字段对象。"))?;
    for (key, value) in object {
        check_draft_value(key, value)?;
    }
    Ok(value.clone())
}

fn same_draft_keys(left: &Value, right: &Value) -> bool {
    match (left.as_object(), right.as_object()) {
        (Some(left), Some(right)) => {
            left.len() == right.len() && left.keys().all(|key| right.contains_key(key))
        }
        _ => false,
    }
}

fn check_remote_fields(session: &Value, remote: &Value) -> CoreResult<()> {
    for (key, value) in remote
        .as_object()
        .ok_or("阅读草稿：保存的远端副本格式无效。")?
    {
        if &session[key] != value {
            return Err(format!(
                "阅读草稿：字段 {key} 已再次变化，请读取最新版本并重新保存冲突；双方副本仍保留。"
            ));
        }
    }
    Ok(())
}

fn draft_conflicts(session: &Value) -> CoreResult<Vec<Value>> {
    match session.get("draftConflicts") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(conflicts)) if conflicts.iter().all(Value::is_object) => {
            Ok(conflicts.clone())
        }
        _ => Err("阅读草稿：历史冲突记录格式无效，未覆盖原记录。".into()),
    }
}

pub(crate) fn session_row(db: &Connection, session_id: &str) -> CoreResult<Value> {
    crate::local_lifecycle::assert_session_writable(db,session_id)?;
    let value: Option<String> = db
        .query_row(
            "SELECT data FROM agent_sessions WHERE id=?1",
            [session_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| err("阅读会话读取", e))?;
    let value = value.ok_or("阅读会话：没有找到该会话")?;
    serde_json::from_str(&value).map_err(|e| err("阅读会话记录", e))
}

pub(crate) fn store_session(db: &Connection, session: &mut Value) -> CoreResult<()> {
    crate::local_lifecycle::assert_session_writable(db,text(session,"id"))?;
    session["revision"] = json!(session["revision"].as_u64().unwrap_or(0) + 1);
    session["updatedAt"] = json!(now());
    record_size(session)?;
    db.execute("INSERT INTO agent_sessions(id,data,updated_at) VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",
        params![text(session,"id"), session.to_string(), text(session,"updatedAt")]).map_err(|e| err("阅读会话保存", e))?;
    Ok(())
}

pub(crate) fn attempt_row(db: &Connection, attempt_id: &str) -> CoreResult<Option<Value>> {
    let value: Option<String> = db
        .query_row(
            "SELECT data FROM reading_attempts WHERE id=?1",
            [attempt_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| err("生成尝试读取", e))?;
    value
        .map(|v| serde_json::from_str(&v).map_err(|e| err("生成尝试记录", e)))
        .transpose()
}

pub(crate) fn store_attempt(db: &Connection, attempt: &mut Value) -> CoreResult<()> {
    attempt["revision"] = json!(attempt["revision"].as_u64().unwrap_or(0) + 1);
    attempt["updatedAt"] = json!(now());
    record_size(attempt)?;
    db.execute("INSERT INTO reading_attempts(id,session_id,message_id,status,sequence,revision,data,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(id) DO UPDATE SET status=excluded.status,sequence=excluded.sequence,revision=excluded.revision,data=excluded.data,updated_at=excluded.updated_at",
        params![text(attempt,"id"), text(attempt,"sessionId"), text(attempt,"messageId"), text(attempt,"status"), attempt["sequence"].as_i64().unwrap_or(0), attempt["revision"].as_i64().unwrap_or(1), attempt.to_string(), text(attempt,"updatedAt")])
        .map_err(|e| err("生成尝试保存", e))?;
    Ok(())
}

pub(crate) fn message_row(db: &Connection, message_id: &str) -> CoreResult<Option<Value>> {
    let value: Option<String> = db
        .query_row(
            "SELECT data FROM reading_messages WHERE id=?1",
            [message_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| err("阅读消息读取", e))?;
    value
        .map(|v| serde_json::from_str(&v).map_err(|e| err("阅读消息记录", e)))
        .transpose()
}

pub(crate) fn store_message(db: &Connection, message: &Value) -> CoreResult<()> {
    db.execute("INSERT INTO reading_messages(id,session_id,role,ordinal,data,updated_at) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",
        params![text(message,"id"), text(message,"sessionId"), text(message,"role"), message["ordinal"].as_i64().unwrap_or(0), message.to_string(), now()])
        .map_err(|e| err("阅读消息保存", e))?;
    Ok(())
}

fn rows(db: &Connection, sql: &str, session_id: &str) -> CoreResult<Vec<Value>> {
    let mut statement = db.prepare(sql).map_err(|e| err("阅读记录列表", e))?;
    let records = statement
        .query_map([session_id], |r| r.get::<_, String>(0))
        .map_err(|e| err("阅读记录列表", e))?;
    records
        .map(|row| {
            let row = row.map_err(|e| err("阅读记录列表", e))?;
            serde_json::from_str(&row).map_err(|e| err("阅读记录解析", e))
        })
        .collect()
}

pub(crate) fn messages(db: &Connection, session_id: &str) -> CoreResult<Vec<Value>> {
    let mut items = rows(
        db,
        "SELECT data FROM reading_messages WHERE session_id=?1 ORDER BY ordinal",
        session_id,
    )?;
    for message in &mut items {
        if text(message, "role") == "assistant" {
            if let Some(attempt) = attempt_row(db, text(message, "currentAttemptId"))? {
                for key in [
                    "text",
                    "status",
                    "generation",
                    "context",
                    "contextRecord",
                    "sources",
                    "uiOperationId",
                    "error",
                ] {
                    message[key] = attempt[key].clone();
                }
                if let Some(activity) = attempt.get("streamActivity") {
                    message["streamActivity"] = activity.clone();
                }
                message["attemptId"] = attempt["id"].clone();
            }
        }
    }
    Ok(items)
}

pub(crate) fn terminal(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "cancelled" | "interrupted" | "superseded"
    )
}

fn valid_status(status: &str) -> bool {
    terminal(status) || matches!(status, "draft" | "generating")
}

pub(crate) fn generation_audit(existing: &Value, incoming: &Value) -> Value {
    let mut audit = if existing.is_object() {
        existing.clone()
    } else {
        json!({"requested":{},"sent":{},"confirmed":{"model":null,"reasoningEffort":null,"temperature":null,"maxTokens":null},"configurationSource":"unknown","capabilitySource":"unknown"})
    };
    if !incoming.is_object() {
        return audit;
    }
    for section in ["requested", "sent", "confirmed"] {
        // The user's original choices remain attached to this attempt.
        if section == "requested" && audit[section].as_object().is_some_and(|v| !v.is_empty()) {
            continue;
        }
        if let Some(fields) = incoming[section].as_object() {
            for key in [
                "model",
                "reasoningEffort",
                "timeoutSeconds",
                "temperature",
                "maxTokens",
            ] {
                if let Some(value) = fields.get(key) {
                    audit[section][key] = value.clone();
                }
            }
        }
    }
    for key in ["configurationSource", "capabilitySource"] {
        if incoming[key].is_string() {
            audit[key] = incoming[key].clone();
        }
    }
    audit
}

fn ensure_current_sources(sources: &Value) -> CoreResult<()> {
    if !sources.is_array() {
        return Err("阅读会话：来源快照必须是数组".into());
    }
    for source in sources.as_array().into_iter().flatten() {
        if !text(source, "attachmentKey").is_empty()
            && (text(source, "contentStatus") != "current"
                || text(source, "contentSha256").is_empty()
                || text(source, "libraryIdentity").is_empty()
                || text(source, "paperId").is_empty())
        {
            return Err(
                "阅读会话：本次附件来源未核验或已失效，请重新核验后提问。历史记录仍保留。".into(),
            );
        }
    }
    Ok(())
}

fn merge_sources(session: &mut Value, sources: &Value) {
    let mut all = session["sources"].as_array().cloned().unwrap_or_default();
    for source in sources.as_array().into_iter().flatten() {
        if !all.iter().any(|old| {
            [
                "workspaceId",
                "libraryIdentity",
                "libraryScope",
                "paperId",
                "itemKey",
                "attachmentKey",
                "contentSha256",
                "extractionMethod",
                "extractionVersion",
                "extractionFingerprint",
            ]
            .iter()
            .all(|key| old[key] == source[key])
        }) {
            all.push(source.clone());
        }
    }
    session["sources"] = json!(all);
    session["latestSources"] = sources.clone();
}

fn public_receipt(receipt: &Value) -> Value {
    let mut stored = json!({});
    for key in [
        "id",
        "requestId",
        "providerRequestId",
        "threadId",
        "sessionId",
        "turnId",
        "uiOperationId",
        "queued",
        "promptCharacters",
        "evidence",
        "adapter",
        "agentKind",
        "backendInstance",
        "model",
        "reasoningEffort",
    ] {
        if let Some(value) = receipt.get(key) {
            stored[key] = value.clone();
        }
    }
    for key in ["turn", "thread"] {
        if let Some(value) = receipt[key].as_object() {
            let mut identity = json!({});
            for field in ["id", "status", "model", "reasoningEffort"] {
                if let Some(value) = value.get(field) {
                    identity[field] = value.clone();
                }
            }
            stored[key] = identity;
        }
    }
    if receipt["generation"].is_object() {
        stored["generation"] = generation_audit(&Value::Null, &receipt["generation"]);
    }
    if let Some(conversation)=crate::agent_identity::conversation(&receipt["conversation"]) {stored["conversation"]=conversation;}
    stored
}

fn receipt_generation(existing: &Value, incoming: &Value) -> (Value, Vec<Value>) {
    let mut merged = generation_audit(existing, incoming);
    let mut conflicts = Vec::new();
    for section in ["sent", "confirmed"] {
        for key in [
            "model",
            "reasoningEffort",
            "timeoutSeconds",
            "temperature",
            "maxTokens",
        ] {
            let old = &existing[section][key];
            let new = &incoming[section][key];
            if !old.is_null() {
                if !new.is_null() && new != old {
                    conflicts
                        .push(json!({"section":section,"field":key,"baseline":old,"incoming":new}));
                }
                // A delayed or incomplete receipt cannot erase a value already recorded.
                merged[section][key] = old.clone();
            }
        }
    }
    (merged, conflicts)
}

impl Core {
    pub(crate) fn preserve_projected_note_edit(
        &self,
        db: &Connection,
        note_id: &str,
    ) -> CoreResult<Value> {
        self.preserve_whole_note_edit(db,note_id,true)
    }

    pub(crate) fn preserve_independent_note_edit(&self, db: &Connection, note_id: &str) -> CoreResult<Value> {
        self.preserve_whole_note_edit(db,note_id,false)
    }

    fn preserve_whole_note_edit(&self, db: &Connection, note_id: &str, refresh: bool) -> CoreResult<Value> {
        let binding: Option<(String, String)> = db
            .query_row(
                "SELECT session_id,data FROM reading_notes WHERE note_id=?1",
                [note_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| err("文件编辑会话绑定", error))?;
        let Some((session_id, raw)) = binding else {
            return Ok(Value::Null);
        };
        let session_deleted = crate::local_lifecycle::deleted(db,"session",&session_id)?;
        let mut session = if session_deleted { crate::local_lifecycle::raw_session(db,&session_id)? } else { session_row(db, &session_id)? };
        let mut metadata: Value =
            serde_json::from_str(&raw).map_err(|error| err("文件编辑会话笔记", error))?;
        if text(&session, "noteId") != note_id
            || !metadata.is_object()
            || text(&metadata, "noteId") != note_id
        {
            return Err("笔记文件：会话笔记绑定不一致，未覆盖原记录。".into());
        }
        // A newly accepted file/merge is a new whole-document edit, even after an earlier manual choice.
        metadata["manualDocument"] = json!(true);
        metadata["acceptedIncomingHash"] = Value::Null;
        if metadata["contentConflict"].is_object() {
            let body: String = db.query_row("SELECT content FROM notes WHERE id=?1",[note_id],|row|row.get(0)).map_err(|error|err("整份笔记人工正文",error))?;
            if text(&metadata["contentConflict"],"local") != body {
                metadata["contentConflict"]["previousLocal"] = metadata["contentConflict"]["local"].clone();
                metadata["contentConflict"]["local"] = json!(body);
                metadata["contentConflict"]["detectedAt"] = json!(now());
            }
        }
        db.execute(
            "UPDATE reading_notes SET data=?1 WHERE session_id=?2",
            params![metadata.to_string(), session_id],
        )
        .map_err(|error| err("文件编辑人工版本保护", error))?;
        if session_deleted { return Ok(json!({"note":notes::view(db,&session_id)?,"sessionDeleted":true})); }
        if !refresh { return Ok(json!({"note":notes::view(db,&session_id)?,"session":session})); }
        notes::refresh(db, &session, true)?;
        let note = notes::view(db, &session_id)?;
        session["noteRevision"] = note["revision"].clone();
        store_session(db, &mut session)?;
        Ok(json!({"session":session,"note":note}))
    }

    pub(crate) fn reading_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "reading.create" => self.reading_create(args),
            "reading.list" => self.reading_list(args),
            "reading.get" => self.reading_get(args),
            "reading.save" => self.reading_save(args),
            "reading.draft.conflict" => self.reading_draft_conflict(args),
            "reading.draft.resolve" => self.reading_draft_resolve(args),
            "reading.begin" => self.reading_begin(args),
            "reading.event" => self.reading_event(args),
            "reading.receipt" => self.reading_receipt(args),
            "reading.cancel" => self.reading_cancel(args),
            "reading.recover" => self.reading_recover(args),
            "reading.note.update" => self.reading_note_update(args),
            "reading.continuation.prepare" => self.reading_continuation_prepare(args),
            "reading.continuation.save" => self.reading_continuation_save(args),
            "reading.continuation.activate" => self.reading_continuation_activate(args),
            "reading.continuation.native.save" => self.reading_continuation_native_save(args),
            _ => return None,
        })
    }

    fn reading_create(&self, args: &Value) -> CoreResult<Value> {
        record_size(args)?;
        let draft = match args.get("draft") {
            Some(value) => value.as_str().ok_or("阅读会话：初始输入草稿必须是文本")?,
            None => "",
        };
        let reader_state = args.get("readerState").cloned().unwrap_or(Value::Null);
        if !reader_state.is_null() && !reader_state.is_object() {
            return Err("阅读会话：初始阅读位置必须是结构化对象。".into());
        }
        let session_id = if text(args, "id").is_empty() {
            id("reading")
        } else {
            required_id(args, "id")?.to_string()
        };
        let note_id = id("note");
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("阅读会话创建", e))?;
        let existing: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE id=?1)",
                [&session_id],
                |r| r.get(0),
            )
            .map_err(|e| err("阅读会话检查", e))?;
        if existing {
            if !has_reading_note(&tx, &session_id)? {
                return Err(
                    "阅读会话：该标识已属于旧提供方会话，未覆盖原记录；请使用新的阅读会话标识。"
                        .into(),
                );
            }
            let session = session_row(&tx, &session_id)?;
            if !text(args, "paperId").is_empty()
                && text(args, "paperId") != text(&session, "paperId")
            {
                return Err("阅读会话：该标识已属于另一篇文献，未覆盖原会话。".into());
            }
            return Ok(json!({"session":session,"reused":true}));
        }
        let title = if text(args, "title").trim().is_empty() {
            "阅读会话"
        } else {
            text(args, "title")
        };
        let mut session = json!({"id":session_id,"workspaceId":crate::workspace_descriptor(&self.paths)["id"],"title":title,"paperId":text(args,"paperId"),"revision":0,"draft":draft,"readerState":reader_state,"providerThreadId":text(args,"providerThreadId"),"historyReplayRequired":false,"noteId":note_id,"sources":args.get("sources").cloned().unwrap_or(json!([])),"scope":args.get("scope").cloned().unwrap_or(Value::Null),"draftConflicts":[],"createdAt":now(),"updatedAt":now()});
        session["providerConversation"]=crate::agent_identity::conversation(&args["providerConversation"]).unwrap_or(Value::Null);
        if let Some(value) = args.get("cwd") { session["cwd"] = crate::agent_identity::working_directory(value)?; }
        store_session(&tx, &mut session)?;
        if let Some(legacy) = args["legacyMessages"].as_array() {
            import_legacy(&tx, &mut session, legacy, &args["legacyContext"])?;
            store_session(&tx, &mut session)?;
        }
        notes::refresh(&tx, &session, true)?;
        tx.commit().map_err(|e| err("阅读会话创建提交", e))?;
        drop(db);
        let projection = self
            .project_note(&note_id)
            .unwrap_or_else(|error| json!({"status":"failed","localSaved":true,"message":error}));
        Ok(json!({"session":session,"projection":projection,"reused":false}))
    }

    fn reading_list(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut statement = db
            .prepare("SELECT sessions.data,reading.data,(SELECT COUNT(*) FROM reading_messages WHERE session_id=sessions.id AND role='user') FROM agent_sessions AS sessions INNER JOIN reading_notes AS reading ON reading.session_id=sessions.id WHERE NOT EXISTS(SELECT 1 FROM local_trash WHERE kind='session' AND object_id=sessions.id AND restored_at IS NULL) ORDER BY sessions.updated_at DESC")
            .map_err(|e| err("阅读会话列表", e))?;
        let records = statement
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, u64>(2)?)))
            .map_err(|e| err("阅读会话列表", e))?;
        let mut items = Vec::new();
        for row in records {
            let (session_data, note_data, turn_count) = row.map_err(|e| err("阅读会话列表", e))?;
            let mut session: Value = serde_json::from_str(&session_data)
                .map_err(|e| err("阅读会话记录", e))?;
            let note: Value = serde_json::from_str(&note_data)
                .map_err(|e| err("阅读笔记记录", e))?;
            if text(args, "paperId").is_empty()
                || text(args, "paperId") == text(&session, "paperId")
            {
                session["turnCount"] = json!(turn_count);
                session["lastPage"] = session["readerState"]["page"]
                    .as_u64().filter(|page| *page > 0).map_or(Value::Null, |page| json!(page));
                session["humanPreview"] = json!(text(&note, "humanContent")
                    .split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect::<String>());
                items.push(session);
            }
        }
        Ok(json!({"items":items}))
    }

    fn reading_get(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args, "sessionId")?;
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let session = session_row(&db, session_id)?;
        let attempts = rows(
            &db,
            "SELECT data FROM reading_attempts WHERE session_id=?1 ORDER BY rowid",
            session_id,
        )?;
        let note = notes::view(&db, session_id)?;
        Ok(
            json!({"session":session,"messages":messages(&db,session_id)?,"attempts":attempts,"note":note,"noteDeleted":crate::local_lifecycle::deleted(&db,"note",text(&session,"noteId"))?}),
        )
    }

    fn reading_save(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args, "sessionId")?;
        record_size(args)?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("阅读会话保存锁", e))?;
        let mut session = session_row(&tx, session_id)?;
        if let Some(expected) = args["expectedRevision"].as_u64() {
            if session["revision"].as_u64() != Some(expected) {
                return Err(
                    "阅读会话：其他窗口已更新该会话，请重新加载；输入草稿仍在当前窗口。".into(),
                );
            }
        }
        for key in [
            "draft",
            "providerThreadId",
            "providerConversation",
            "scope",
            "readerState",
            "layout",
            "title",
            "historyReplayRequired",
        ] {
            if let Some(value) = args.get(key) {
                session[key] = value.clone();
            }
        }
        if let Some(value) = args.get("cwd") { session["cwd"] = crate::agent_identity::working_directory(value)?; }
        if !session["draft"].is_string() || !session["providerThreadId"].is_string() {
            return Err("阅读会话：草稿和提供方会话标识必须是文本。".into());
        }
        if !session["historyReplayRequired"].is_boolean() {
            return Err("阅读会话：历史窗口续接状态必须为布尔值。".into());
        }
        store_session(&tx, &mut session)?;
        tx.commit().map_err(|e| err("阅读会话保存提交", e))?;
        Ok(json!({"session":session}))
    }

    fn reading_draft_conflict(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args, "sessionId")?;
        let conflict_id = required_id(args, "id")?;
        let expected = expected_revision(args)?;
        record_size(args)?;
        let baseline = draft_fields(&args["baseline"], "基线")?;
        let local = draft_fields(&args["local"], "本地副本")?;
        let remote = draft_fields(&args["remote"], "远端副本")?;
        if !same_draft_keys(&baseline, &local) || !same_draft_keys(&local, &remote) {
            return Err("阅读草稿：基线、本地和远端副本必须包含同一组字段。".into());
        }
        let mut fields = Vec::new();
        for value in args["fields"]
            .as_array()
            .filter(|fields| !fields.is_empty())
            .ok_or("阅读草稿：fields 必须是非空冲突字段数组。")?
        {
            let field = value.as_str().ok_or("阅读草稿：冲突字段必须是文本。")?;
            if !DRAFT_FIELDS.contains(&field) || local.get(field).is_none() {
                return Err(format!("阅读草稿：冲突字段 {field} 不属于本次字段包。"));
            }
            if fields.iter().any(|existing| existing == field) {
                return Err("阅读草稿：冲突字段不能重复。".into());
            }
            fields.push(field.to_string());
        }
        fields.sort();
        let payload = json!({"baseline":baseline,"local":local,"remote":remote,"fields":fields});
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("阅读草稿冲突保存锁", error))?;
        if !has_reading_note(&tx, session_id)? {
            return Err("阅读草稿：该标识没有阅读会话笔记绑定，未修改提供方记录。".into());
        }
        let mut session = session_row(&tx, session_id)?;
        let mut conflicts = draft_conflicts(&session)?;
        if let Some(existing) = conflicts
            .iter()
            .find(|conflict| text(conflict, "id") == conflict_id)
        {
            if ["baseline", "local", "remote", "fields"]
                .iter()
                .any(|key| existing[key] != payload[key])
            {
                return Err("阅读草稿：该冲突 id 已用于不同内容，未覆盖双方副本。".into());
            }
            return Ok(
                json!({"session":session,"conflict":existing,"saved":true,"reused":true,"localSaved":true}),
            );
        }
        check_revision(&session, expected)?;
        check_remote_fields(&session, &remote)?;
        let recorded_revision = expected
            .checked_add(1)
            .ok_or("阅读草稿：会话修订已溢出。")?;
        let mut conflict = payload;
        conflict["id"] = json!(conflict_id);
        conflict["status"] = json!("pending");
        conflict["remoteRevision"] = json!(expected);
        conflict["recordedRevision"] = json!(recorded_revision);
        conflict["createdAt"] = json!(now());
        conflicts.push(conflict.clone());
        session["draftConflicts"] = json!(conflicts);
        store_session(&tx, &mut session)?;
        tx.commit()
            .map_err(|error| err("阅读草稿冲突保存提交", error))?;
        Ok(
            json!({"session":session,"conflict":conflict,"saved":true,"reused":false,"localSaved":true}),
        )
    }

    fn reading_draft_resolve(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args, "sessionId")?;
        let conflict_id = required_id(args, "conflictId")?;
        let operation_id = required_id(args, "operationId")?;
        let expected = expected_revision(args)?;
        record_size(args)?;
        let choice = text(args, "resolution");
        if !matches!(choice, "local" | "incoming" | "merge") {
            return Err("阅读草稿：resolution 必须为 local、incoming 或 merge。".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("阅读草稿处理锁", error))?;
        if !has_reading_note(&tx, session_id)? {
            return Err("阅读草稿：该标识没有阅读会话笔记绑定，未修改提供方记录。".into());
        }
        let mut session = session_row(&tx, session_id)?;
        let mut conflicts = draft_conflicts(&session)?;
        if conflicts.iter().any(|conflict| {
            text(&conflict["resolution"], "operationId") == operation_id
                && text(conflict, "id") != conflict_id
        }) {
            return Err("阅读草稿：该 operationId 已用于另一条冲突，未覆盖原处理。".into());
        }
        let index = conflicts
            .iter()
            .position(|conflict| text(conflict, "id") == conflict_id)
            .ok_or("阅读草稿：没有找到要处理的冲突。")?;
        let mut conflict = conflicts[index].clone();
        let local = draft_fields(&conflict["local"], "已保存的本地副本")?;
        let remote = draft_fields(&conflict["remote"], "已保存的远端副本")?;
        let selected = match choice {
            "local" => local.clone(),
            "incoming" => remote.clone(),
            _ => draft_fields(&args["fields"], "合并结果")?,
        };
        if !same_draft_keys(&local, &remote) || !same_draft_keys(&local, &selected) {
            return Err("阅读草稿：处理结果必须明确包含原字段包的全部字段。".into());
        }
        if choice != "merge" {
            if let Some(fields) = args.get("fields") {
                if draft_fields(fields, "处理结果")? != selected {
                    return Err(
                        "阅读草稿：local 或 incoming 不允许改写对应副本；编辑结果请使用 merge。"
                            .into(),
                    );
                }
            }
        }
        // An acknowledgement may arrive after later edits. Replay the saved operation, never its write.
        if text(&conflict["resolution"], "operationId") == operation_id {
            if text(&conflict["resolution"], "resolution") != choice
                || conflict["resolution"]["fields"] != selected
            {
                return Err("阅读草稿：该 operationId 已用于不同处理内容，未覆盖原处理。".into());
            }
            return Ok(
                json!({"session":session,"resolution":conflict["resolution"],"conflict":conflict,"resolved":true,"reused":true,"localSaved":true}),
            );
        }
        if text(&conflict, "status") != "pending" {
            return Err("阅读草稿：该冲突已经处理，迟到操作未覆盖当前输入。".into());
        }
        check_revision(&session, expected)?;
        check_remote_fields(&session, &remote)?;
        let revision = expected
            .checked_add(1)
            .ok_or("阅读草稿：会话修订已溢出。")?;
        let resolution = json!({"operationId":operation_id,"conflictId":conflict_id,"resolution":choice,"fields":selected,"expectedRevision":expected,"revision":revision,"completedAt":now()});
        for (key, value) in selected.as_object().ok_or("阅读草稿：处理字段格式无效。")?
        {
            session[key] = value.clone();
        }
        conflict["status"] = json!("resolved");
        conflict["resolution"] = resolution.clone();
        conflicts[index] = conflict.clone();
        session["draftConflicts"] = json!(conflicts);
        store_session(&tx, &mut session)?;
        tx.commit()
            .map_err(|error| err("阅读草稿处理提交", error))?;
        Ok(
            json!({"session":session,"conflict":conflict,"resolution":resolution,"resolved":true,"reused":false,"localSaved":true}),
        )
    }

    fn reading_begin(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args, "sessionId")?;
        let attempt_id = required_id(args, "attemptId")?;
        record_size(args)?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("阅读提问保存锁", e))?;
        let mut session = session_row(&tx, session_id)?;
        if crate::local_lifecycle::deleted(&tx,"note",text(&session,"noteId"))? { return Err("这条会话的笔记已移入回收站，请先恢复笔记或新建会话后继续提问。".into()); }
        if let Some(attempt) = attempt_row(&tx, attempt_id)? {
            if text(&attempt, "sessionId") != session_id
                || text(&attempt, "beginPayloadHash") != hash(args.to_string().as_bytes())
            {
                return Err("阅读会话：该生成标识已用于另一条请求，未覆盖历史。".into());
            }
            return Ok(
                json!({"session":session,"messages":messages(&tx,session_id)?,"assistantMessageId":attempt["messageId"],"attempt":attempt,"reused":true}),
            );
        }
        if args.get("expectedRevision").is_some() {
            check_revision(&session, expected_revision(args)?)?;
        }
        for key in ["scope", "readerState"] {
            if let Some(value) = args.get(key) {
                check_draft_value(key, value)?;
                session[key] = value.clone();
            }
        }
        let active: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM reading_attempts WHERE session_id=?1 AND status IN ('draft','generating'))",[session_id],|r|r.get(0)).map_err(|e|err("会话生成状态",e))?;
        if active {
            return Err("阅读会话：当前问题仍在生成，请先停止或恢复中断状态后再继续。".into());
        }
        let sources = args.get("sources").cloned().unwrap_or(json!([]));
        ensure_current_sources(&sources)?;
        continuation::check_request(&session, &sources)?;
        let context = args.get("context").cloned().unwrap_or(json!({}));
        if !context.is_object() {
            return Err("阅读会话：请求证据必须是结构化对象。".into());
        }
        let retry = text(args, "retryMessageId");
        let (mut assistant, question) = if !retry.is_empty() {
            let assistant = message_row(&tx, required_id(args, "retryMessageId")?)?
                .ok_or("阅读会话：未找到要重试的回答")?;
            if text(&assistant, "sessionId") != session_id
                || text(&assistant, "role") != "assistant"
            {
                return Err("阅读会话：重试对象不属于当前会话的回答。".into());
            }
            let user = message_row(&tx, text(&assistant, "parentMessageId"))?
                .ok_or("阅读会话：重试的原始问题不存在")?;
            let question = text(&user, "text").to_string();
            if !text(args, "question").is_empty() && text(args, "question") != question {
                return Err("阅读会话：重试需要保留原问题；修改问题请作为新一轮提问。".into());
            }
            if let Some(mut previous) = attempt_row(&tx, text(&assistant, "currentAttemptId"))? {
                previous["supersededBy"] = json!(attempt_id);
                store_attempt(&tx, &mut previous)?;
            }
            (assistant, question)
        } else {
            let question = text(args, "question").to_string();
            if question.trim().is_empty() || question.len() > 128 * 1024 {
                return Err("阅读会话：问题为空或超过 128KB。".into());
            }
            let user_id = if text(args, "messageId").is_empty() {
                id("message")
            } else {
                required_id(args, "messageId")?.to_string()
            };
            let assistant_id = if text(args, "assistantMessageId").is_empty() {
                id("message")
            } else {
                required_id(args, "assistantMessageId")?.to_string()
            };
            if user_id == assistant_id
                || message_row(&tx, &user_id)?.is_some()
                || message_row(&tx, &assistant_id)?.is_some()
            {
                return Err("阅读会话：消息标识已存在，未覆盖原消息。".into());
            }
            let ordinal: i64 = tx
                .query_row(
                    "SELECT COALESCE(MAX(ordinal),-1)+1 FROM reading_messages WHERE session_id=?1",
                    [session_id],
                    |r| r.get(0),
                )
                .map_err(|e| err("阅读消息顺序", e))?;
            let user = json!({"id":user_id,"sessionId":session_id,"role":"user","ordinal":ordinal,"text":question,"status":"completed","context":context,"contextRecord":args.get("contextRecord").cloned().unwrap_or(Value::Null),"sources":sources,"uiOperationId":text(args,"requestId"),"createdAt":now()});
            store_message(&tx, &user)?;
            (
                json!({"id":assistant_id,"sessionId":session_id,"role":"assistant","ordinal":ordinal+1,"parentMessageId":user_id,"text":"","status":"generating","createdAt":now()}),
                question,
            )
        };
        assistant["currentAttemptId"] = json!(attempt_id);
        assistant["uiOperationId"] = json!(if text(args, "requestId").is_empty() {
            attempt_id
        } else {
            text(args, "requestId")
        });
        store_message(&tx, &assistant)?;
        let request_prompt = args
            .get("requestPrompt")
            .or_else(|| args.get("requestText"))
            .cloned()
            .unwrap_or(json!(question));
        if !request_prompt.is_string() {
            return Err("阅读会话：实际请求原文必须是文本".into());
        }
        let owner_pid = std::process::id();
        let owner_started_at = process_owner(owner_pid).started_at;
        let mut attempt = json!({"id":attempt_id,"sessionId":session_id,"messageId":assistant["id"],"userMessageId":assistant["parentMessageId"],"requestId":text(args,"requestId"),"uiOperationId":assistant["uiOperationId"],"question":question,"requestPrompt":request_prompt,"requestText":request_prompt,"beginPayloadHash":hash(args.to_string().as_bytes()),"context":context,"contextRecord":args.get("contextRecord").cloned().unwrap_or(Value::Null),"sources":sources,"scope":session["scope"],"readerState":session["readerState"],"generation":generation_audit(&Value::Null,&args["generation"]),"status":"generating","sequence":0,"revision":0,"text":"","ownerPid":owner_pid,"ownerProcessStartedAt":owner_started_at,"ownerId":text(args,"ownerId"),"startedAt":now(),"updatedAt":now(),"retryOf":if retry.is_empty(){Value::Null}else{json!(retry)}});
        store_attempt(&tx, &mut attempt)?;
        merge_sources(&mut session, &sources);
        if text(&session, "draft") == question {
            session["draft"] = json!("");
        }
        if session["continuationActive"]["status"] == "prepared" {
            let mut transition = session["continuationActive"].clone();
            transition["requestedAttemptId"] = json!(attempt_id);
            if let Some(switches) = session["continuationSwitches"].as_array_mut() {
                if let Some(saved) = switches.iter_mut().find(|saved| saved["operationId"] == transition["operationId"]) {
                    *saved = transition.clone();
                }
            }
            session["continuationActive"] = transition;
        }
        store_session(&tx, &mut session)?;
        notes::refresh(&tx, &session, true)?;
        let result = json!({"session":session,"messages":messages(&tx,session_id)?,"assistantMessageId":assistant["id"],"attempt":attempt,"reused":false});
        tx.commit().map_err(|e| err("阅读提问保存提交", e))?;
        drop(db);
        let _ = self.project_note(text(&session, "noteId"));
        Ok(result)
    }

    fn reading_event(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args, "sessionId")?;
        let attempt_id = required_id(args, "attemptId")?;
        let sequence = args["sequence"]
            .as_i64()
            .filter(|v| *v > 0)
            .ok_or("阅读会话：事件 sequence 必须为正整数")?;
        record_size(args)?;
        let event_id = text(args, "eventId");
        if event_id.len() > 256 || event_id.chars().any(char::is_control) {
            return Err("阅读会话：事件标识无效".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("流式保存锁", e))?;
        let mut session = session_row(&tx, session_id)?;
        let mut attempt = attempt_row(&tx, attempt_id)?.ok_or("阅读会话：该生成尝试不存在")?;
        if text(&attempt, "sessionId") != session_id {
            return Err("阅读会话：该事件不属于当前会话".into());
        }
        let assistant =
            message_row(&tx, text(&attempt, "messageId"))?.ok_or("阅读会话：回答消息不存在")?;
        if terminal(text(&attempt, "status")) || text(&assistant, "currentAttemptId") != attempt_id
        {
            return Ok(
                json!({"applied":false,"reason":"terminal-or-superseded","attempt":attempt}),
            );
        }
        if sequence <= attempt["sequence"].as_i64().unwrap_or(0) {
            return Ok(json!({"applied":false,"reason":"stale-sequence","attempt":attempt}));
        }
        if !event_id.is_empty() {
            let inserted = tx
                .execute(
                    "INSERT OR IGNORE INTO reading_events(attempt_id,event_id) VALUES(?1,?2)",
                    params![attempt_id, event_id],
                )
                .map_err(|e| err("流式事件去重", e))?;
            if inserted == 0 {
                return Ok(json!({"applied":false,"reason":"duplicate-event","attempt":attempt}));
            }
        }
        let status = if text(args, "status").is_empty() {
            "generating"
        } else {
            text(args, "status")
        };
        if !valid_status(status) {
            return Err("阅读会话：生成状态无效".into());
        }
        if status == "draft" && text(&attempt, "status") == "generating" {
            return Err("阅读会话：已经开始的生成不能回退为草稿。".into());
        }
        if let Some(record) = args.get("contextRecord") {
            reading_context_binding(&attempt, record)?;
        }
        let stream_activity = args.get("streamActivity").map(|value| {
            let activity = activity::stream_activity(value, &attempt)?;
            reading_budget_binding(&tx, &session, &attempt, &activity)?;
            Ok::<Value, String>(activity)
        }).transpose()?;
        if let Some(value) = args.get("text") {
            if !value.is_string() {
                return Err("阅读会话：回答内容必须是累计文本".into());
            }
            attempt["text"] = value.clone();
        }
        attempt["sequence"] = json!(sequence);
        attempt["status"] = json!(status);
        if status == "completed" && text(&attempt, "text").trim().is_empty() {
            attempt["status"] = json!("failed");
            attempt["error"] =
                json!("模型结束时没有返回回答内容，问题和请求资料已保留。请重新提问或重试。");
        }
        if let Some(error) = args.get("error") {
            attempt["error"] = error.clone();
        }
        if let Some(generation) = args.get("generation") {
            attempt["generation"] = generation_audit(&attempt["generation"], generation);
        }
        if let Some(record) = args.get("contextRecord") {
            attempt["contextRecord"] = record.clone();
        }
        if let Some(mut activity) = stream_activity {
            if terminal(text(&attempt, "status")) { activity["status"] = attempt["status"].clone(); }
            attempt["streamActivity"] = activity;
        }
        for key in [
            "providerThreadId",
            "providerTurnId",
            "requestReceipt",
            "sourceChange",
        ] {
            if let Some(value) = args.get(key) {
                attempt[key] = value.clone();
            }
        }
        if terminal(status) {
            attempt["endedAt"] = json!(now());
        }
        store_attempt(&tx, &mut attempt)?;
        store_session(&tx, &mut session)?;
        let note_changed = notes::refresh(&tx, &session, terminal(status))?;
        let note = notes::view(&tx, session_id)?;
        tx.commit().map_err(|e| err("流式保存提交", e))?;
        drop(db);
        let projection = if note_changed {
            self.project_note(text(&session, "noteId")).unwrap_or_else(
                |error| json!({"status":"failed","localSaved":true,"message":error}),
            )
        } else {
            Value::Null
        };
        Ok(
            json!({"applied":true,"attempt":attempt,"session":session,"note":note,"projection":projection,"localSaved":true}),
        )
    }

    fn reading_cancel(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args, "sessionId")?;
        let attempt_id = required_id(args, "attemptId")?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("阅读停止保存锁", e))?;
        let mut attempt = attempt_row(&tx, attempt_id)?.ok_or("阅读会话：没有找到要停止的尝试")?;
        if text(&attempt, "sessionId") != session_id {
            return Err("阅读会话：停止请求不属于当前会话".into());
        }
        if terminal(text(&attempt, "status")) {
            return Ok(json!({"applied":false,"attempt":attempt,"localSaved":true}));
        }
        attempt["sequence"] = json!(attempt["sequence"].as_i64().unwrap_or(0) + 1);
        attempt["status"] = json!("cancelled");
        attempt["endedAt"] = json!(now());
        attempt["error"] = json!(if text(args, "reason").is_empty() {
            "用户停止生成，已有内容已保存。"
        } else {
            text(args, "reason")
        });
        store_attempt(&tx, &mut attempt)?;
        let mut session = session_row(&tx, session_id)?;
        store_session(&tx, &mut session)?;
        notes::refresh(&tx, &session, true)?;
        let note = notes::view(&tx, session_id)?;
        tx.commit().map_err(|e| err("阅读停止保存提交", e))?;
        drop(db);
        let projection = self
            .project_note(text(&session, "noteId"))
            .unwrap_or_else(|error| json!({"status":"failed","localSaved":true,"message":error}));
        Ok(
            json!({"applied":true,"attempt":attempt,"session":session,"note":note,"projection":projection,"localSaved":true}),
        )
    }

    fn reading_receipt(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args, "sessionId")?;
        let attempt_id = required_id(args, "attemptId")?;
        record_size(args)?;
        if !args["receipt"].is_object() {
            return Err("阅读会话：请求回执必须是结构化对象。".into());
        }
        let receipt = public_receipt(&args["receipt"]);
        let payload_hash = hash(json!({"receipt":receipt,"generation":args["generation"],"contextRecord":args["contextRecord"]}).to_string().as_bytes());
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("阅读请求回执锁", e))?;
        let mut session = session_row(&tx, session_id)?;
        let mut attempt =
            attempt_row(&tx, attempt_id)?.ok_or("阅读会话：请求回执的生成尝试不存在")?;
        if text(&attempt, "sessionId") != session_id {
            return Err("阅读会话：请求回执不属于当前会话。".into());
        }
        if !text(&receipt, "uiOperationId").is_empty()
            && text(&receipt, "uiOperationId") != text(&attempt, "uiOperationId")
        {
            return Err("阅读会话：请求回执的操作标识不匹配，未归档到其他问题。".into());
        }
        let assistant = message_row(&tx, text(&attempt, "messageId"))?
            .ok_or("阅读会话：请求回执的逻辑消息不存在")?;
        let current = text(&assistant, "currentAttemptId") == attempt_id;
        let mut history = attempt["receiptHistory"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if history
            .iter()
            .any(|record| text(record, "payloadHash") == payload_hash)
        {
            return Ok(
                json!({"applied":false,"reason":"duplicate-receipt","attempt":attempt,"currentAttempt":current,"localSaved":true}),
            );
        }
        let generation = args
            .get("generation")
            .unwrap_or(&args["receipt"]["generation"]);
        let (audit, conflicts) = receipt_generation(&attempt["generation"], generation);
        attempt["generation"] = audit;
        if !conflicts.is_empty() {
            let mut all = attempt["generationConflicts"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for conflict in conflicts {
                if !all.contains(&conflict) {
                    all.push(conflict);
                }
            }
            attempt["generationConflicts"] = json!(all);
        }
        if let Some(record) = args.get("contextRecord") {
            if !record.is_object() {
                return Err("阅读会话：送出资料记录必须是结构化对象。".into());
            }
            let mut combined = attempt["contextRecord"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            for (key, value) in record.as_object().unwrap() {
                if key == "context"
                    && combined
                        .get(key)
                        .is_some_and(|old| old.is_object() && old != value)
                {
                    attempt["receiptContextConflict"] =
                        json!({"baseline":combined[key],"incoming":value});
                } else {
                    combined.insert(key.clone(), value.clone());
                }
            }
            attempt["contextRecord"] = json!(combined);
        }
        let provider_thread = text(&receipt, "threadId");
        let provider_thread = if !provider_thread.is_empty() {
            provider_thread
        } else if !text(&receipt, "sessionId").is_empty() {
            text(&receipt, "sessionId")
        } else {
            text(&receipt["thread"], "id")
        };
        if !provider_thread.is_empty() {
            attempt["providerThreadId"] = json!(provider_thread);
            if current && session["continuationActive"]["status"] == "prepared"
                && session["continuationActive"]["requestedAttemptId"] == attempt_id {
                if session["continuationActive"]["previousThreadId"] == provider_thread {
                    return Err("续接请求返回旧原生线程身份，未记录为新线程；原讨论保留。".into());
                }
                let mut transition=session["continuationActive"].clone();
                transition["status"]=json!("confirmed");
                transition["newThreadId"]=json!(provider_thread);
                transition["newAttemptId"]=json!(attempt_id);
                transition["newConversation"]=receipt["conversation"].clone();
                if let Some(switches)=session["continuationSwitches"].as_array_mut() {
                    if let Some(saved)=switches.iter_mut().find(|saved|saved["operationId"]==transition["operationId"]) {*saved=transition.clone();}
                }
                session["continuationActive"]=transition;
                store_session(&tx,&mut session)?;
            }
        }
        let provider_turn = if !text(&receipt, "turnId").is_empty() {
            text(&receipt, "turnId")
        } else {
            text(&receipt["turn"], "id")
        };
        if !provider_turn.is_empty() {
            attempt["providerTurnId"] = json!(provider_turn);
        }
        if !receipt["providerRequestId"].is_null() {
            attempt["providerRequestId"] = receipt["providerRequestId"].clone();
        }
        attempt["requestReceipt"] = receipt.clone();
        history.push(json!({"payloadHash":payload_hash,"receipt":receipt,"receivedAt":now()}));
        attempt["receiptHistory"] = json!(history);
        store_attempt(&tx, &mut attempt)?;
        // Only this message's current attempt may refresh the protected managed blocks.
        let note_changed = current && notes::refresh(&tx, &session, true)?;
        let note = if current {
            notes::view(&tx, session_id)?
        } else {
            Value::Null
        };
        tx.commit().map_err(|e| err("阅读请求回执提交", e))?;
        drop(db);
        let projection = if note_changed {
            self.project_note(text(&session, "noteId")).unwrap_or_else(
                |error| json!({"status":"failed","localSaved":true,"message":error}),
            )
        } else {
            Value::Null
        };
        Ok(
            json!({"applied":true,"attempt":attempt,"session":session,"currentAttempt":current,"note":note,"projection":projection,"localSaved":true}),
        )
    }

    pub(crate) fn reading_recover(&self, args: &Value) -> CoreResult<Value> {
        if !text(args, "sessionId").is_empty() {
            required_id(args, "sessionId")?;
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("阅读恢复锁", e))?;
        let candidates = rows(&tx,"SELECT data FROM reading_attempts WHERE status IN ('draft','generating') AND (?1='' OR session_id=?1)",text(args,"sessionId"))?;
        let mut recovered = Vec::new();
        let mut unknown_owners = Vec::new();
        let mut live_owners = Vec::new();
        let mut sessions = std::collections::BTreeSet::new();
        for mut attempt in candidates {
            let reason = match check_owner(&attempt) {
                OwnerCheck::Live => {
                    live_owners.push(attempt["id"].clone());
                    continue;
                }
                OwnerCheck::Unknown(reason) => {
                    unknown_owners.push(json!({"attemptId":attempt["id"],"ownerPid":attempt["ownerPid"],"verification":"unknown","reason":reason}));
                    continue;
                }
                OwnerCheck::Exited(reason) => reason,
            };
            attempt["status"] = json!("interrupted");
            attempt["error"] = json!(if reason == "process-id-reused" {
                "原会话所有者已经退出，进程编号现已被其他进程复用。问题、资料和已有回答已保留；请自行继续或重试。"
            } else {
                "上次运行在确认结束前中断。问题、资料和已有回答已保留；请自行继续或重试。"
            });
            attempt["ownerRecoveryReason"] = json!(reason);
            attempt["endedAt"] = json!(now());
            store_attempt(&tx, &mut attempt)?;
            sessions.insert(text(&attempt, "sessionId").to_string());
            recovered.push(attempt);
        }
        let mut note_ids = Vec::new();
        for session_id in sessions {
            let mut session = session_row(&tx, &session_id)?;
            store_session(&tx, &mut session)?;
            notes::refresh(&tx, &session, true)?;
            note_ids.push(text(&session, "noteId").to_string());
        }
        tx.commit().map_err(|e| err("阅读恢复提交", e))?;
        drop(db);
        for note_id in note_ids {
            let _ = self.project_note(&note_id);
        }
        Ok(
            json!({"items":recovered,"recovered":recovered.len(),"unknownOwners":unknown_owners,"liveOwners":live_owners,"inferenceRestarted":false}),
        )
    }
}

fn import_legacy(
    db: &Connection,
    session: &mut Value,
    legacy: &[Value],
    context: &Value,
) -> CoreResult<()> {
    let session_id = text(session, "id").to_string();
    session["legacyImported"] = json!(true);
    session["legacyContextCandidate"] = context.clone();
    let mut parent = String::new();
    for (ordinal, old) in legacy.iter().enumerate() {
        let role = text(old, "role");
        if !matches!(role, "user" | "assistant" | "system") {
            continue;
        }
        let message_id = format!(
            "message-{}",
            &hash(format!("{session_id}:legacy:{ordinal}").as_bytes())[..24]
        );
        let mut message = json!({"id":message_id,"sessionId":session_id,"role":role,"ordinal":ordinal,"text":text(old,"text"),"contextRecord":old["contextRecord"],"context":old.get("context").cloned().unwrap_or(old["contextRecord"]["context"].clone()),"legacy":true,"legacyMessage":old,"createdAt":old["time"]});
        if role == "user" {
            parent = message_id.clone();
            message["status"] = json!("completed");
        }
        if role == "assistant" {
            let attempt_id = format!(
                "attempt-{}",
                &hash(format!("{session_id}:legacy-attempt:{ordinal}").as_bytes())[..24]
            );
            let status = if terminal(text(old, "status")) {
                text(old, "status")
            } else {
                "interrupted"
            };
            let user = message_row(db, &parent)?.unwrap_or(Value::Null);
            let record = old
                .get("contextRecord")
                .cloned()
                .unwrap_or(user["contextRecord"].clone());
            message["contextRecord"] = record.clone();
            message["context"] = old
                .get("context")
                .cloned()
                .unwrap_or(record["context"].clone());
            message["parentMessageId"] = json!(parent);
            message["currentAttemptId"] = json!(attempt_id);
            store_message(db, &message)?;
            let mut attempt = json!({"id":attempt_id,"sessionId":session_id,"messageId":message_id,"userMessageId":parent,"question":user["text"],"text":text(old,"text"),"status":status,"sequence":0,"revision":0,"context":message["context"],"contextRecord":record,"sources":[],"generation":generation_audit(&Value::Null,&old["generation"]),"legacy":true,"evidenceStatus":"legacy-unverified","legacyMessage":old,"error":if terminal(text(old,"status")){Value::Null}else{json!("旧记录没有保存完成状态，内容已保留，状态待核验。")},"startedAt":old["time"],"endedAt":old["time"],"importedAt":now()});
            store_attempt(db, &mut attempt)?;
        } else {
            store_message(db, &message)?;
        }
    }
    Ok(())
}

struct ProcessOwner {
    alive: Option<bool>,
    started_at: Option<String>,
}

pub(crate) fn owner_snapshot() -> Value {
    let pid = std::process::id();
    json!({"ownerPid":pid,"ownerProcessStartedAt":process_owner(pid).started_at})
}

pub(crate) fn owner_alive(record: &Value) -> Option<bool> {
    match check_owner(record) {
        OwnerCheck::Live => Some(true),
        OwnerCheck::Exited(_) => Some(false),
        OwnerCheck::Unknown(_) => None,
    }
}
enum OwnerCheck {
    Live,
    Exited(&'static str),
    Unknown(&'static str),
}

fn check_owner(attempt: &Value) -> OwnerCheck {
    let Some(pid) = attempt["ownerPid"]
        .as_u64()
        .and_then(|p| u32::try_from(p).ok())
    else {
        return OwnerCheck::Unknown("owner-pid-unavailable");
    };
    let observed = process_owner(pid);
    if observed.alive == Some(false) {
        return OwnerCheck::Exited("process-exited");
    }
    if observed.alive.is_none() {
        return OwnerCheck::Unknown("process-query-unavailable");
    }
    let expected = text(attempt, "ownerProcessStartedAt");
    if expected
        .strip_prefix("windows-filetime:")
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .is_none()
    {
        return OwnerCheck::Unknown("process-start-marker-unavailable");
    }
    let Some(actual) = observed.started_at else {
        return OwnerCheck::Unknown("process-start-query-unavailable");
    };
    if actual == expected {
        OwnerCheck::Live
    } else {
        OwnerCheck::Exited("process-id-reused")
    }
}

#[cfg(windows)]
fn process_owner(pid: u32) -> ProcessOwner {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, FILETIME},
        System::Threading::{
            GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    };
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return ProcessOwner {
                alive: if GetLastError() == 87 {
                    Some(false)
                } else {
                    None
                },
                started_at: None,
            };
        }
        let mut code = 0;
        let exit_result = GetExitCodeProcess(process, &mut code);
        let mut created = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exited = created;
        let mut kernel = created;
        let mut user = created;
        let time_result =
            GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        CloseHandle(process);
        let birth = ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64;
        ProcessOwner {
            alive: if exit_result == 0 {
                None
            } else {
                Some(code == 259)
            },
            // A string keeps the 64-bit Windows creation value exact in JavaScript clients.
            started_at: if time_result != 0 && birth > 0 {
                Some(format!("windows-filetime:{birth}"))
            } else {
                None
            },
        }
    }
}

#[cfg(not(windows))]
fn process_owner(pid: u32) -> ProcessOwner {
    ProcessOwner {
        alive: Some(
            pid == std::process::id() || std::path::PathBuf::from(format!("/proc/{pid}")).exists(),
        ),
        started_at: None,
    }
}
