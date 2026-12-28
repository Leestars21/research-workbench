//! Generated blocks and human additions have separate revisions and a shared baseline.
use super::{messages, rows, session_row, store_session};
use crate::{err, hash, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

fn metadata(db: &Connection, session_id: &str) -> CoreResult<Option<Value>> {
    let value: Option<String> = db
        .query_row(
            "SELECT data FROM reading_notes WHERE session_id=?1",
            [session_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| err("会话笔记记录", e))?;
    value
        .map(|v| serde_json::from_str(&v).map_err(|e| err("会话笔记记录", e)))
        .transpose()
}

fn note_row(db: &Connection, note_id: &str) -> CoreResult<Option<Value>> {
    db.query_row("SELECT id,paper_id,title,content,updated_at FROM notes WHERE id=?1",[note_id],|r| {
        Ok(json!({"id":r.get::<_,String>(0)?,"paperId":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"content":r.get::<_,String>(3)?,"updatedAt":r.get::<_,String>(4)?}))
    }).optional().map_err(|e|err("会话笔记读取",e))
}

pub(crate) fn view(db: &Connection, session_id: &str) -> CoreResult<Value> {
    let Some(data) = metadata(db, session_id)? else {
        return Ok(Value::Null);
    };
    if crate::local_lifecycle::deleted(db,"note",text(&data,"noteId"))? { return Ok(Value::Null); }
    let mut note = note_row(db, text(&data, "noteId"))?.unwrap_or(Value::Null);
    if !note.is_object() {
        return Ok(note);
    }
    for key in [
        "sessionId",
        "revision",
        "humanContent",
        "blocks",
        "contentConflict",
        "manualDocument",
        "lastRefreshedAt",
    ] {
        note[key] = data[key].clone();
    }
    note["managedBlocks"] = data["blocks"].clone();
    // Only display fields enter the note view; full requests and sources stay in the journal.
    note["attempts"] = json!(rows(
        db,
        "SELECT json_object(
            'id',id,'messageId',message_id,'status',status,
            'text',json_extract(data,'$.text'),
            'generation',json_extract(data,'$.generation'),
            'error',json_extract(data,'$.error')
        ) FROM reading_attempts WHERE session_id=?1 ORDER BY rowid",
        session_id,
    )?);
    note["status"] = json!(if data["contentConflict"].is_object()
        || data["blocks"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|b| b["conflict"].is_object())
    {
        "conflict"
    } else {
        "saved"
    });
    let projection: Option<String> = db
        .query_row(
            "SELECT state FROM note_projections WHERE note_id=?1",
            [text(&note, "id")],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| err("会话笔记文件状态", e))?;
    note["projectionStatus"] = json!(projection);
    Ok(note)
}

fn status_label(status: &str) -> &'static str {
    match status {
        "completed" => "已完成",
        "failed" => "生成失败，部分内容",
        "cancelled" => "已取消，部分内容",
        "interrupted" => "已中断，部分内容",
        "superseded" => "已被替代",
        "draft" => "草稿",
        _ => "生成中，部分内容",
    }
}

pub(crate) fn block_content(message: &Value, question: &str) -> String {
    let answer = if text(message, "text").is_empty() {
        "尚未生成内容。"
    } else {
        text(message, "text")
    };
    let generation =
        serde_json::to_string_pretty(&message["generation"]).unwrap_or_else(|_| "null".into());
    let mut output=format!("**问题**\n\n{question}\n\n**回答（{}）**\n\n{answer}\n\n**生成配置与状态**\n\n```json\n{generation}\n```\n",status_label(text(message,"status")));
    if message["legacy"] == true {
        output.push_str("\n旧记录的来源与完成状态仅保留当时已知信息，未根据当前文件补造。\n");
    }
    if !message["error"].is_null() {
        output.push_str(&format!(
            "\n处理记录：{}\n",
            message["error"].as_str().unwrap_or("详见会话尝试记录")
        ));
    }
    output
}

