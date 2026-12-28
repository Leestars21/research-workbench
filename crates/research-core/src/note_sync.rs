//! Durable managed-note intents are independent of Markdown projection and network success.
use crate::{err, hash, id, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

#[cfg(test)]
#[path = "note_sync_tests.rs"]
mod tests;
#[path = "zotero_managed.rs"]
mod zotero_managed;

use zotero_managed::{
    locate, production_capability, remote_snapshot, reserved_key, valid_key, Adapter, ManagedRange,
    ReadOnlyAdapter, ReadResult, RemoteNote, Selection, Target, MAX_NOTE_BYTES, WRITE_LIMITATION,
};

fn required_id<'a>(args: &'a Value, key: &str) -> CoreResult<&'a str> {
    let value = text(args, key);
    if crate::reading::valid_id(value) {
        Ok(value)
    } else {
        Err(format!("管理笔记：{key} 标识无效。"))
    }
}

fn next_revision(value: &Value, key: &str) -> CoreResult<u64> {
    value[key]
        .as_u64()
        .unwrap_or(0)
        .checked_add(1)
        .filter(|revision| *revision <= i64::MAX as u64)
        .ok_or_else(|| "管理笔记：修订计数已达到上限，未覆盖记录。".into())
}

fn object(raw: &str, label: &str) -> CoreResult<Value> {
    let value: Value = serde_json::from_str(raw).map_err(|error| err(label, error))?;
    if !value.is_object() {
        return Err(format!("{label}：记录不是对象，未覆盖原内容。"));
    }
    Ok(value)
}

fn history(value: &Value, key: &str) -> CoreResult<Vec<Value>> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) if items.iter().all(Value::is_object) => Ok(items.clone()),
        _ => Err(format!("管理笔记：{key} 历史格式无效，未覆盖原记录。")),
    }
}

