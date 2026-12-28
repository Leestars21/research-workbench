//! Recoverable local deletion. Provider conversations and Zotero objects are never deleted.
use crate::{err, id, now, text, Core, CoreResult};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{fs, io::Write};
mod purge;
pub(crate) use purge::internal_setting;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS local_trash(id TEXT PRIMARY KEY,kind TEXT NOT NULL,object_id TEXT NOT NULL,data TEXT NOT NULL,deleted_at TEXT NOT NULL,restored_at TEXT);
CREATE UNIQUE INDEX IF NOT EXISTS local_trash_active ON local_trash(kind,object_id) WHERE restored_at IS NULL;
";

fn table_exists(db: &Connection) -> CoreResult<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='local_trash')",
        [],
        |row| row.get(0),
    )
    .map_err(|error| err("本地回收记录检查", error))
}

pub(crate) fn deleted(db: &Connection, kind: &str, object_id: &str) -> CoreResult<bool> {
    if purge::tombstone(db,kind,object_id)?.is_some() { return Ok(true); }
    if !table_exists(db)? {
        return Ok(false);
    }
    db.query_row("SELECT EXISTS(SELECT 1 FROM local_trash WHERE kind=?1 AND object_id=?2 AND restored_at IS NULL)", params![kind, object_id], |row| row.get(0))
        .map_err(|error| err("本地删除状态", error))
}

pub(crate) fn epoch(db: &Connection, kind: &str, object_id: &str) -> CoreResult<String> {
    if let Some(stone) = purge::tombstone(db,kind,object_id)? { return Ok(format!("{}:purged",text(&stone,"operationId"))); }
    if !table_exists(db)? {
        return Ok(String::new());
    }
    let latest: Option<(String,Option<String>)> = db.query_row("SELECT id,restored_at FROM local_trash WHERE kind=?1 AND object_id=?2 ORDER BY rowid DESC LIMIT 1",params![kind,object_id],|row|Ok((row.get(0)?,row.get(1)?))).optional().map_err(|error|err("本地记录生命周期",error))?;
    Ok(latest
        .map(|(id, restored)| {
            format!(
                "{id}:{}",
                if restored.is_some() {
                    "restored"
                } else {
                    "deleted"
                }
            )
        })
        .unwrap_or_default())
}

pub(crate) fn assert_session_writable(db: &Connection, session_id: &str) -> CoreResult<()> {
    if purge::tombstone(db,"session",session_id)?.is_some() { return Err("本地会话已永久删除，旧请求没有重新创建它；外部 Agent 会话保留。".into()); }
    if deleted(db, "session", session_id)? {
        return Err("本地会话已移入回收站，请恢复后再打开或保存；外部 Agent 会话保留。".into());
    }
    Ok(())
}

pub(crate) fn assert_note_writable(
    db: &Connection,
    note_id: &str,
    expected_updated_at: &str,
) -> CoreResult<()> {
    if purge::tombstone(db,"note",note_id)?.is_some() { return Err("工作站笔记已永久删除，旧请求没有重新创建它；当前草稿仍保留。".into()); }
    if deleted(db, "note", note_id)? {
        return Err("这条工作站笔记已移入回收站，请恢复后再保存；当前草稿仍保留。".into());
    }
    if table_exists(db)? && expected_updated_at.is_empty() {
        let restored: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM local_trash WHERE kind='note' AND object_id=?1 AND restored_at IS NOT NULL)", [note_id], |row| row.get(0)).map_err(|error| err("笔记恢复版本", error))?;
        if restored {
            return Err("笔记曾被删除并恢复，请重新读取当前版本后保存；旧请求没有覆盖它。".into());
        }
    }
    Ok(())
}

fn required_id<'a>(args: &'a Value, key: &str) -> CoreResult<&'a str> {
    let value = text(args, key);
    if crate::reading::valid_id(value) {
        Ok(value)
    } else {
        Err(format!("本地记录：{key} 标识无效"))
    }
}

fn optional_note_row(db: &Connection, note_id: &str) -> CoreResult<Option<Value>> {
    db.query_row("SELECT id,paper_id,title,content,updated_at FROM notes WHERE id=?1", [note_id], |row| Ok(json!({"id":row.get::<_,String>(0)?,"paperId":row.get::<_,String>(1)?,"title":row.get::<_,String>(2)?,"content":row.get::<_,String>(3)?,"updatedAt":row.get::<_,String>(4)?})))
        .optional().map_err(|error| err("工作站笔记读取", error))
}