fn without_old_evidence(content: &str) -> String {
    let Some(start) = content.find("\n\n**对应证据**\n") else { return content.to_string(); };
    let Some(end) = content[start..].find("\n\n**生成配置与状态**\n") else { return content.to_string(); };
    format!("{}{}", &content[..start], &content[start + end..])
}

fn initial(session: &Value) -> Value {
    json!({"sessionId":session["id"],"noteId":session["noteId"],"revision":0,"humanContent":"","blocks":[],"renderedContent":"","renderedHash":"","manualDocument":false})
}

fn render(session: &Value, data: &Value) -> String {
    let mut content = format!("# {} · 会话笔记\n\n", text(session, "title"));
    if !text(session, "paperId").is_empty() {
        content.push_str(&format!(
            "文献：[{}](rwb://paper/{})\n\n",
            text(session, "paperId"),
            text(session, "paperId")
        ));
    }
    for source in session["sources"].as_array().into_iter().flatten() {
        content.push_str(&format!(
            "- 附件 `{}` · 文献 `{}` · 库 `{}` · 内容版本 `{}` · 保存时状态 `{}`\n",
            text(source, "attachmentKey"),
            text(source, "paperId"),
            text(source, "libraryIdentity"),
            text(source, "contentSha256"),
            text(source, "contentStatus")
        ));
    }
    content.push_str("\n## 连续问答\n\n");
    for block in data["blocks"].as_array().into_iter().flatten() {
        content.push_str(&format!(
            "### 问答\n\n<!-- rwb:block:{} revision:{} -->\n{}\n<!-- /rwb:block -->\n\n",
            text(block, "id"),
            block["revision"],
            text(block, "content")
        ));
        if block["conflict"].is_object() {
            content.push_str(
                "这部分人工修改与新回答存在冲突，双方内容已保存，请在会话笔记中处理。\n\n",
            );
        }
    }
    content.push_str("## 用户补充\n\n");
    content.push_str(text(data, "humanContent"));
    content.push('\n');
    content
}

fn save(db: &Connection, session: &Value, data: &mut Value) -> CoreResult<bool> {
    let note_id = text(session, "noteId");
    if note_id.is_empty() { return Ok(false); }
    if crate::local_lifecycle::deleted(db,"note",note_id)? || crate::local_lifecycle::deleted(db,"session",text(session,"id"))? { return Ok(false); }
    let previous = note_row(db, note_id)?;
    let incoming = render(session, data);
    let old_content = previous.as_ref().map(|v| text(v, "content"));
    let independent = old_content.is_some_and(|v| {
        !text(data, "renderedHash").is_empty() && hash(v.as_bytes()) != text(data, "renderedHash")
    });
    let retained = data["manualDocument"] == true || independent;
    if retained {
        let local = old_content.unwrap_or_default();
        if local != incoming && text(data, "acceptedIncomingHash") != hash(incoming.as_bytes()) {
            data["contentConflict"] = json!({"base":data["renderedContent"],"local":local,"incoming":incoming,"noteId":note_id,"detectedAt":now()});
        }
    } else {
        data["contentConflict"] = Value::Null;
    }
    let next = if retained {
        old_content.unwrap_or_default().to_string()
    } else {
        incoming
    };
    let changed = old_content != Some(next.as_str());
    let updated = now();
    data["revision"] = json!(data["revision"].as_u64().unwrap_or(0) + 1);
    data["lastRefreshedAt"] = json!(updated);
    data["lastRefreshMs"] = json!(chrono::Utc::now().timestamp_millis());
    if !retained {
        data["renderedContent"] = json!(next);
        data["renderedHash"] = json!(hash(next.as_bytes()));
    }
    if changed || previous.is_none() {
        db.execute("INSERT INTO notes(id,paper_id,title,content,updated_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE SET content=excluded.content,updated_at=excluded.updated_at",
            params![note_id,text(session,"paperId"),format!("{} · 会话笔记",text(session,"title")),next,updated]).map_err(|e|err("会话笔记保存",e))?;
        crate::note_projection::queue(db, note_id, old_content, &next)?;
    }
    db.execute("INSERT INTO reading_notes(session_id,note_id,revision,data,updated_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(session_id) DO UPDATE SET revision=excluded.revision,data=excluded.data,updated_at=excluded.updated_at",
        params![text(session,"id"),note_id,data["revision"].as_i64().unwrap_or(1),data.to_string(),updated]).map_err(|e|err("会话笔记绑定",e))?;
    Ok(changed || previous.is_none())
}