fn binding_row(db: &Connection, binding_id: &str) -> CoreResult<Value> {
    let row: Option<(String, String, String)> = db
        .query_row(
            "SELECT session_id,note_id,data FROM note_sync_bindings WHERE id=?1",
            [binding_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|error| err("管理笔记绑定读取", error))?;
    let (session_id, note_id, raw) = row.ok_or("管理笔记：尚未建立同步绑定。")?;
    decode_binding(binding_id, &session_id, &note_id, &raw)
}

fn decode_binding(
    binding_id: &str,
    session_id: &str,
    note_id: &str,
    raw: &str,
) -> CoreResult<Value> {
    let value = object(&raw, "管理笔记绑定")?;
    if text(&value, "id") != binding_id
        || text(&value, "sessionId") != session_id
        || text(&value, "noteId") != note_id
        || value["formatVersion"] != 1
    {
        return Err("管理笔记：绑定记录与数据库身份不一致，未继续操作。".into());
    }
    if value["invalidBinding"] != true {
        target(&value)?;
        range(&value)?;
        for key in ["revision", "syncRevision"] {
            if !value[key]
                .as_u64()
                .is_some_and(|revision| revision <= i64::MAX as u64)
            {
                return Err(format!("管理笔记：{key} 修订记录无效。"));
            }
        }
    }
    history(&value, "resolutionHistory")?;
    Ok(value)
}

fn target(binding: &Value) -> CoreResult<Target> {
    let target: Target = serde_json::from_value(binding["target"].clone())
        .map_err(|error| err("管理笔记目标", error))?;
    if target.workspace_id.is_empty()
        || target.library_identity.is_empty()
        || target.library_scope != "personal-users-0"
        || target.server_id.is_empty()
        || target.server_id.len() > 64
        || !target.server_id.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
        || !valid_key(&target.parent_item_key)
        || !valid_key(&target.note_key)
    {
        return Err("管理笔记：目标实例、库或 key 未完整核对，未继续操作。".into());
    }
    Ok(target)
}

fn range(binding: &Value) -> CoreResult<ManagedRange> {
    let range: ManagedRange = serde_json::from_value(binding["range"].clone())
        .map_err(|error| err("管理笔记范围", error))?;
    if !crate::reading::valid_id(&range.id)
        || ManagedRange::new(range.id.clone(), range.selection.clone()) != range
    {
        return Err("管理笔记：范围身份或边界不一致，未继续操作。".into());
    }
    Ok(range)
}

fn store_binding(db: &Connection, binding: &mut Value) -> CoreResult<()> {
    binding["revision"] = json!(next_revision(binding, "revision")?);
    binding["updatedAt"] = json!(now());
    db.execute(
        "INSERT INTO note_sync_bindings(id,session_id,note_id,data,updated_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",
        params![text(binding,"id"),text(binding,"sessionId"),text(binding,"noteId"),binding.to_string(),text(binding,"updatedAt")],
    ).map_err(|error| err("管理笔记绑定保存", error))?;
    Ok(())
}

type OperationRecord = (String, i64, String, String);

fn operation_records(db: &Connection, binding_id: &str) -> CoreResult<Vec<OperationRecord>> {
    let mut statement = db.prepare(
        "SELECT id,revision,state,data FROM note_sync_operations WHERE binding_id=?1 ORDER BY revision",
    ).map_err(|error| err("管理笔记队列", error))?;
    let rows = statement
        .query_map([binding_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(|error| err("管理笔记队列", error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| err("管理笔记队列", error))?;
    Ok(rows)
}

fn decode_operations(rows: &[OperationRecord], binding_id: &str) -> CoreResult<Vec<Value>> {
    rows.iter()
        .map(|(operation_id, revision, state, raw)| {
            let value = object(&raw, "管理笔记操作")?;
            if text(&value, "id") != operation_id
                || text(&value, "bindingId") != binding_id
                || value["revision"].as_i64() != Some(*revision)
                || text(&value, "state") != state
            {
                return Err("管理笔记：操作记录与队列身份不一致，未继续发送。".into());
            }
            history(&value, "attempts")?;
            Ok(value)
        })
        .collect()
}

fn operations(db: &Connection, binding_id: &str) -> CoreResult<Vec<Value>> {
    decode_operations(&operation_records(db, binding_id)?, binding_id)
}

#[cfg(test)]
fn operation_row(db: &Connection, operation_id: &str) -> CoreResult<Value> {
    let binding_id: String = db
        .query_row(
            "SELECT binding_id FROM note_sync_operations WHERE id=?1",
            [operation_id],
            |row| row.get(0),
        )
        .map_err(|error| err("管理笔记操作读取", error))?;
    operations(db, &binding_id)?
        .into_iter()
        .find(|operation| text(operation, "id") == operation_id)
        .ok_or_else(|| "管理笔记：操作不存在。".into())
}

fn store_operation(db: &Connection, operation: &mut Value) -> CoreResult<()> {
    operation["updatedAt"] = json!(now());
    db.execute(
        "INSERT INTO note_sync_operations(id,binding_id,revision,state,data,updated_at) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO UPDATE SET state=excluded.state,data=excluded.data,updated_at=excluded.updated_at",
        params![text(operation,"id"),text(operation,"bindingId"),operation["revision"].as_i64(),text(operation,"state"),operation.to_string(),text(operation,"updatedAt")],
    ).map_err(|error| err("管理笔记操作保存", error))?;
    Ok(())
}

fn local_note(db: &Connection, note_id: &str) -> CoreResult<Value> {
    if crate::local_lifecycle::deleted(db, "note", note_id)? {
        return Err("管理笔记：本地笔记已移入回收站，同步保持停用，请恢复后重新核对。".into());
    }
    let row: Option<(String, String, String, String)> = db
        .query_row(
            "SELECT paper_id,title,content,updated_at FROM notes WHERE id=?1",
            [note_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|error| err("管理笔记本地读取", error))?;
    let (paper_id, title, markdown, updated_at) =
        row.ok_or("管理笔记：已保存的本地笔记不存在。")?;
    Ok(
        json!({"id":note_id,"paperId":paper_id,"title":title,"markdown":markdown,"hash":hash(markdown.as_bytes()),"updatedAt":updated_at,"saved":true}),
    )
}

fn binding_ids(db: &Connection, args: &Value) -> CoreResult<Vec<String>> {
    let (column, value) = if !text(args, "bindingId").is_empty() {
        ("id", required_id(args, "bindingId")?)
    } else if !text(args, "sessionId").is_empty() {
        ("session_id", required_id(args, "sessionId")?)
    } else if !text(args, "noteId").is_empty() {
        let note_id = text(args, "noteId");
        if !note_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
        {
            return Err("管理笔记：noteId 标识无效。".into());
        }
        ("note_id", note_id)
    } else {
        ("id", "")
    };
    let sql = format!("SELECT id FROM note_sync_bindings WHERE (?1='' OR {column}=?1) AND NOT EXISTS(SELECT 1 FROM local_trash WHERE kind='note' AND object_id=note_sync_bindings.note_id AND restored_at IS NULL) AND NOT EXISTS(SELECT 1 FROM local_trash WHERE kind='session' AND object_id=note_sync_bindings.session_id AND restored_at IS NULL) ORDER BY id");
    let mut statement = db
        .prepare(&sql)
        .map_err(|error| err("管理笔记绑定列表", error))?;
    let ids = statement
        .query_map([value], |row| row.get::<_, String>(0))
        .map_err(|error| err("管理笔记绑定列表", error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| err("管理笔记绑定列表", error))?;
    Ok(ids)
}

fn one_binding(db: &Connection, args: &Value) -> CoreResult<Value> {
    let ids = binding_ids(db, args)?;
    if ids.len() != 1
        || (text(args, "bindingId").is_empty()
            && text(args, "sessionId").is_empty()
            && text(args, "noteId").is_empty())
    {
        return Err("管理笔记：请指定一个已绑定的会话或笔记。".into());
    }
    binding_row(db, &ids[0])
}

fn binding_note_id(db: &Connection, binding_id: &str) -> CoreResult<String> {
    db.query_row(
        "SELECT note_id FROM note_sync_bindings WHERE id=?1",
        [binding_id],
        |row| row.get(0),
    )
    .map_err(|error| err("同步计划本地笔记关联", error))
}

fn pending(operation: &Value) -> bool {
    !matches!(
        text(operation, "state"),
        "completed" | "superseded" | "rejected"
    )
}

fn paused(binding: &Value) -> bool {
    binding["userPaused"] == true || !text(binding, "systemPauseReason").is_empty()
}

fn set_pause(binding: &mut Value, reason: &str) {
    binding["systemPauseReason"] = json!(reason);
    binding["paused"] = json!(paused(binding));
}

fn supersede_unsent(db: &Connection, binding_id: &str, by: &str) -> CoreResult<()> {
    for mut operation in operations(db, binding_id)? {
        if text(&operation, "state") == "queued" && operation["frozen"] != true {
            operation["state"] = json!("superseded");
            operation["supersededBy"] = json!(by);
            operation["completedAt"] = json!(now());
            store_operation(db, &mut operation)?;
        }
    }
    Ok(())
}

fn quarantine_plan(
    db: &Connection,
    binding_id: &str,
    session_id: &str,
    note_id: &str,
    raw: &str,
    records: &[OperationRecord],
    local: &Value,
    message: &str,
) -> CoreResult<()> {
    let mut value = serde_json::from_str::<Value>(raw)
        .ok()
        .filter(Value::is_object)
        .unwrap_or(json!({}));
    let evidence_valid = value["invalidBindingData"]["raw"]
        .as_str()
        .is_some_and(|original| {
            text(&value["invalidBindingData"], "hash") == hash(original.as_bytes())
        });
    let issue_hash = hash(
        format!(
            "{message}:{}",
            records
                .iter()
                .map(|record| hash(record.3.as_bytes()))
                .collect::<Vec<_>>()
                .join(":")
        )
        .as_bytes(),
    );
    if value["invalidBinding"] == true
        && evidence_valid
        && value["lastQueuedHash"] == local["hash"]
        && text(&value, "invalidPlanIssueHash") == issue_hash
    {
        return Ok(());
    }
    if value["invalidBinding"] != true || !evidence_valid {
        value["invalidBindingData"] =
            json!({"raw":raw,"hash":hash(raw.as_bytes()),"recordedAt":now()});
    }
    let previous_revision = value["revision"].as_u64().unwrap_or(0).min(i64::MAX as u64);
    let max_operation = records
        .iter()
        .map(|record| record.1.max(0) as u64)
        .max()
        .unwrap_or(0);
    let sync_revision = value["syncRevision"]
        .as_u64()
        .unwrap_or(0)
        .min(i64::MAX as u64)
        .max(max_operation);
    value["formatVersion"] = json!(1);
    value["id"] = json!(binding_id);
    value["sessionId"] = json!(session_id);
    value["noteId"] = json!(note_id);
    value["revision"] = json!(previous_revision.saturating_add(1).min(i64::MAX as u64));
    value["syncRevision"] = json!(sync_revision.saturating_add(1).min(i64::MAX as u64));
    value["invalidBinding"] = json!(true);
    value["invalidPlanIssueHash"] = json!(issue_hash);
    value["invalidPlanMessage"] = json!(message);
    value["invalidOperationRecords"] = json!(records.iter().map(|record|json!({"id":record.0,"revision":record.1,"state":record.2,"dataHash":hash(record.3.as_bytes())})).collect::<Vec<_>>());
    value["paused"] = json!(true);
    value["systemPauseReason"] = json!("invalid-binding");
    value["lastQueuedHash"] = local["hash"].clone();
    value["latestLocal"] = json!({"id":note_id,"hash":local["hash"],"updatedAt":local["updatedAt"],"bytes":text(local,"markdown").len(),"contentInNotesRow":true});
    if history(&value, "resolutionHistory").is_err() {
        value["resolutionHistory"] = json!([]);
    }
    value["updatedAt"] = json!(now());
    // Only semantic plan errors reach this branch. SQLite reads/writes retain their real errors.
    db.execute(
        "UPDATE note_sync_bindings SET data=?1,updated_at=?2 WHERE id=?3",
        params![value.to_string(), text(&value, "updatedAt"), binding_id],
    )
    .map_err(|error| err("无效同步计划保留", error))?;
    Ok(())
}

/// Call after the notes row is saved, inside the caller's existing SQLite transaction.
pub(crate) fn queue(db: &Connection, note_id: &str) -> CoreResult<()> {
    if crate::local_lifecycle::deleted(db, "note", note_id)? {
        return Ok(());
    }
    // Existing global notes have no reading-session ID length limit. This internal SQL
    // lookup must not change their save behavior, especially when no plan is bound.
    let mut statement = db
        .prepare("SELECT id FROM note_sync_bindings WHERE note_id=?1 ORDER BY id")
        .map_err(|error| err("笔记协同绑定筛选", error))?;
    let ids = statement
        .query_map([note_id], |row| row.get::<_, String>(0))
        .map_err(|error| err("笔记协同绑定筛选", error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| err("笔记协同绑定筛选", error))?;
    if ids.is_empty() {
        return Ok(());
    }
    let local = local_note(db, note_id)?;
    let oversized = text(&local, "markdown").len() > MAX_NOTE_BYTES;
    for binding_id in ids {
        let record: Option<(String, String, String)> = db
            .query_row(
                "SELECT session_id,note_id,data FROM note_sync_bindings WHERE id=?1",
                [&binding_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| err("同步计划保存复核", error))?;
        let Some((session_id, bound_note_id, raw)) = record else {
            continue;
        };
        if crate::local_lifecycle::deleted(db, "session", &session_id)? {
            continue;
        }
        let records = operation_records(db, &binding_id)?;
        let decoded = decode_binding(&binding_id, &session_id, &bound_note_id, &raw);
        let operation_check = decode_operations(&records, &binding_id);
        let mut binding = match (decoded, operation_check) {
            (Ok(binding), Ok(_)) if binding["invalidBinding"] != true => binding,
            (Ok(binding), _) if binding["invalidBinding"] == true => {
                let message = text(&binding, "invalidPlanMessage").to_string();
                quarantine_plan(
                    db,
                    &binding_id,
                    &session_id,
                    &bound_note_id,
                    &raw,
                    &records,
                    &local,
                    &message,
                )?;
                continue;
            }
            (Err(message), _) | (_, Err(message)) => {
                quarantine_plan(
                    db,
                    &binding_id,
                    &session_id,
                    &bound_note_id,
                    &raw,
                    &records,
                    &local,
                    &message,
                )?;
                continue;
            }
            _ => return Err("同步计划：无法核对记录状态。".into()),
        };
        let max_operation = records.iter().map(|record| record.1).max().unwrap_or(0);
        if binding["revision"].as_u64() == Some(i64::MAX as u64)
            || binding["syncRevision"].as_u64() == Some(i64::MAX as u64)
            || max_operation > binding["syncRevision"].as_i64().unwrap_or(0)
        {
            quarantine_plan(
                db,
                &binding_id,
                &session_id,
                &bound_note_id,
                &raw,
                &records,
                &local,
                "同步计划修订计数无法继续核对，原记录已保留。",
            )?;
            continue;
        }
        if binding["lastQueuedHash"] == local["hash"] {
            continue;
        }
        let revision = next_revision(&binding, "syncRevision")?;
        let operation_id = format!(
            "sync-op-{}",
            &hash(format!("{binding_id}:{revision}").as_bytes())[..24]
        );
        supersede_unsent(db, &binding_id, &operation_id)?;
        binding["syncRevision"] = json!(revision);
        binding["lastQueuedHash"] = local["hash"].clone();
        binding["latestLocal"] = local.clone();
        if oversized {
            // Remote capacity is not a reason to roll back a complete local reading note.
            binding["latestLocal"] = json!({"id":local["id"],"paperId":local["paperId"],"hash":local["hash"],"updatedAt":local["updatedAt"],"bytes":text(&local,"markdown").len(),"contentInNotesRow":true});
            set_pause(&mut binding, "local-content-too-large");
            store_binding(db, &mut binding)?;
            continue;
        }
        if text(&binding, "systemPauseReason") == "local-content-too-large" {
            let reason = text(&binding["conflict"], "reason").to_string();
            set_pause(&mut binding, &reason);
        }
        let needs_create = text(&binding["baseline"], "existence") == "absent";
        if needs_create || text(&binding["baseline"], "markdown") != text(&local, "markdown") {
            let mut operation = json!({
                "id":operation_id,"bindingId":binding_id,"revision":revision,"state":"queued",
                "noteId":note_id,"localMarkdown":local["markdown"],"localHash":local["hash"],
                "noteUpdatedAt":local["updatedAt"],"target":binding["target"],"range":binding["range"],
                "intent":{"kind":if needs_create{"create"}else{"update"},"noteKey":binding["target"]["noteKey"]},
                "frozen":false,"attempts":[],"createdAt":now()
            });
            store_operation(db, &mut operation)?;
        }
        store_binding(db, &mut binding)?;
    }
    Ok(())
}

fn check_binding_revision(binding: &Value, args: &Value, required: bool) -> CoreResult<()> {
    match args.get("expectedRevision") {
        Some(value) => {
            let expected = value
                .as_u64()
                .ok_or("管理笔记：expectedRevision 必须为非负整数。")?;
            if binding["revision"].as_u64() != Some(expected) {
                return Err(
                    "管理笔记：绑定或冲突已更新，请重新读取；本地内容和双方副本仍保留。".into(),
                );
            }
        }
        None if required => return Err("管理笔记：明确处理需要 expectedRevision。".into()),
        None => {}
    }
    Ok(())
}

fn setting(db: &Connection, key: &str) -> CoreResult<Value> {
    let raw: Option<String> = db
        .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .map_err(|error| err("管理笔记库配置", error))?;
    raw.map(|raw| serde_json::from_str(&raw).map_err(|error| err("管理笔记库配置", error)))
        .transpose()
        .map(|value| value.unwrap_or(Value::Null))
}

fn context_target(
    core: &Core,
    db: &Connection,
    args: &Value,
    endpoint: &str,
) -> CoreResult<(Value, Target)> {
    let session_id = required_id(args, "sessionId")?;
    let session = crate::reading::session_row(db, session_id)?;
    let note_id = text(&session, "noteId");
    let association: Option<String> = db
        .query_row(
            "SELECT note_id FROM reading_notes WHERE session_id=?1",
            [session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| err("管理笔记会话来源", error))?;
    if association.as_deref() != Some(note_id) {
        return Err("管理笔记：会话与本地笔记绑定不一致。".into());
    }
    let local = local_note(db, note_id)?;
    if text(&local, "paperId").is_empty() || local["paperId"] != session["paperId"] {
        return Err("管理笔记：本地笔记和会话没有同一个明确文献目标。".into());
    }
    let (parent_key, paper_raw): (String, String) = db
        .query_row(
            "SELECT zotero_key,metadata FROM papers WHERE id=?1",
            [text(&local, "paperId")],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| err("管理笔记目标文献", error))?;
    let paper = object(&paper_raw, "管理笔记文献来源")?;
    let bound = setting(db, "zoteroLibraryBinding")?;
    let workspace_id = text(&crate::workspace_descriptor(&core.paths), "id").to_string();
    if session["workspaceId"].as_str() != Some(&workspace_id)
        || text(&bound, "identity").is_empty()
        || text(&bound, "serverId").is_empty()
        || bound["libraryScope"] != "personal-users-0"
        || paper["libraryIdentity"] != bound["identity"]
        || !valid_key(&parent_key)
    {
        return Err(
            "管理笔记：工作区、实例、个人库和父条目尚未完整核对，请先完成来源连接。".into(),
        );
    }
    let mode = preview_mode(args)?;
    let note_key = if mode == "existing" {
        text(args, "noteKey").to_string()
    } else {
        reserved_key(&format!(
            "{workspace_id}:{session_id}:{note_id}:{parent_key}:managed-note"
        ))
    };
    let target = Target {
        workspace_id,
        library_identity: text(&bound, "identity").into(),
        library_scope: "personal-users-0".into(),
        server_id: text(&bound, "serverId").into(),
        parent_item_key: parent_key,
        note_key,
        endpoint: endpoint.into(),
    };
    if !valid_key(&target.note_key) {
        return Err("管理笔记：目标 noteKey 无效。".into());
    }
    if args
        .get("target")
        .is_some_and(|value| value != &json!(target))
    {
        return Err("管理笔记：请求目标与当前已核对来源不一致，未改绑。".into());
    }
    Ok((local, target))
}

fn preview_mode(args: &Value) -> CoreResult<&str> {
    let mode = if text(args, "mode").is_empty() {
        if text(args, "noteKey").is_empty() {
            "create"
        } else {
            "existing"
        }
    } else {
        text(args, "mode")
    };
    if !matches!(mode, "create" | "existing")
        || (mode == "create" && !text(args, "noteKey").is_empty())
        || (mode == "existing" && !valid_key(text(args, "noteKey")))
    {
        return Err("管理笔记：mode 必须为 create，或提供明确 noteKey 的 existing。".into());
    }
    Ok(mode)
}

fn bind_request_hash(args: &Value) -> CoreResult<String> {
    Ok(hash(json!({"sessionId":required_id(args,"sessionId")?,"mode":preview_mode(args)?,"noteKey":text(args,"noteKey"),"range":args.get("range").cloned().unwrap_or(Value::Null),"previewHash":text(args,"previewHash")}).to_string().as_bytes()))
}

fn view_binding(db: &Connection, binding: &Value) -> CoreResult<Value> {
    let local = local_note(db, text(binding, "noteId"))?;
    let invalid = binding["invalidBinding"] == true;
    let operations = if invalid {
        operation_records(db,text(binding,"id"))?.into_iter().map(|record|
            json!({"id":record.0,"revision":record.1,"state":record.2,"planUnavailable":true})).collect()
    } else {
        operations(db, text(binding, "id"))?
    };
    let has_unknown = operations
        .iter()
        .any(|operation| matches!(text(operation, "state"), "unknown" | "sending"));
    let pending_count = operations
        .iter()
        .filter(|operation| pending(operation))
        .count();
    let status = if invalid {
        "plan-invalid"
    } else if binding["conflict"].is_object() {
        "conflict"
    } else if paused(binding) {
        "paused"
    } else if has_unknown {
        "unknown"
    } else if binding["lastReadError"].is_object() {
        "failed"
    } else {
        "capability-unverified"
    };
    let mut binding = binding.clone();
    binding["paused"] = json!(paused(&binding));
    binding["status"] = json!(status);
    binding["writeEnabled"] = json!(false);
    Ok(json!({
        "bindingId":binding["id"],"sessionId":binding["sessionId"],"noteId":binding["noteId"],
        "binding":binding,"local":local,"operations":operations,"pendingCount":pending_count,
        "hasUnknownResult":has_unknown,"status":status,"writeEnabled":false,
        "inSync":!invalid && pending_count==0 && !binding["conflict"].is_object() && local["markdown"]==binding["baseline"]["markdown"] && text(&binding["baseline"],"existence")=="present",
        "localSaved":true,"capability":production_capability()
    }))
}

fn guard_binding(core: &Core, db: &Connection, binding: &Value) -> CoreResult<()> {
    crate::local_lifecycle::assert_session_writable(db, text(binding, "sessionId"))?;
    if crate::local_lifecycle::deleted(db, "note", text(binding, "noteId"))? {
        return Err("管理笔记：本地笔记已移入回收站，同步保持停用，请恢复后重新核对。".into());
    }
    if binding["invalidBinding"] == true {
        return Err(
            "管理笔记：同步计划记录无法核对，原记录已保留并暂停；本地笔记保存继续。".into(),
        );
    }
    let target = target(binding)?;
    let bound = setting(db, "zoteroLibraryBinding")?;
    if target.workspace_id != text(&crate::workspace_descriptor(&core.paths), "id")
        || target.library_identity != text(&bound, "identity")
        || target.server_id != text(&bound, "serverId")
        || target.library_scope != text(&bound, "libraryScope")
    {
        return Err(
            "管理笔记：工作区或来源库已变化，原绑定和队列保持暂停处理，未改绑目标。".into(),
        );
    }
    let session = crate::reading::session_row(db, text(binding, "sessionId"))?;
    if session["noteId"] != binding["noteId"]
        || text(&session, "workspaceId") != target.workspace_id
    {
        return Err("管理笔记：会话来源与固定绑定不一致，未采用远端内容。".into());
    }
    let local = local_note(db, text(binding, "noteId"))?;
    if local["paperId"] != session["paperId"] {
        return Err("管理笔记：笔记文献归属已变化，未复用旧目标绑定。".into());
    }
    let (paper_key, raw): (String, String) = db
        .query_row(
            "SELECT zotero_key,metadata FROM papers WHERE id=?1",
            [text(&local, "paperId")],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| err("管理笔记父条目复核", error))?;
    let paper = object(&raw, "管理笔记父条目复核")?;
    if paper_key != target.parent_item_key
        || text(&paper, "libraryIdentity") != target.library_identity
    {
        return Err("管理笔记：文献的库或父条目 key 已变化，未复用旧范围。".into());
    }
    Ok(())
}

fn binding_lifecycle(db: &Connection, binding: &Value) -> CoreResult<Value> {
    Ok(json!({
        "note": crate::local_lifecycle::epoch(db, "note", text(binding, "noteId"))?,
        "session": crate::local_lifecycle::epoch(db, "session", text(binding, "sessionId"))?
    }))
}

fn check_binding_lifecycle(db: &Connection, binding: &Value, expected: &Value) -> CoreResult<()> {
    if binding_lifecycle(db, binding)? != *expected {
        return Err("管理笔记：核对期间本地删除或恢复状态已变化，旧响应未采用；请重新核对。".into());
    }
    Ok(())
}

#[cfg(test)]
fn active_operations() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static ACTIVE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    ACTIVE.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

fn sending_active(operation_id: &str) -> bool {
    #[cfg(test)]
    {
        active_operations()
            .lock()
            .is_ok_and(|active| active.contains(operation_id))
    }
    #[cfg(not(test))]
    {
        let _ = operation_id;
        false
    }
}

fn recover_sending(db: &Connection, binding: &mut Value) -> CoreResult<()> {
    if binding["invalidBinding"] == true {
        return Ok(());
    }
    let mut changed = false;
    for mut operation in operations(db, text(binding, "id"))? {
        if text(&operation, "state") == "sending" && !sending_active(text(&operation, "id")) {
            operation["state"] = json!("unknown");
            operation["recoveredAt"] = json!(now());
            operation["message"] =
                json!("上次请求在结果确认前结束，先读回原 key 核对；不会自动重新创建或发送。");
            store_operation(db, &mut operation)?;
            changed = true;
        }
    }
    if changed {
        store_binding(db, binding)?;
    }
    Ok(())
}

fn record_conflict(
    binding: &mut Value,
    local: &Value,
    remote: &Value,
    reason: &str,
    resolvable: bool,
) -> CoreResult<()> {
    let fingerprint = hash(
        json!({"base":binding["baseline"],"local":local,"remote":remote,"reason":reason})
            .to_string()
            .as_bytes(),
    );
    if text(&binding["conflict"], "fingerprint") != fingerprint {
        if binding["conflict"].is_object() {
            let mut previous = history(binding, "conflictHistory")?;
            previous.push(binding["conflict"].clone());
            binding["conflictHistory"] = json!(previous);
        }
        binding["conflict"] = json!({
            "id":id("sync-conflict"),"fingerprint":fingerprint,"reason":reason,"resolvable":resolvable,
            "base":binding["baseline"],"local":local,"remote":remote,"target":binding["target"],
            "range":binding["range"],"syncRevision":binding["syncRevision"],"createdAt":now()
        });
    }
    set_pause(binding, reason);
    Ok(())
}

fn remember_remote(binding: &mut Value, remote: &Value) -> CoreResult<()> {
    if binding["lastObservedRemote"]["hash"] != remote["hash"]
        || binding["lastObservedRemote"]["version"] != remote["version"]
    {
        let mut snapshots = history(binding, "remoteHistory")?;
        snapshots.push(remote.clone());
        binding["remoteHistory"] = json!(snapshots);
    }
    binding["lastObservedRemote"] = remote.clone();
    binding["lastReadError"] = Value::Null;
    Ok(())
}

fn remote_is_stale(binding: &Value, remote: &Value) -> bool {
    let latest = binding["lastObservedRemote"]["version"]
        .as_u64()
        .into_iter()
        .chain(binding["baseline"]["remote"]["version"].as_u64())
        .max();
    latest
        .zip(remote["version"].as_u64())
        .is_some_and(|(latest, received)| received < latest)
}

fn remote_version_inconsistent(binding: &Value, remote: &Value) -> bool {
    let previous = &binding["lastObservedRemote"];
    previous.is_object()
        && previous["version"] == remote["version"]
        && previous["hash"] != remote["hash"]
}

fn rebase_unsent(db: &Connection, binding: &Value, by: &str) -> CoreResult<()> {
    for mut operation in operations(db, text(binding, "id"))? {
        if text(&operation, "state") != "queued" || operation["frozen"] == true {
            continue;
        }
        if text(&operation, "localMarkdown") == text(&binding["baseline"], "markdown")
            && text(&binding["baseline"], "existence") == "present"
        {
            operation["state"] = json!("superseded");
            operation["supersededBy"] = json!(by);
            operation["supersededReason"] = json!("already-in-sync");
        } else {
            operation["intent"]["kind"] =
                json!(if text(&binding["baseline"], "existence") == "absent" {
                    "create"
                } else {
                    "update"
                });
            operation["range"] = binding["range"].clone();
        }
        store_operation(db, &mut operation)?;
    }
    Ok(())
}

fn operation_matches(operation: &Value, binding: &Value, remote: &RemoteNote) -> Option<Value> {
    if operation["frozen"] != true
        || operation["request"]["target"] != binding["target"]
        || operation["request"]["revision"] != operation["revision"]
        || operation["request"]["operationId"] != operation["id"]
        || operation["request"]["target"] != operation["target"]
        || hash(operation["request"].to_string().as_bytes()) != text(operation, "requestHash")
    {
        return None;
    }
    let owned = ManagedRange::new(range(binding).ok()?.id, None);
    let snapshot = remote_snapshot(remote, &owned);
    let request = &operation["request"];
    let version_ok = match text(request, "kind") {
        "create" => remote.version > 0 && request["expectedVersion"].is_null(),
        "update" => request["expectedVersion"]
            .as_u64()
            .is_some_and(|version| remote.version > version),
        _ => false,
    };
    if version_ok
        && snapshot["rangeValid"] == true
        && snapshot["regionHtml"] == request["regionHtml"]
        && snapshot["markdown"].as_str() == Some(text(operation, "localMarkdown"))
    {
        Some(snapshot)
    } else {
        None
    }
}

fn accept_operation(
    db: &Connection,
    binding: &mut Value,
    operation: &mut Value,
    snapshot: &Value,
) -> CoreResult<bool> {
    let revision = operation["revision"]
        .as_u64()
        .ok_or("管理笔记：操作修订无效。")?;
    if revision < binding["baseline"]["syncRevision"].as_u64().unwrap_or(0) {
        return Ok(false);
    }
    operation["state"] = json!("completed");
    operation["result"] =
        json!({"remote":snapshot,"acknowledgedAt":now(),"localHash":operation["localHash"]});
    operation["completedAt"] = json!(now());
    store_operation(db, operation)?;
    let owned = ManagedRange::new(range(binding)?.id, None);
    binding["range"] = json!(owned);
    binding["baseline"] = json!({"markdown":operation["localMarkdown"],"remote":snapshot,"existence":"present","syncRevision":revision});
    binding["lastAppliedOperationId"] = operation["id"].clone();
    remember_remote(binding, snapshot)?;
    rebase_unsent(db, binding, text(operation, "id"))?;
    store_binding(db, binding)?;
    Ok(true)
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|character| character.is_ascii_hexdigit())
}

fn resolution_payload(args: &Value) -> CoreResult<Value> {
    let choice = text(args, "resolution");
    if !matches!(choice, "local" | "remote" | "merge") {
        return Err("管理笔记：resolution 必须为 local、remote 或 merge。".into());
    }
    if !valid_hash(text(args, "expectedLocalHash")) || !valid_hash(text(args, "expectedRemoteHash"))
    {
        return Err("管理笔记：明确处理需要完整的本地与远端 SHA-256。".into());
    }
    let content = if choice == "merge" {
        let content = args["content"]
            .as_str()
            .ok_or("管理笔记：人工合并需要完整文本 content。")?;
        if content.len() > MAX_NOTE_BYTES {
            return Err("管理笔记：合并正文超过 5MB，未截断保存。".into());
        }
        json!(content)
    } else {
        if args.get("content").is_some() {
            return Err("管理笔记：编辑后的内容请使用 merge 处理。".into());
        }
        Value::Null
    };
    let expected = args["expectedRevision"]
        .as_u64()
        .ok_or("管理笔记：明确处理需要 expectedRevision。")?;
    Ok(
        json!({"conflictId":required_id(args,"conflictId")?,"resolution":choice,"content":content,"expectedRevision":expected,"expectedLocalHash":text(args,"expectedLocalHash"),"expectedRemoteHash":text(args,"expectedRemoteHash")}),
    )
}

impl Core {
    pub(crate) fn note_sync_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "notes.sync.preview" => self.note_sync_preview_with(args, &ReadOnlyAdapter::new(self)),
            "notes.sync.bind" => self.note_sync_bind_with(args, &ReadOnlyAdapter::new(self)),
            "notes.sync.authorize" => self.note_sync_authorize(args),
            "notes.sync.status" => self.note_sync_status(args),
            "notes.sync.pause" => self.note_sync_pause(args, true),
            "notes.sync.resume" => self.note_sync_pause(args, false),
            "notes.sync.run" => self.note_sync_run(args),
            "notes.sync.reconcile" => {
                self.note_sync_reconcile_with(args, &ReadOnlyAdapter::new(self))
            }
            "notes.sync.resolve" => self.note_sync_resolve_with(args, &ReadOnlyAdapter::new(self)),
            _ => return None,
        })
    }

    fn note_sync_preview_with(&self, args: &Value, adapter: &dyn Adapter) -> CoreResult<Value> {
        let endpoint = self.zotero_base()?.to_string();
        let (local, target) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            context_target(self, &db, args, &endpoint)?
        };
        match adapter.read(&target, &target.parent_item_key, false)? {
            ReadResult::Found(parent) => parent.verify(&target, &target.parent_item_key, false)?,
            ReadResult::NotFound => return Err("管理笔记：目标父条目不存在，未建立绑定。".into()),
        }
        let mode = preview_mode(args)?;
        let range_id = format!(
            "rwb-range-{}",
            &hash(
                format!(
                    "{}:{}:{}",
                    target.workspace_id,
                    text(args, "sessionId"),
                    target.note_key
                )
                .as_bytes()
            )[..24]
        );
        let (range,remote)=match adapter.read(&target,&target.note_key,true)? {
            ReadResult::Found(remote) if mode=="existing" => {
                remote.verify(&target,&target.note_key,true)?;
                let start=args["range"]["start"].as_u64().and_then(|value|usize::try_from(value).ok())
                    .ok_or("管理笔记：绑定既有笔记需要预览中明确核对的范围。")?;
                let end=args["range"]["end"].as_u64().and_then(|value|usize::try_from(value).ok())
                    .ok_or("管理笔记：绑定既有笔记需要完整的范围边界。")?;
                let range=ManagedRange::new(range_id,Some(Selection{start,end,expected_html_hash:hash(remote.html.as_bytes())}));
                locate(&remote.html,&range)?;
                let snapshot=remote_snapshot(&remote,&range);
                (range,snapshot)
            }
            ReadResult::Found(_) => return Err("管理笔记：预留的新笔记 key 已存在，未将现有内容认作应用所有；请保留原对象并重新检查。".into()),
            ReadResult::NotFound if mode=="existing" => return Err("管理笔记：要绑定的远端笔记不存在。".into()),
            ReadResult::NotFound => (ManagedRange::new(range_id,None),Value::Null),
        };
        let mut preview = json!({
            "sessionId":required_id(args,"sessionId")?,"noteId":local["id"],"paperId":local["paperId"],
            "target":target,"range":range,"mode":mode,"local":local,"remote":remote,
            "direction":"two-way","trigger":"saved-note-revision","scope":"entire-local-session-note-to-selected-remote-region",
            "protection":"preserve-non-managed-html-and-pause-on-conflict","readyForBinding":true,
            "willPause":remote.is_object() && remote["lossless"]!=true,
            "writeEnabled":false,"capability":production_capability(),"nativePromptShown":false
        });
        preview["previewHash"] = json!(hash(preview.to_string().as_bytes()));
        Ok(preview)
    }

    fn note_sync_bind_with(&self, args: &Value, adapter: &dyn Adapter) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("管理笔记：请明确确认预览中的目标、方向和管理范围。".into());
        }
        let request_hash = bind_request_hash(args)?;
        let session_id = required_id(args, "sessionId")?;
        {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let ids = binding_ids(&db, &json!({"sessionId":session_id}))?;
            if !ids.is_empty() {
                let binding = binding_row(&db, &ids[0])?;
                if ids.len() != 1 || text(&binding, "bindRequestHash") != request_hash {
                    return Err("管理笔记：该会话已有固定目标绑定，未覆盖原授权或队列。".into());
                }
                let mut value = view_binding(&db, &binding)?;
                value["reused"] = json!(true);
                return Ok(value);
            }
        }
        let preview = self.note_sync_preview_with(args, adapter)?;
        if text(args, "previewHash") != text(&preview, "previewHash") {
            return Err(
                "管理笔记：预览中的本地正文、远端版本或目标已变化，请重新预览后确认。".into(),
            );
        }
        let endpoint = self.zotero_base()?.to_string();
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("管理笔记绑定事务", error))?;
        if !binding_ids(&tx, &json!({"sessionId":session_id}))?.is_empty() {
            return Err("管理笔记：其他窗口已建立绑定，请重新读取。".into());
        }
        let (local, current_target) = context_target(self, &tx, args, &endpoint)?;
        if local != preview["local"] || json!(current_target) != preview["target"] {
            return Err("管理笔记：确认期间本地内容或来源已变化，未保存旧预览。".into());
        }
        let binding_id = format!(
            "sync-binding-{}",
            &hash(
                format!(
                    "{}:{}:{}",
                    current_target.workspace_id, session_id, current_target.note_key
                )
                .as_bytes()
            )[..24]
        );
        let remote = preview["remote"].clone();
        let mut binding = json!({
            "formatVersion":1,"id":binding_id,"sessionId":session_id,"noteId":local["id"],
            "target":preview["target"],"range":preview["range"],"mode":preview["mode"],
            "previewHash":preview["previewHash"],"bindRequestHash":request_hash,"revision":0,"syncRevision":0,
            "baseline":{"markdown":remote["markdown"].as_str().unwrap_or(""),"remote":remote,"existence":if remote.is_object(){"present"}else{"absent"},"syncRevision":0},
            "consent":{"previewHash":preview["previewHash"],"target":preview["target"],"range":preview["range"],"direction":"two-way","confirmedAt":now()},
            "authorization":{"status":"capability-unverified","credentialRef":null,"nativePromptShown":false},
            "paused":false,"userPaused":false,"systemPauseReason":"","lastQueuedHash":null,
            "conflict":null,"resolutionHistory":[],"createdAt":now()
        });
        if preview["willPause"] == true {
            record_conflict(
                &mut binding,
                &local,
                &remote,
                "rich-text-unrepresentable",
                false,
            )?;
        }
        store_binding(&tx, &mut binding)?;
        queue(&tx, text(&local, "id"))?;
        let binding = binding_row(&tx, &binding_id)?;
        let mut value = view_binding(&tx, &binding)?;
        tx.commit()
            .map_err(|error| err("管理笔记绑定提交", error))?;
        value["reused"] = json!(false);
        value["bound"] = json!(true);
        Ok(value)
    }

    fn note_sync_status(&self, args: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("管理笔记状态恢复", error))?;
        let ids = binding_ids(&tx, args)?;
        let mut items = Vec::new();
        for binding_id in ids {
            queue(&tx, &binding_note_id(&tx, &binding_id)?)?;
            let mut binding = binding_row(&tx, &binding_id)?;
            recover_sending(&tx, &mut binding)?;
            items.push(view_binding(&tx, &binding)?);
        }
        tx.commit()
            .map_err(|error| err("管理笔记状态恢复提交", error))?;
        if items.len() == 1
            && (args.get("bindingId").is_some()
                || args.get("sessionId").is_some()
                || args.get("noteId").is_some())
        {
            return Ok(items.remove(0));
        }
        Ok(
            json!({"items":items,"writeEnabled":false,"capability":production_capability(),"localSaved":true}),
        )
    }

    fn note_sync_pause(&self, args: &Value, pause: bool) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("管理笔记暂停事务", error))?;
        let mut binding = one_binding(&tx, args)?;
        check_binding_revision(&binding, args, false)?;
        if binding["userPaused"] != pause {
            binding["userPaused"] = json!(pause);
            binding["paused"] = json!(paused(&binding));
            binding["pauseChangedAt"] = json!(now());
            store_binding(&tx, &mut binding)?;
        }
        let mut value = view_binding(&tx, &binding)?;
        value["resumed"] = json!(!pause && !paused(&binding));
        tx.commit()
            .map_err(|error| err("管理笔记暂停提交", error))?;
        Ok(value)
    }

    fn note_sync_authorize(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let binding = one_binding(&db, args)?;
        let mut value = view_binding(&db, &binding)?;
        value["authorized"] = json!(false);
        value["nativePromptShown"] = json!(false);
        value["message"] = json!(WRITE_LIMITATION);
        Ok(value)
    }

    fn note_sync_run(&self, args: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("管理笔记本地队列事务", error))?;
        let ids = binding_ids(&tx, args)?;
        let mut items = Vec::new();
        for binding_id in ids {
            queue(&tx, &binding_note_id(&tx, &binding_id)?)?;
            let mut binding = binding_row(&tx, &binding_id)?;
            recover_sending(&tx, &mut binding)?;
            binding = binding_row(&tx, &binding_id)?;
            let mut value = view_binding(&tx, &binding)?;
            value["sent"] = json!(false);
            value["message"] = json!(WRITE_LIMITATION);
            items.push(value);
        }
        tx.commit()
            .map_err(|error| err("管理笔记本地队列提交", error))?;
        if items.len() == 1
            && (args.get("bindingId").is_some()
                || args.get("sessionId").is_some()
                || args.get("noteId").is_some())
        {
            return Ok(items.remove(0));
        }
        Ok(
            json!({"items":items,"sent":false,"writeEnabled":false,"capability":production_capability(),"localSaved":true}),
        )
    }

    fn note_sync_reconcile_with(&self, args: &Value, adapter: &dyn Adapter) -> CoreResult<Value> {
        let (initial, lifecycle) = {
            let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|error| err("管理笔记核对恢复", error))?;
            let mut binding = one_binding(&tx, args)?;
            guard_binding(self, &tx, &binding)?;
            recover_sending(&tx, &mut binding)?;
            queue(&tx, text(&binding, "noteId"))?;
            binding = binding_row(&tx, text(&binding, "id"))?;
            let lifecycle = binding_lifecycle(&tx, &binding)?;
            tx.commit()
                .map_err(|error| err("管理笔记核对恢复提交", error))?;
            (binding, lifecycle)
        };
        let target = target(&initial)?;
        // Even after an uncertain create, this is exactly the original key and a GET only.
        let read = adapter.read(&target, &target.note_key, true);
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("管理笔记三方核对", error))?;
        let mut binding = binding_row(&tx, text(&initial, "id"))?;
        guard_binding(self, &tx, &binding)?;
        check_binding_lifecycle(&tx, &binding, &lifecycle)?;
        if binding["target"] != initial["target"] {
            return Err("管理笔记：核对期间目标变化，未采用旧响应。".into());
        }
        let local = local_note(&tx, text(&binding, "noteId"))?;
        let mut applied = false;
        let mut stale = false;
        let mut projection_id = None;
        let unknown = operations(&tx, text(&binding, "id"))?
            .into_iter()
            .find(|operation| matches!(text(operation, "state"), "unknown" | "sending"));
        match read {
            Err(message) => {
                binding["lastReadError"] = json!({"message":message,"at":now()});
                store_binding(&tx, &mut binding)?;
            }
            Ok(ReadResult::NotFound) => {
                binding["lastReadError"] = Value::Null;
                binding["lastNotFoundAt"] = json!(now());
                if let Some(mut operation) = unknown {
                    let mut readings = history(&operation, "reconciliationHistory")?;
                    readings.push(json!({"key":target.note_key,"result":"not-found","at":now()}));
                    operation["reconciliationHistory"] = json!(readings);
                    operation["state"] = json!("unknown");
                    operation["message"]=json!("原 key 当前未找到，仍无法证明原写入没有执行；保持结果待确认，不改 key、不重新创建。");
                    store_operation(&tx, &mut operation)?;
                } else if text(&binding["baseline"], "existence") == "present" {
                    record_conflict(
                        &mut binding,
                        &local,
                        &json!({"key":target.note_key,"notFound":true}),
                        "remote-deleted",
                        false,
                    )?;
                }
                store_binding(&tx, &mut binding)?;
            }
            Ok(ReadResult::Found(remote)) => {
                remote.verify(&target, &target.note_key, true)?;
                let mut snapshot = remote_snapshot(&remote, &range(&binding)?);
                if remote_is_stale(&binding, &snapshot) {
                    let mut ignored = history(&binding, "ignoredRemoteHistory")?;
                    ignored.push(json!({"remote":snapshot,"reason":"older-version","at":now()}));
                    binding["ignoredRemoteHistory"] = json!(ignored);
                    store_binding(&tx, &mut binding)?;
                    stale = true;
                } else if remote_version_inconsistent(&binding, &snapshot) {
                    record_conflict(
                        &mut binding,
                        &local,
                        &snapshot,
                        "inconsistent-remote-version",
                        false,
                    )?;
                    store_binding(&tx, &mut binding)?;
                } else if let Some(mut operation) = unknown {
                    if let Some(matched) = operation_matches(&operation, &binding, &remote) {
                        snapshot = matched;
                        applied = accept_operation(&tx, &mut binding, &mut operation, &snapshot)?;
                        if !applied {
                            record_conflict(
                                &mut binding,
                                &local,
                                &snapshot,
                                "old-operation-replay",
                                false,
                            )?;
                            store_binding(&tx, &mut binding)?;
                        }
                    } else {
                        let request = operation["request"].clone();
                        let confirmed_old = adapter.capability().linearizable_reads
                            && request["kind"] == "update"
                            && request["operationId"] == operation["id"]
                            && request["target"] == binding["target"]
                            && hash(request.to_string().as_bytes())
                                == text(&operation, "requestHash")
                            && snapshot["hash"] == request["expectedHash"]
                            && snapshot["version"] == request["expectedVersion"];
                        let mut readings = history(&operation, "reconciliationHistory")?;
                        readings.push(json!({"remote":snapshot,"confirmedUnchanged":confirmed_old,"at":now()}));
                        operation["reconciliationHistory"] = json!(readings);
                        if confirmed_old {
                            operation["state"] = json!("retryable");
                            operation["message"] = json!(
                                "已验证测试适配器读回原基线；下次显式测试运行可复用冻结请求重试。"
                            );
                        } else {
                            operation["state"] = json!("unknown");
                            let reason = if snapshot["hash"] == request["expectedHash"] {
                                "unknown-result-unverified"
                            } else {
                                "unknown-result-remote-changed"
                            };
                            record_conflict(&mut binding, &local, &snapshot, reason, false)?;
                        }
                        store_operation(&tx, &mut operation)?;
                        remember_remote(&mut binding, &snapshot)?;
                        store_binding(&tx, &mut binding)?;
                    }
                } else if text(&binding["baseline"], "existence") == "absent" {
                    // A marker or tag alone cannot prove ownership of a colliding reserved key.
                    record_conflict(
                        &mut binding,
                        &local,
                        &snapshot,
                        "reserved-key-exists",
                        false,
                    )?;
                    remember_remote(&mut binding, &snapshot)?;
                    store_binding(&tx, &mut binding)?;
                } else if snapshot["rangeValid"] != true || snapshot["lossless"] != true {
                    let reason = if snapshot["rangeValid"] != true {
                        "range-changed"
                    } else {
                        "rich-text-unrepresentable"
                    };
                    record_conflict(&mut binding, &local, &snapshot, reason, false)?;
                    remember_remote(&mut binding, &snapshot)?;
                    store_binding(&tx, &mut binding)?;
                } else {
                    let base = text(&binding["baseline"], "markdown");
                    let local_changed = text(&local, "markdown") != base;
                    let remote_changed = text(&snapshot, "markdown") != base;
                    remember_remote(&mut binding, &snapshot)?;
                    if binding["userPaused"] == true {
                        binding["pendingRemoteWhilePaused"] = snapshot.clone();
                        store_binding(&tx, &mut binding)?;
                    } else if local_changed
                        && remote_changed
                        && local["markdown"] != snapshot["markdown"]
                    {
                        record_conflict(&mut binding, &local, &snapshot, "both-changed", true)?;
                        store_binding(&tx, &mut binding)?;
                    } else if binding["conflict"].is_object() {
                        // Once surfaced, a conflict requires an explicit resolution, even if later edits converge.
                        record_conflict(&mut binding, &local, &snapshot, "both-changed", true)?;
                        store_binding(&tx, &mut binding)?;
                    } else {
                        binding["baseline"]["remote"] = snapshot.clone();
                        if remote_changed {
                            binding["baseline"]["markdown"] = snapshot["markdown"].clone();
                        }
                        store_binding(&tx, &mut binding)?;
                        if remote_changed && !local_changed {
                            self.note_sync_adopt(
                                &tx,
                                text(&binding, "noteId"),
                                text(&snapshot, "markdown"),
                            )?;
                            projection_id = Some(text(&binding, "noteId").to_string());
                            applied = true;
                        }
                        rebase_unsent(&tx, &binding, "remote-reconciliation")?;
                        queue(&tx, text(&binding, "noteId"))?;
                        binding = binding_row(&tx, text(&binding, "id"))?;
                    }
                }
            }
        }
        let mut value = view_binding(&tx, &binding)?;
        value["applied"] = json!(applied);
        value["stale"] = json!(stale);
        value["sent"] = json!(false);
        tx.commit()
            .map_err(|error| err("管理笔记三方核对提交", error))?;
        drop(db);
        if let Some(note_id) = projection_id {
            value["projection"] = self.project_note(&note_id).unwrap_or_else(
                |message| json!({"status":"failed","localSaved":true,"message":message}),
            );
        }
        Ok(value)
    }

    fn note_sync_adopt(&self, db: &Connection, note_id: &str, content: &str) -> CoreResult<()> {
        let previous = local_note(db, note_id)?;
        let session_id: Option<String> = db.query_row(
            "SELECT session_id FROM reading_notes WHERE note_id=?1", [note_id],
            |row| row.get(0),
        ).optional().map_err(|error| err("管理笔记本地归属", error))?;
        if let Some(session_id) = session_id {
            crate::local_lifecycle::assert_session_writable(db, &session_id)?;
        }
        db.execute(
            "UPDATE notes SET content=?1,updated_at=?2 WHERE id=?3",
            params![content, now(), note_id],
        )
        .map_err(|error| err("管理笔记采用正文", error))?;
        crate::note_projection::queue(db, note_id, Some(text(&previous, "markdown")), content)?;
        // This shared helper also protects an explicitly accepted remote/merged whole document.
        self.preserve_projected_note_edit(db, note_id)?;
        Ok(())
    }

    fn note_sync_resolve_with(&self, args: &Value, adapter: &dyn Adapter) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("管理笔记：冲突处理需要明确确认所采用的版本。".into());
        }
        let operation_id = required_id(args, "operationId")?;
        let payload = resolution_payload(args)?;
        let payload_hash = hash(payload.to_string().as_bytes());
        let (initial, lifecycle) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let binding = one_binding(&db, args)?;
            guard_binding(self, &db, &binding)?;
            if let Some(receipt) = history(&binding, "resolutionHistory")?
                .into_iter()
                .find(|receipt| text(receipt, "operationId") == operation_id)
            {
                if text(&receipt, "payloadHash") != payload_hash {
                    return Err("管理笔记：同一处理 operationId 的内容不同，未重写原回执。".into());
                }
                let mut value = view_binding(&db, &binding)?;
                let invalidated = value["local"]["hash"] != receipt["resultLocalHash"]
                    || binding["conflict"].is_object();
                value["resolution"] = receipt;
                value["reused"] = json!(true);
                value["resolved"] = json!(!invalidated);
                value["operationResolved"] = json!(true);
                value["invalidated"] = json!(invalidated);
                return Ok(value);
            }
            check_binding_revision(&binding, args, true)?;
            if !binding["conflict"].is_object()
                || binding["conflict"]["id"] != payload["conflictId"]
            {
                return Err("管理笔记：指定冲突已变化或已经处理，请重新读取。".into());
            }
            if binding["conflict"]["resolvable"] != true {
                return Err(
                    "管理笔记：当前范围、富文本或未知结果尚不能可靠处理；双方原文保留并继续暂停。"
                        .into(),
                );
            }
            if operations(&db, text(&binding, "id"))?
                .iter()
                .any(|operation| pending(operation) && operation["frozen"] == true)
            {
                return Err(
                    "管理笔记：仍有已发送操作的结果待核对，不能用新处理替代原结果。".into(),
                );
            }
            let lifecycle = binding_lifecycle(&db, &binding)?;
            (binding, lifecycle)
        };
        let target = target(&initial)?;
        let remote = match adapter.read(&target, &target.note_key, true)? {
            ReadResult::Found(remote) => {
                remote.verify(&target, &target.note_key, true)?;
                remote
            }
            ReadResult::NotFound => {
                return Err("管理笔记：远端对象已删除，未复用旧范围处理。".into())
            }
        };
        let snapshot = remote_snapshot(&remote, &range(&initial)?);
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("管理笔记冲突处理事务", error))?;
        let mut binding = binding_row(&tx, text(&initial, "id"))?;
        guard_binding(self, &tx, &binding)?;
        check_binding_lifecycle(&tx, &binding, &lifecycle)?;
        check_binding_revision(&binding, args, true)?;
        let local = local_note(&tx, text(&binding, "noteId"))?;
        let conflict = binding["conflict"].clone();
        if conflict["id"] != payload["conflictId"]
            || conflict["resolvable"] != true
            || local["hash"] != payload["expectedLocalHash"]
            || conflict["local"]["hash"] != local["hash"]
            || snapshot["hash"] != payload["expectedRemoteHash"]
            || conflict["remote"]["hash"] != snapshot["hash"]
            || conflict["remote"]["version"] != snapshot["version"]
            || snapshot["rangeValid"] != true
            || snapshot["lossless"] != true
            || remote_is_stale(&binding, &snapshot)
        {
            return Err(
                "管理笔记：本地正文、远端版本或管理范围已再次变化，请核对新版本；原冲突仍保留。"
                    .into(),
            );
        }
        let content = match text(args, "resolution") {
            "local" => text(&local, "markdown").to_string(),
            "remote" => text(&snapshot, "markdown").to_string(),
            "merge" => text(&payload, "content").to_string(),
            _ => unreachable!(),
        };
        let mut resolutions = history(&binding, "resolutionHistory")?;
        let receipt = json!({
            "operationId":operation_id,"payloadHash":payload_hash,"payload":payload,"conflict":conflict,
            "resultLocalMarkdown":content,"resultLocalHash":hash(content.as_bytes()),"completedAt":now()
        });
        resolutions.push(receipt.clone());
        binding["resolutionHistory"] = json!(resolutions);
        binding["conflict"] = Value::Null;
        set_pause(&mut binding, "");
        binding["baseline"]["markdown"] = snapshot["markdown"].clone();
        binding["baseline"]["remote"] = snapshot.clone();
        remember_remote(&mut binding, &snapshot)?;
        supersede_unsent(&tx, text(&binding, "id"), operation_id)?;
        // Force this explicit result through the common queue exactly once, including an unchanged local choice.
        binding["lastQueuedHash"] = Value::Null;
        store_binding(&tx, &mut binding)?;
        if content != text(&local, "markdown") {
            self.note_sync_adopt(&tx, text(&binding, "noteId"), &content)?;
        } else {
            self.preserve_projected_note_edit(&tx, text(&binding, "noteId"))?;
        }
        // The projection hook may already have advanced this binding; never restore the older in-memory counter.
        queue(&tx, text(&binding, "noteId"))?;
        binding = binding_row(&tx, text(&binding, "id"))?;
        let mut value = view_binding(&tx, &binding)?;
        value["resolution"] = receipt;
        value["reused"] = json!(false);
        value["resolved"] = json!(true);
        value["operationResolved"] = json!(true);
        value["sent"] = json!(false);
        tx.commit()
            .map_err(|error| err("管理笔记冲突处理提交", error))?;
        drop(db);
        value["projection"] = self.project_note(text(&initial, "noteId")).unwrap_or_else(
            |message| json!({"status":"failed","localSaved":true,"message":message}),
        );
        Ok(value)
    }
}