fn note_row(db: &Connection, note_id: &str) -> CoreResult<Value> {
    optional_note_row(db, note_id)?.ok_or_else(|| "没有找到这条工作站笔记。".into())
}

pub(crate) fn raw_session(db: &Connection, session_id: &str) -> CoreResult<Value> {
    let data: Option<String> = db
        .query_row(
            "SELECT data FROM agent_sessions WHERE id=?1",
            [session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| err("本地会话读取", error))?;
    serde_json::from_str(&data.ok_or("没有找到这条本地会话。")?)
        .map_err(|error| err("本地会话记录", error))
}

fn json_rows(db: &Connection, sql: &str, object_id: &str) -> CoreResult<Vec<Value>> {
    let mut statement = db
        .prepare(sql)
        .map_err(|error| err("本地记录归档", error))?;
    let rows = statement
        .query_map([object_id], |row| row.get::<_, String>(0))
        .map_err(|error| err("本地记录归档", error))?;
    rows.map(|row| {
        serde_json::from_str(&row.map_err(|error| err("本地记录归档", error))?)
            .map_err(|error| err("本地归档内容", error))
    })
    .collect()
}

fn active_record(db: &Connection, kind: &str, object_id: &str) -> CoreResult<Option<Value>> {
    let data: Option<String> = db
        .query_row(
            "SELECT data FROM local_trash WHERE kind=?1 AND object_id=?2 AND restored_at IS NULL",
            params![kind, object_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| err("本地回收记录", error))?;
    data.map(|data| serde_json::from_str(&data).map_err(|error| err("本地回收内容", error)))
        .transpose()
}

fn summary(record: &Value) -> Value {
    json!({"id":record["id"],"kind":record["kind"],"objectId":record["objectId"],"title":record["title"],"paperId":record["paperId"],"deletedAt":record["deletedAt"],"noteRetained":record["noteRetained"]})
}

pub(crate) fn save_record(
    db: &Connection,
    kind: &str,
    object_id: &str,
    title: &str,
    paper_id: &str,
    snapshot: Value,
) -> CoreResult<Value> {
    let record = json!({"id":id("trash"),"kind":kind,"objectId":object_id,"title":title,"paperId":paper_id,"deletedAt":now(),"snapshot":snapshot});
    db.execute(
        "INSERT INTO local_trash(id,kind,object_id,data,deleted_at) VALUES(?1,?2,?3,?4,?5)",
        params![
            text(&record, "id"),
            kind,
            object_id,
            record.to_string(),
            text(&record, "deletedAt")
        ],
    )
    .map_err(|error| err("保存本地回收记录", error))?;
    Ok(record)
}

fn ensure_session_idle(db: &Connection, session: &Value) -> CoreResult<()> {
    let running: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM reading_attempts WHERE session_id=?1 AND status IN ('draft','generating'))", [text(session,"id")], |row| row.get(0)).map_err(|error| err("会话运行状态", error))?;
    if running {
        return Err("这条会话仍在生成，请先停止或等待本次回答结束，再移入回收站。".into());
    }
    if session["draftConflicts"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|conflict| text(conflict, "status") == "pending")
    {
        return Err("会话还有未处理的输入草稿冲突，请先处理；双方草稿仍保留。".into());
    }
    Ok(())
}

fn bump_session(db: &Connection, session: &mut Value) -> CoreResult<()> {
    session["revision"] = json!(session["revision"].as_u64().unwrap_or(0) + 1);
    session["updatedAt"] = json!(now());
    db.execute(
        "UPDATE agent_sessions SET data=?1,updated_at=?2 WHERE id=?3",
        params![
            session.to_string(),
            text(session, "updatedAt"),
            text(session, "id")
        ],
    )
    .map_err(|error| err("本地会话版本", error))?;
    Ok(())
}

fn bump_note_binding(db: &Connection, note_id: &str, manual_document: bool) -> CoreResult<()> {
    let binding: Option<(String, String)> = db
        .query_row(
            "SELECT session_id,data FROM reading_notes WHERE note_id=?1",
            [note_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| err("笔记归属版本", error))?;
    if let Some((session_id, raw)) = binding {
        let mut data: Value =
            serde_json::from_str(&raw).map_err(|error| err("笔记归属记录", error))?;
        data["revision"] = json!(data["revision"].as_u64().unwrap_or(0) + 1);
        if manual_document {
            data["manualDocument"] = json!(true);
        }
        db.execute(
            "UPDATE reading_notes SET revision=?1,data=?2,updated_at=?3 WHERE session_id=?4",
            params![
                data["revision"].as_u64().unwrap_or(1),
                data.to_string(),
                now(),
                session_id
            ],
        )
        .map_err(|error| err("笔记归属版本", error))?;
    }
    Ok(())
}

fn note_snapshot(db: &Connection, note: &Value, file: Value) -> CoreResult<Value> {
    let note_id = text(note, "id");
    Ok(
        json!({"note":note,"projectionFile":file,"managedBindings":json_rows(db,"SELECT data FROM reading_notes WHERE note_id=?1",note_id)?,"projections":json_rows(db,"SELECT json_object('state',state,'projectedHash',projected_hash,'targetHash',target_hash,'data',json(data),'updatedAt',updated_at) FROM note_projections WHERE note_id=?1",note_id)?,"syncBindings":json_rows(db,"SELECT data FROM note_sync_bindings WHERE note_id=?1",note_id)?,"syncOperations":json_rows(db,"SELECT operations.data FROM note_sync_operations AS operations INNER JOIN note_sync_bindings AS bindings ON bindings.id=operations.binding_id WHERE bindings.note_id=?1",note_id)?}),
    )
}

fn trash_note(db: &Connection, note: &Value, file: Value) -> CoreResult<Value> {
    let note_id = text(note, "id");
    if let Some(record) = active_record(db, "note", note_id)? {
        return Ok(record);
    }
    let session_id: Option<String> = db
        .query_row(
            "SELECT session_id FROM reading_notes WHERE note_id=?1",
            [note_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| err("笔记所属会话", error))?;
    if let Some(session_id) = session_id {
        let mut session = raw_session(db, &session_id)?;
        ensure_session_idle(db, &session)?;
        bump_session(db, &mut session)?;
    }
    let record = save_record(
        db,
        "note",
        note_id,
        text(note, "title"),
        text(note, "paperId"),
        note_snapshot(db, note, file)?,
    )?;
    // Keep all relational rows and original Markdown bytes for recovery. The timestamp
    // invalidates any editor request made before deletion.
    db.execute(
        "UPDATE notes SET updated_at=?1 WHERE id=?2",
        params![
            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
            note_id
        ],
    )
    .map_err(|error| err("笔记删除版本", error))?;
    bump_note_binding(db, note_id, false)?;
    Ok(record)
}

fn restore_note(db: &Connection, record: &Value) -> CoreResult<String> {
    let note_id = text(record, "objectId");
    if purge::tombstone(db,"note",note_id)?.is_some() { return Err("笔记已永久删除，旧回收快照不能恢复它。".into()); }
    let old = &record["snapshot"]["note"];
    let current = optional_note_row(db, note_id)?.unwrap_or_else(|| old.clone());
    if !current.is_object() || text(&current, "id") != note_id {
        return Err("笔记回收内容与身份不一致，未恢复。".into());
    }
    db.execute("INSERT INTO notes(id,paper_id,title,content,updated_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE SET updated_at=excluded.updated_at",params![note_id,text(&current,"paperId"),text(&current,"title"),text(&current,"content"),chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos,true)]).map_err(|error| err("恢复工作站笔记", error))?;
    bump_note_binding(
        db,
        note_id,
        text(&current, "content") != text(old, "content"),
    )?;
    Ok(note_id.to_string())
}

impl Core {
    fn archived_projection_file(&self, note_id: &str) -> CoreResult<Value> {
        let path = self.paths.notes().join(format!("{note_id}.md"));
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Null),
            Err(error) => return Err(err("笔记文件归档", error)),
        };
        let mut linked = metadata.file_type().is_symlink();
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            linked |= metadata.file_attributes() & 0x400 != 0;
        }
        if linked || !metadata.is_file() {
            return Err("笔记文件不是普通文件，未读取链接或删除记录。".into());
        }
        let bytes = fs::read(&path).map_err(|error| err("笔记文件归档", error))?;
        Ok(
            json!({"bytesBase64":STANDARD.encode(&bytes),"sha256":crate::hash(&bytes),"bytes":bytes.len()}),
        )
    }

    fn restore_archived_file(&self, note_id: &str, file: &Value, expected_lifecycle: &str) -> CoreResult<()> {
        if file.is_null() {
            return Ok(());
        }
        let mut db = self.db.lock().map_err(|_|"SQLite锁失效")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("恢复笔记文件锁",error))?;
        if deleted(&tx,"note",note_id)? || epoch(&tx,"note",note_id)? != expected_lifecycle || optional_note_row(&tx,note_id)?.is_none() {
            return Err("笔记删除或恢复状态已变化，旧恢复请求没有重新创建文件。".into());
        }
        #[cfg(test)] purge::restore_file_test_phase();
        let path = self.paths.notes().join(format!("{note_id}.md"));
        crate::managed_files::reject_reparse(&path)?;
        // Existing files can contain edits made while the record was in the recycle bin.
        // Keep them; the normal projection checker reports any difference.
        match fs::symlink_metadata(&path) {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(err("恢复笔记文件检查", error)),
        }
        let bytes = STANDARD
            .decode(text(file, "bytesBase64"))
            .map_err(|error| err("笔记文件回收内容", error))?;
        if crate::hash(&bytes) != text(file, "sha256") {
            return Err("笔记文件回收内容校验失败，未覆盖文件；数据库笔记已恢复。".into());
        }
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| err("恢复笔记文件", error))?;
        output
            .write_all(&bytes)
            .and_then(|_| output.sync_all())
            .map_err(|error| err("恢复笔记文件", error))?;
        tx.commit().map_err(|error|err("恢复笔记文件提交",error))
    }

    pub(crate) fn local_lifecycle_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "notes.get" | "note.get" => self.local_note_get(args),
            "notes.delete" => self.local_note_delete(args),
            "reading.delete" => self.local_session_delete(args),
            "local.trash.list" => self.local_trash_list(args),
            "local.trash.restore" => self.local_trash_restore(args),
            "local.trash.purge.preview" => self.local_trash_purge_preview(args),
            "local.trash.purge" => self.local_trash_purge(args),
            "local.trash.purge.get" => self.local_trash_purge_get(args),
            "local.trash.purge.retry" => self.local_trash_purge_retry(args),
            _ => return None,
        })
    }

    fn local_note_get(&self, args: &Value) -> CoreResult<Value> {
        let note_id = required_id(args, "id")?;
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        if deleted(&db, "note", note_id)? {
            return Err("这条笔记已在回收站，可恢复后重新打开。".into());
        }
        let mut note = note_row(&db, note_id)?;
        let session_id: Option<String> = db
            .query_row(
                "SELECT session_id FROM reading_notes WHERE note_id=?1",
                [note_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| err("笔记所属会话", error))?;
        let managed_session_id = match session_id.as_deref() {
            Some(id) if !deleted(&db, "session", id)? => Some(id),
            _ => None,
        };
        if let Some(session_id) = session_id.as_deref() {
            let managed = crate::reading::notes::view(&db, session_id)?;
            if managed.is_object() {
                if text(&managed, "id") != note_id {
                    return Err("会话笔记绑定与所选笔记不一致，未打开其他记录。".into());
                }
                note = managed;
            }
        }
        note["path"] = json!(self.paths.notes().join(format!("{note_id}.md")));
        let session_busy = if let Some(session_id) = managed_session_id {
            db.query_row("SELECT EXISTS(SELECT 1 FROM reading_attempts WHERE session_id=?1 AND status IN ('draft','generating'))",[session_id],|row|row.get::<_,bool>(0)).map_err(|error|err("笔记关联会话状态",error))?
        } else {
            false
        };
        Ok(
            json!({"note":note,"managedSessionId":managed_session_id,"sessionBusy":session_busy,"source":"workbench"}),
        )
    }

    fn local_note_delete(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("移入回收站需要确认，未删除笔记。".into());
        }
        let note_id = required_id(args, "id")?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("笔记删除锁", error))?;
        let note = note_row(&tx, note_id)?;
        if let Some(record) = active_record(&tx, "note", note_id)? {
            return Ok(
                json!({"status":"deleted","noteId":note_id,"trash":summary(&record),"undo":{"trashId":record["id"]},"reused":true,"zoteroModified":false}),
            );
        }
        if text(args, "expectedUpdatedAt").is_empty()
            || text(args, "expectedUpdatedAt") != text(&note, "updatedAt")
        {
            return Err("笔记已被其他窗口更新，请重新读取后决定是否移入回收站。".into());
        }
        let record = trash_note(&tx, &note, self.archived_projection_file(note_id)?)?;
        tx.commit().map_err(|error| err("笔记删除提交", error))?;
        Ok(
            json!({"status":"deleted","noteId":note_id,"trash":summary(&record),"undo":{"trashId":record["id"]},"zoteroModified":false}),
        )
    }

    fn local_session_delete(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("移入回收站需要确认，未删除本地会话。".into());
        }
        let session_id = required_id(args, "sessionId")?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("会话删除锁", error))?;
        if let Some(record) = active_record(&tx, "session", session_id)? {
            return Ok(
                json!({"status":"deleted","sessionId":session_id,"trash":summary(&record),"undo":{"trashId":record["id"]},"reused":true,"providerConversationDeleted":false}),
            );
        }
        let mut session = raw_session(&tx, session_id)?;
        ensure_session_idle(&tx, &session)?;
        let expected = args["expectedRevision"]
            .as_u64()
            .ok_or("删除会话需要当前版本，请重新读取后操作。")?;
        if Some(expected) != session["revision"].as_u64() {
            return Err("会话已更新，请重新读取后决定是否移入回收站。".into());
        }
        let note_id = text(&session, "noteId").to_string();
        let snapshot = json!({"session":session,"messages":json_rows(&tx,"SELECT data FROM reading_messages WHERE session_id=?1 ORDER BY ordinal",session_id)?,"attempts":json_rows(&tx,"SELECT data FROM reading_attempts WHERE session_id=?1 ORDER BY rowid",session_id)?,"managedNotes":json_rows(&tx,"SELECT data FROM reading_notes WHERE session_id=?1",session_id)?});
        let mut record = save_record(
            &tx,
            "session",
            session_id,
            text(&session, "title"),
            text(&session, "paperId"),
            snapshot,
        )?;
        let delete_note = args["deleteNote"] == true;
        let note_retained = !delete_note && !note_id.is_empty() && !deleted(&tx, "note", &note_id)?;
        record["noteRetained"] = json!(note_retained);
        if delete_note && !note_id.is_empty() && !deleted(&tx, "note", &note_id)? {
            let note_record = trash_note(
                &tx,
                &note_row(&tx, &note_id)?,
                self.archived_projection_file(&note_id)?,
            )?;
            record["noteTrashId"] = note_record["id"].clone();
            session = raw_session(&tx, session_id)?;
        }
        tx.execute(
            "UPDATE local_trash SET data=?1 WHERE id=?2",
            params![record.to_string(), text(&record, "id")],
        )
        .map_err(|error| err("会话回收记录", error))?;
        session["deletedAt"] = record["deletedAt"].clone();
        bump_session(&tx, &mut session)?;
        if !note_id.is_empty() {
            bump_note_binding(&tx, &note_id, false)?;
        }
        tx.commit().map_err(|error| err("会话删除提交", error))?;
        Ok(
            json!({"status":"deleted","sessionId":session_id,"noteId":note_id,"noteRetained":note_retained,"trash":summary(&record),"undo":{"trashId":record["id"]},"providerConversationDeleted":false,"zoteroModified":false}),
        )
    }

    fn local_trash_list(&self, args: &Value) -> CoreResult<Value> {
        let kind = text(args, "kind");
        if !["", "note", "session", "project"].contains(&kind) {
            return Err("回收记录类型无效。".into());
        }
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut statement = db.prepare("SELECT data FROM local_trash WHERE restored_at IS NULL AND (?1='' OR kind=?1) ORDER BY deleted_at DESC").map_err(|error|err("本地回收列表",error))?;
        let rows = statement
            .query_map([kind], |row| row.get::<_, String>(0))
            .map_err(|error| err("本地回收列表", error))?;
        let mut items = Vec::new();
        for row in rows {
            let record: Value =
                serde_json::from_str(&row.map_err(|error| err("本地回收列表", error))?)
                    .map_err(|error| err("本地回收内容", error))?;
            if text(args, "paperId").is_empty() || text(args, "paperId") == text(&record, "paperId")
            {
                items.push(summary(&record));
            }
        }
        Ok(json!({"items":items,"source":"local-workspace","zoteroModified":false}))
    }

    fn local_trash_restore(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("恢复本地记录需要确认。".into());
        }
        let trash_id = required_id(args, "trashId")?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("本地恢复锁", error))?;
        let (raw, restored_at): (String, Option<String>) = tx
            .query_row(
                "SELECT data,restored_at FROM local_trash WHERE id=?1",
                [trash_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| err("本地恢复记录", error))?
            .ok_or("没有找到这条回收记录。")?;
        let record: Value =
            serde_json::from_str(&raw).map_err(|error| err("本地恢复内容", error))?;
        let kind = text(&record, "kind");
        let object_id = text(&record, "objectId");
        if purge::tombstone(&tx,kind,object_id)?.is_some() { return Err("记录已永久删除，旧回收请求没有恢复它。".into()); }
        if let Some(active) = active_record(&tx, kind, object_id)? {
            if text(&active, "id") != trash_id {
                return Err("这条记录的回收版本已变化，请刷新后恢复。".into());
            }
        }
        if restored_at.is_some() {
            return Ok(json!({"status":"restored","kind":kind,"objectId":object_id,"reused":true}));
        }
        let mut note_to_project = None;
        let mut projection_file = Value::Null;
        if kind == "note" {
            note_to_project = Some(restore_note(&tx, &record)?);
            projection_file = record["snapshot"]["projectionFile"].clone();
        } else if kind == "session" {
            let mut session = raw_session(&tx, object_id)?;
            session
                .as_object_mut()
                .ok_or("会话回收内容无效。")?
                .remove("deletedAt");
            bump_session(&tx, &mut session)?;
            let note_id = text(&session, "noteId");
            if !note_id.is_empty() {
                let archived_note = record["snapshot"]["managedNotes"]
                    .as_array()
                    .and_then(|notes| notes.first());
                let changed = note_row(&tx, note_id).ok().is_some_and(|note| {
                    archived_note.is_some_and(|metadata| {
                        text(metadata, "renderedHash")
                            != crate::hash(text(&note, "content").as_bytes())
                    })
                });
                bump_note_binding(&tx, note_id, changed)?;
            }
            let note_trash_id = text(&record, "noteTrashId");
            if !note_trash_id.is_empty() {
                let note_raw: Option<String> = tx
                    .query_row(
                        "SELECT data FROM local_trash WHERE id=?1 AND restored_at IS NULL",
                        [note_trash_id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|error| err("关联笔记回收记录", error))?;
                if let Some(note_raw) = note_raw {
                    let note_record: Value = serde_json::from_str(&note_raw)
                        .map_err(|error| err("关联笔记回收内容", error))?;
                    note_to_project = Some(restore_note(&tx, &note_record)?);
                    projection_file = note_record["snapshot"]["projectionFile"].clone();
                    tx.execute(
                        "UPDATE local_trash SET restored_at=?1 WHERE id=?2",
                        params![now(), note_trash_id],
                    )
                    .map_err(|error| err("恢复关联笔记", error))?;
                }
            }
        } else if kind == "project" {
            let raw: String = tx.query_row("SELECT data FROM projects WHERE id=?1", [object_id], |row| row.get(0)).map_err(|error|err("项目恢复",error))?;
            let mut project: Value = serde_json::from_str(&raw).map_err(|error|err("项目恢复记录",error))?;
            project["updatedAt"] = json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos,true));
            tx.execute("UPDATE projects SET data=?1 WHERE id=?2", params![project.to_string(),object_id]).map_err(|error|err("项目恢复",error))?;
        } else {
            return Err("回收记录类型无效，未恢复。".into());
        }
        tx.execute(
            "UPDATE local_trash SET restored_at=?1 WHERE id=?2",
            params![now(), trash_id],
        )
        .map_err(|error| err("本地恢复状态", error))?;
        let projection_lifecycle = note_to_project.as_deref().map(|note_id|epoch(&tx,"note",note_id)).transpose()?;
        tx.commit().map_err(|error| err("本地恢复提交", error))?;
        drop(db);
        #[cfg(test)] purge::restore_test_phase();
        let projection = note_to_project.as_deref().map(|note_id| {
            self.restore_archived_file(note_id, &projection_file,projection_lifecycle.as_deref().unwrap_or_default())
                .and_then(|_| self.project_note(note_id))
                .unwrap_or_else(
                    |message| json!({"status":"failed","message":message,"localSaved":true}),
                )
        });
        let note_id = if kind == "note" {
            json!(object_id)
        } else {
            record["snapshot"]["session"]["noteId"].clone()
        };
        Ok(
            json!({"status":"restored","kind":kind,"objectId":object_id,"noteId":note_id,"sessionId":if kind=="session"{json!(object_id)}else{Value::Null},"projection":projection,"providerConversationDeleted":false,"zoteroModified":false}),
        )
    }
}

#[cfg(test)]
mod tests;