pub(crate) fn refresh(db: &Connection, session: &Value, force: bool) -> CoreResult<bool> {
    if text(session,"noteId").is_empty() { return Ok(false); }
    if crate::local_lifecycle::deleted(db,"note",text(session,"noteId"))? || crate::local_lifecycle::deleted(db,"session",text(session,"id"))? { return Ok(false); }
    let mut data = metadata(db, text(session, "id"))?.unwrap_or_else(|| initial(session));
    let now_ms = chrono::Utc::now().timestamp_millis();
    if !force && now_ms - data["lastRefreshMs"].as_i64().unwrap_or(0) < 1500 {
        return Ok(false);
    }
    let messages = messages(db, text(session, "id"))?;
    let mut blocks = data["blocks"].as_array().cloned().unwrap_or_default();
    for message in messages.iter().filter(|m| text(m, "role") == "assistant") {
        let question = messages
            .iter()
            .find(|m| text(m, "id") == text(message, "parentMessageId"))
            .map(|m| text(m, "text"))
            .unwrap_or("旧记录未保存对应问题");
        let incoming = block_content(message, question);
        let block_id = format!("rwb-message-{}", text(message, "id"));
        if let Some(block) = blocks
            .iter_mut()
            .find(|b| text(b, "messageId") == text(message, "id"))
        {
            // A renderer change alone must not rewrite an already saved historical block.
            if without_old_evidence(text(block, "baseContent")) != incoming {
                if text(block, "content") != text(block, "baseContent") {
                    block["conflict"] = json!({"base":block["baseContent"],"local":block["content"],"incoming":incoming,"attemptId":message["attemptId"],"detectedAt":now()});
                } else {
                    block["content"] = json!(incoming);
                    block["baseContent"] = json!(incoming);
                    block["conflict"] = Value::Null;
                }
                block["revision"] = json!(block["revision"].as_u64().unwrap_or(0) + 1);
            }
            block["attemptId"] = message["attemptId"].clone();
            block["status"] = message["status"].clone();
        } else {
            blocks.push(json!({"id":block_id,"messageId":message["id"],"attemptId":message["attemptId"],"status":message["status"],"content":incoming,"baseContent":incoming,"revision":1,"conflict":null}));
        }
    }
    data["blocks"] = json!(blocks);
    save(db, session, &mut data)
}