// The sending algorithm is compiled only into Rust tests. A production build cannot select it.
#[cfg(test)]
struct ActiveSend(String);

#[cfg(test)]
impl ActiveSend {
    fn new(operation_id: &str) -> CoreResult<Self> {
        let mut active = active_operations()
            .lock()
            .map_err(|_| "管理笔记测试发送锁失效")?;
        if !active.insert(operation_id.to_string()) {
            return Err("管理笔记：同一操作已有发送所有者。".into());
        }
        Ok(Self(operation_id.into()))
    }
}

#[cfg(test)]
impl Drop for ActiveSend {
    fn drop(&mut self) {
        if let Ok(mut active) = active_operations().lock() {
            active.remove(&self.0);
        }
    }
}

#[cfg(test)]
impl Core {
    fn note_sync_test_run(&self, args: &Value, adapter: &dyn Adapter) -> CoreResult<Value> {
        use zotero_managed::{render, replace, Region, SendRequest};
        let capability = adapter.capability();
        if !capability.write_enabled
            || !capability.atomic_update
            || !capability.create_only
            || !capability.linearizable_reads
        {
            return self.note_sync_run(args);
        }
        let (initial, candidate) = {
            let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|error| err("管理笔记测试队列", error))?;
            let mut binding = one_binding(&tx, args)?;
            guard_binding(self, &tx, &binding)?;
            recover_sending(&tx, &mut binding)?;
            queue(&tx, text(&binding, "noteId"))?;
            binding = binding_row(&tx, text(&binding, "id"))?;
            let candidate = operations(&tx, text(&binding, "id"))?
                .into_iter()
                .find(pending);
            if paused(&binding) || candidate.is_none() {
                let mut value = view_binding(&tx, &binding)?;
                value["sent"] = json!(false);
                tx.commit()
                    .map_err(|error| err("管理笔记测试队列提交", error))?;
                return Ok(value);
            }
            tx.commit()
                .map_err(|error| err("管理笔记测试队列提交", error))?;
            (binding, candidate.unwrap())
        };
        if matches!(text(&candidate, "state"), "unknown" | "sending") {
            // Reconcile never posts, including a 404 after an uncertain create.
            return self.note_sync_reconcile_with(args, adapter);
        }
        let target = target(&initial)?;
        let preflight = if candidate["frozen"] == true {
            None
        } else {
            Some(adapter.read(&target, &target.note_key, true)?)
        };
        let (operation_id, attempt_id, request, _active) = {
            let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|error| err("管理笔记冻结测试请求", error))?;
            let mut binding = binding_row(&tx, text(&initial, "id"))?;
            guard_binding(self, &tx, &binding)?;
            let mut operation = operation_row(&tx, text(&candidate, "id"))?;
            if paused(&binding)
                || operation["state"] != candidate["state"]
                || operation["localHash"] != candidate["localHash"]
            {
                let mut value = view_binding(&tx, &binding)?;
                value["sent"] = json!(false);
                value["stale"] = json!(true);
                tx.commit()
                    .map_err(|error| err("管理笔记冻结测试提交", error))?;
                return Ok(value);
            }
            let request = if operation["frozen"] == true {
                let request: SendRequest = serde_json::from_value(operation["request"].clone())
                    .map_err(|error| err("管理笔记冻结请求", error))?;
                if request.target != target
                    || request.operation_id != text(&operation, "id")
                    || hash(operation["request"].to_string().as_bytes())
                        != text(&operation, "requestHash")
                {
                    return Err("管理笔记：冻结请求身份或内容变化，未发送。".into());
                }
                request
            } else {
                let managed = range(&binding)?;
                let (region, expected_version, expected_hash, kind) = match preflight.unwrap() {
                    ReadResult::NotFound if text(&binding["baseline"], "existence") == "absent" => {
                        (
                            Region {
                                prefix: String::new(),
                                html: String::new(),
                                suffix: String::new(),
                            },
                            None,
                            hash(b""),
                            "create",
                        )
                    }
                    ReadResult::NotFound => {
                        let local = local_note(&tx, text(&binding, "noteId"))?;
                        record_conflict(
                            &mut binding,
                            &local,
                            &json!({"key":target.note_key,"notFound":true}),
                            "remote-deleted",
                            false,
                        )?;
                        store_binding(&tx, &mut binding)?;
                        let mut value = view_binding(&tx, &binding)?;
                        value["sent"] = json!(false);
                        tx.commit()
                            .map_err(|error| err("管理笔记冻结测试提交", error))?;
                        return Ok(value);
                    }
                    ReadResult::Found(remote) => {
                        remote.verify(&target, &target.note_key, true)?;
                        let snapshot = remote_snapshot(&remote, &managed);
                        let local = local_note(&tx, text(&binding, "noteId"))?;
                        let reason = if text(&binding["baseline"], "existence") == "absent" {
                            Some(("reserved-key-exists", false))
                        } else if remote_is_stale(&binding, &snapshot) {
                            Some(("older-preflight-version", false))
                        } else if remote_version_inconsistent(&binding, &snapshot) {
                            Some(("inconsistent-remote-version", false))
                        } else if snapshot["rangeValid"] != true {
                            Some(("range-changed", false))
                        } else if snapshot["lossless"] != true {
                            Some(("rich-text-unrepresentable", false))
                        } else if snapshot["markdown"] != binding["baseline"]["markdown"]
                            && snapshot["markdown"] != local["markdown"]
                        {
                            Some(("both-changed", true))
                        } else {
                            None
                        };
                        if let Some((reason, resolvable)) = reason {
                            record_conflict(&mut binding, &local, &snapshot, reason, resolvable)?;
                            if !remote_is_stale(&binding, &snapshot) {
                                remember_remote(&mut binding, &snapshot)?;
                            }
                            store_binding(&tx, &mut binding)?;
                            let mut value = view_binding(&tx, &binding)?;
                            value["sent"] = json!(false);
                            tx.commit()
                                .map_err(|error| err("管理笔记冻结测试提交", error))?;
                            return Ok(value);
                        }
                        if snapshot["markdown"] == local["markdown"] {
                            binding["baseline"]["markdown"] = local["markdown"].clone();
                            binding["baseline"]["remote"] = snapshot.clone();
                            remember_remote(&mut binding, &snapshot)?;
                            rebase_unsent(&tx, &binding, "already-in-sync")?;
                            store_binding(&tx, &mut binding)?;
                            let mut value = view_binding(&tx, &binding)?;
                            value["sent"] = json!(false);
                            tx.commit()
                                .map_err(|error| err("管理笔记冻结测试提交", error))?;
                            return Ok(value);
                        }
                        remember_remote(&mut binding, &snapshot)?;
                        (
                            locate(&remote.html, &managed)?,
                            Some(remote.version),
                            hash(remote.html.as_bytes()),
                            "update",
                        )
                    }
                };
                let region_html = render(
                    text(&operation, "localMarkdown"),
                    text(&operation, "id"),
                    operation["revision"].as_u64().unwrap(),
                );
                let request = SendRequest {
                    operation_id: text(&operation, "id").into(),
                    revision: operation["revision"].as_u64().unwrap(),
                    target: target.clone(),
                    kind: kind.into(),
                    expected_version,
                    expected_hash,
                    html: replace(&region, &managed, &region_html),
                    region_html,
                };
                if request.html.len() > MAX_NOTE_BYTES {
                    return Err("管理笔记：完整 HTML 超过 5MB，未截断发送。".into());
                }
                operation["intent"]["kind"] = json!(kind);
                operation["request"] = json!(request);
                operation["requestHash"] = json!(hash(operation["request"].to_string().as_bytes()));
                operation["frozen"] = json!(true);
                operation["frozenAt"] = json!(now());
                request
            };
            let operation_id = text(&operation, "id").to_string();
            let active = ActiveSend::new(&operation_id)?;
            let mut attempts = history(&operation, "attempts")?;
            let attempt_id = format!(
                "sync-attempt-{}",
                &hash(format!("{operation_id}:{}", attempts.len() + 1).as_bytes())[..24]
            );
            attempts.push(json!({"id":attempt_id,"number":attempts.len()+1,"operationId":operation_id,"target":target,"noteKey":target.note_key,"requestHash":operation["requestHash"],"startedAt":now(),"outcome":"sending"}));
            operation["attempts"] = json!(attempts);
            operation["state"] = json!("sending");
            store_operation(&tx, &mut operation)?;
            store_binding(&tx, &mut binding)?;
            tx.commit()
                .map_err(|error| err("管理笔记冻结测试提交", error))?;
            (operation_id, attempt_id, request, active)
        };
        let outcome = adapter.commit(&request);
        self.note_sync_test_apply(&operation_id, &attempt_id, outcome)
    }

    fn note_sync_test_apply(
        &self,
        operation_id: &str,
        attempt_id: &str,
        outcome: zotero_managed::SendOutcome,
    ) -> CoreResult<Value> {
        use zotero_managed::SendOutcome;
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("管理笔记测试回执", error))?;
        let mut operation = operation_row(&tx, operation_id)?;
        let mut binding = binding_row(&tx, text(&operation, "bindingId"))?;
        let mut attempts = history(&operation, "attempts")?;
        if text(&operation, "state") != "sending"
            || attempts
                .last()
                .is_none_or(|attempt| text(attempt, "id") != attempt_id)
        {
            let mut value = view_binding(&tx, &binding)?;
            value["applied"] = json!(false);
            value["reused"] = json!(true);
            tx.commit()
                .map_err(|error| err("管理笔记测试回执提交", error))?;
            return Ok(value);
        }
        guard_binding(self, &tx, &binding)?;
        let target = target(&binding)?;
        let local = local_note(&tx, text(&binding, "noteId"))?;
        let attempt = attempts.last_mut().unwrap();
        attempt["completedAt"] = json!(now());
        let mut accepted = None;
        let mut applied = false;
        match outcome {
            SendOutcome::Applied(remote) => {
                remote.verify(&target, &target.note_key, true)?;
                let owned = ManagedRange::new(range(&binding)?.id, None);
                let snapshot = remote_snapshot(&remote, &owned);
                attempt["remote"] = snapshot.clone();
                if remote_is_stale(&binding, &snapshot)
                    || remote_version_inconsistent(&binding, &snapshot)
                {
                    attempt["outcome"] = json!("stale-response");
                    operation["state"] = json!("unknown");
                    let mut ignored = history(&binding, "ignoredRemoteHistory")?;
                    ignored.push(json!({"remote":snapshot,"operationId":operation_id,"attemptId":attempt_id,"reason":"stale-write-response","at":now()}));
                    binding["ignoredRemoteHistory"] = json!(ignored);
                } else if operation_matches(&operation, &binding, &remote).is_some() {
                    attempt["outcome"] = json!("completed");
                    accepted = Some(snapshot);
                } else {
                    attempt["outcome"] = json!("unverified-response");
                    operation["state"] = json!("unknown");
                    record_conflict(
                        &mut binding,
                        &local,
                        &snapshot,
                        "write-response-mismatch",
                        false,
                    )?;
                    remember_remote(&mut binding, &snapshot)?;
                }
            }
            SendOutcome::PreconditionFailed(remote) => {
                remote.verify(&target, &target.note_key, true)?;
                let snapshot = remote_snapshot(&remote, &range(&binding)?);
                attempt["outcome"] = json!("precondition-failed");
                attempt["remote"] = snapshot.clone();
                operation["state"] = json!("rejected");
                operation["rejectedReason"] = json!("atomic-precondition-failed");
                if !remote_is_stale(&binding, &snapshot) {
                    let resolvable = snapshot["rangeValid"] == true && snapshot["lossless"] == true;
                    record_conflict(&mut binding, &local, &snapshot, "both-changed", resolvable)?;
                    remember_remote(&mut binding, &snapshot)?;
                }
            }
            SendOutcome::Unknown(message) => {
                attempt["outcome"] = json!("unknown");
                attempt["message"] = json!(message);
                operation["state"] = json!("unknown");
            }
            SendOutcome::Rejected(message) => {
                attempt["outcome"] = json!("rejected-before-write");
                attempt["message"] = json!(message);
                operation["state"] = json!("retryable");
            }
        }
        operation["attempts"] = json!(attempts);
        if let Some(snapshot) = accepted {
            applied = accept_operation(&tx, &mut binding, &mut operation, &snapshot)?;
            if !applied {
                operation["state"] = json!("unknown");
                record_conflict(
                    &mut binding,
                    &local,
                    &snapshot,
                    "old-operation-replay",
                    false,
                )?;
                store_operation(&tx, &mut operation)?;
                store_binding(&tx, &mut binding)?;
            }
        } else {
            store_operation(&tx, &mut operation)?;
            store_binding(&tx, &mut binding)?;
        }
        let mut value = view_binding(&tx, &binding)?;
        value["applied"] = json!(applied);
        value["sent"] = json!(true);
        value["testTransport"] = json!(true);
        tx.commit()
            .map_err(|error| err("管理笔记测试回执提交", error))?;
        Ok(value)
    }
}