impl Core {
    pub(super) fn reading_note_update(&self, args: &Value) -> CoreResult<Value> {
        let session_id = super::required_id(args, "sessionId")?;
        super::record_size(args)?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("会话笔记编辑锁", e))?;
        let mut session = session_row(&tx, session_id)?;
        if crate::local_lifecycle::deleted(&tx,"note",text(&session,"noteId"))? { return Err("会话笔记已移入回收站，请恢复后编辑；当前输入仍保留。".into()); }
        if let Some(expected) = args["expectedUpdatedAt"].as_str() {
            let current = note_row(&tx, text(&session, "noteId"))?
                .ok_or("会话笔记：笔记对象不存在")?;
            if text(&current, "updatedAt") != expected {
                return Err("会话笔记：其他窗口已更新此笔记正文，请重新加载后编辑；当前输入仍保留。".into());
            }
        }
        let mut data = metadata(&tx, session_id)?.ok_or("会话笔记：尚未建立绑定")?;
        if let Some(expected) = args["expectedRevision"].as_u64() {
            if data["revision"].as_u64() != Some(expected) {
                return Err("会话笔记：其他窗口或生成已更新此笔记，请重新加载后编辑。".into());
            }
        }
        if let Some(value) = args.get("humanContent") {
            if !value.is_string() {
                return Err("会话笔记：人工补充必须是文本".into());
            }
            data["humanContent"] = value.clone();
        }
        let resolution = text(args, "resolution");
        if !text(args, "blockId").is_empty() || !text(args, "messageId").is_empty() {
            let blocks = data["blocks"]
                .as_array_mut()
                .ok_or("会话笔记：管理块记录无效")?;
            let block = blocks
                .iter_mut()
                .find(|b| {
                    (!text(args, "blockId").is_empty() && text(b, "id") == text(args, "blockId"))
                        || (!text(args, "messageId").is_empty()
                            && text(b, "messageId") == text(args, "messageId"))
                })
                .ok_or("会话笔记：未找到该管理块")?;
            if resolution.is_empty() {
                let content = args["content"]
                    .as_str()
                    .ok_or("会话笔记：编辑管理块需要 content")?;
                block["content"] = json!(content);
            } else {
                let conflict = block["conflict"].clone();
                if !conflict.is_object() {
                    return Err("会话笔记：该管理块没有待处理冲突".into());
                }
                block["content"] = match resolution {
                    "local" => conflict["local"].clone(),
                    "incoming" | "generated" | "remote" => conflict["incoming"].clone(),
                    "merge" => json!(args["content"]
                        .as_str()
                        .ok_or("会话笔记：人工合并需要 content")?),
                    _ => return Err("会话笔记：冲突处理方式无效".into()),
                };
                block["baseContent"] = conflict["incoming"].clone();
                block["resolvedConflict"] = conflict;
                block["conflict"] = Value::Null;
            }
            block["revision"] = json!(block["revision"].as_u64().unwrap_or(0) + 1);
        } else if !resolution.is_empty() {
            let conflict = data["contentConflict"].clone();
            if !conflict.is_object() {
                return Err("会话笔记：当前没有整篇笔记冲突".into());
            }
            let content = match resolution {
                "local" => {
                    data["manualDocument"] = json!(true);
                    conflict["local"].clone()
                }
                "incoming" | "generated" | "remote" => {
                    data["manualDocument"] = json!(false);
                    conflict["incoming"].clone()
                }
                "merge" => {
                    data["manualDocument"] = json!(true);
                    json!(args["content"]
                        .as_str()
                        .ok_or("会话笔记：人工合并需要 content")?)
                }
                _ => return Err("会话笔记：冲突处理方式无效".into()),
            };
            let previous =
                note_row(&tx, text(&session, "noteId"))?.ok_or("会话笔记：笔记对象不存在")?;
            tx.execute(
                "UPDATE notes SET content=?1,updated_at=?2 WHERE id=?3",
                params![
                    content.as_str().unwrap_or_default(),
                    now(),
                    text(&session, "noteId")
                ],
            )
            .map_err(|e| err("会话笔记冲突处理", e))?;
            crate::note_projection::queue(
                &tx,
                text(&session, "noteId"),
                Some(text(&previous, "content")),
                content.as_str().unwrap_or_default(),
            )?;
            data["resolvedContentConflict"] = conflict.clone();
            data["contentConflict"] = Value::Null;
            data["renderedContent"] = content.clone();
            data["renderedHash"] = json!(hash(content.as_str().unwrap_or_default().as_bytes()));
            data["acceptedIncomingHash"] = json!(hash(
                conflict["incoming"].as_str().unwrap_or_default().as_bytes()
            ));
        }
        save(&tx, &session, &mut data)?;
        session["noteRevision"] = data["revision"].clone();
        store_session(&tx, &mut session)?;
        let note = view(&tx, session_id)?;
        tx.commit().map_err(|e| err("会话笔记编辑提交", e))?;
        drop(db);
        let projection = self
            .project_note(text(&session, "noteId"))
            .unwrap_or_else(|error| json!({"status":"failed","localSaved":true,"message":error}));
        Ok(json!({"note":note,"session":session,"localSaved":true,"projection":projection}))
    }
}
