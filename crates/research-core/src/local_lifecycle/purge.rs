//! Confirmed local erasure. The journal keeps identities and a fixed file manifest, never bodies.
use super::{ensure_session_idle, required_id};
use crate::managed_files::{self, EntryKind};
use crate::{err, hash, now, text, Core, CoreResult};
use rusqlite::{params, types::ValueRef, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{collections::BTreeSet, fs, path::PathBuf};

pub(super) const STATE_KEY: &str = "_localLifecyclePurgeV1";

pub(crate) fn internal_setting(key: &str) -> bool {
    key.starts_with("_localLifecycle")
}

fn state(db: &Connection) -> CoreResult<Value> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [STATE_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| err("永久删除状态", error))?;
    let value = match raw {
        Some(raw) => serde_json::from_str(&raw).map_err(|error| err("永久删除状态格式", error))?,
        None => json!({"version":1,"workspaceId":null,"tombstones":{},"operations":{}}),
    };
    if value["version"] != 1
        || !value["tombstones"].is_object()
        || !value["operations"].is_object()
        || value.get("workspaceId").is_none()
        || !value["workspaceId"].is_null()
            && !value["workspaceId"]
                .as_str()
                .is_some_and(crate::workspaces::valid_workspace_id)
    {
        return Err("永久删除状态较新或损坏，未覆盖原记录。".into());
    }
    Ok(value)
}

fn save_state(db: &Connection, value: &Value) -> CoreResult<()> {
    db.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at", params![STATE_KEY,value.to_string(),now()]).map_err(|error| err("永久删除状态提交", error))?;
    Ok(())
}

pub(super) fn tombstone(db: &Connection, kind: &str, object_id: &str) -> CoreResult<Option<Value>> {
    Ok(state(db)?["tombstones"]
        .get(format!("{kind}:{object_id}"))
        .cloned())
}

fn workspace(core: &Core, args: &Value) -> CoreResult<String> {
    let workspace = crate::workspace_descriptor(&core.paths)["id"]
        .as_str()
        .ok_or("永久删除缺少工作区身份。")?
        .to_string();
    if text(args, "workspaceId") != workspace {
        return Err("永久删除请求属于另一工作区，未处理记录或文件。".into());
    }
    Ok(workspace)
}

fn check_state_workspace(value: &Value, workspace: &str) -> CoreResult<()> {
    if !value["workspaceId"].is_null() && value["workspaceId"] != workspace {
        return Err("永久删除状态与当前工作区身份不一致，原记录保留。".into());
    }
    Ok(())
}

fn ids(args: &Value) -> CoreResult<Vec<String>> {
    let values = args["trashIds"]
        .as_array()
        .filter(|values| !values.is_empty() && values.len() <= 10_000)
        .ok_or("请选择固定的回收记录列表，最多 10000 项。")?;
    let mut ids = BTreeSet::new();
    for value in values {
        let value = value
            .as_str()
            .filter(|id| crate::reading::valid_id(id))
            .ok_or("回收记录标识无效。")?;
        if !ids.insert(value.to_string()) {
            return Err("回收记录列表包含重复标识，请重新预览。".into());
        }
    }
    Ok(ids.into_iter().collect())
}

fn records(db: &Connection, selected: &[String]) -> CoreResult<Vec<Value>> {
    let mut records = Vec::new();
    for id in selected {
        let raw: Option<String> = db
            .query_row(
                "SELECT data FROM local_trash WHERE id=?1 AND restored_at IS NULL",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| err("永久删除回收范围", error))?;
        let value: Value =
            serde_json::from_str(&raw.ok_or("回收记录已恢复、删除或不存在，请重新预览。")?)
                .map_err(|error| err("永久删除回收内容", error))?;
        if text(&value, "id") != id
            || !["note", "session", "project"].contains(&text(&value, "kind"))
            || !crate::reading::valid_id(text(&value, "objectId"))
        {
            return Err("回收记录内容与身份不一致，未删除。".into());
        }
        records.push(value);
    }
    Ok(records)
}

fn row_signature(
    db: &Connection,
    table: &str,
    predicate: &str,
    notes: &str,
    sessions: &str,
    projects: &str,
) -> CoreResult<Value> {
    let sql = format!("SELECT * FROM {table} WHERE {predicate} ORDER BY rowid");
    let mut statement = db
        .prepare(&sql)
        .map_err(|error| err("永久删除关联范围", error))?;
    let columns = statement.column_count();
    let mut rows = statement
        .query(params![notes, sessions, projects])
        .map_err(|error| err("永久删除关联读取", error))?;
    let mut encoded = Vec::new();
    while let Some(row) = rows
        .next()
        .map_err(|error| err("永久删除关联记录", error))?
    {
        let mut cells = Vec::new();
        for column in 0..columns {
            cells.push(
                match row
                    .get_ref(column)
                    .map_err(|error| err("永久删除关联字段", error))?
                {
                    ValueRef::Null => json!(["null"]),
                    ValueRef::Integer(value) => json!(["integer", value]),
                    ValueRef::Real(value) => json!(["real", value]),
                    ValueRef::Text(value) => json!(["text", String::from_utf8_lossy(value)]),
                    ValueRef::Blob(value) => json!(["blob", hash(value)]),
                },
            );
        }
        encoded.push(cells);
    }
    Ok(
        json!({"table":table,"count":encoded.len(),"fingerprint":hash(&serde_json::to_vec(&encoded).map_err(|error|err("永久删除关联摘要",error))?)}),
    )
}

const N: &str = "SELECT value FROM json_each(?1)";
const S: &str = "SELECT value FROM json_each(?2)";
const P: &str = "SELECT value FROM json_each(?3)";

fn deletion_queries() -> Vec<(&'static str, String)> {
    let binding = format!("note_id IN ({N}) OR session_id IN ({S})");
    vec![
        ("note_sync_operations",format!("binding_id IN (SELECT id FROM note_sync_bindings WHERE {binding}) AND ?3 IS NOT NULL")),
        ("note_sync_bindings",format!("({binding}) AND ?3 IS NOT NULL")),
        ("reading_events",format!("attempt_id IN (SELECT id FROM reading_attempts WHERE session_id IN ({S})) AND ?1 IS NOT NULL AND ?3 IS NOT NULL")),
        ("reading_attempts",format!("session_id IN ({S}) AND ?1 IS NOT NULL AND ?3 IS NOT NULL")),
        ("reading_messages",format!("session_id IN ({S}) AND ?1 IS NOT NULL AND ?3 IS NOT NULL")),
        ("reading_notes",format!("(note_id IN ({N}) OR session_id IN ({S})) AND ?3 IS NOT NULL")),
        ("note_projections",format!("note_id IN ({N}) AND ?2 IS NOT NULL AND ?3 IS NOT NULL")),
        ("notes",format!("id IN ({N}) AND ?2 IS NOT NULL AND ?3 IS NOT NULL")),
        ("agent_sessions",format!("id IN ({S}) AND ?1 IS NOT NULL AND ?3 IS NOT NULL")),
        ("project_knowledge_versions",format!("project_id IN ({P}) AND ?1 IS NOT NULL AND ?2 IS NOT NULL")),
        ("project_knowledge_files",format!("project_id IN ({P}) AND ?1 IS NOT NULL AND ?2 IS NOT NULL")),
        ("projects",format!("id IN ({P}) AND ?1 IS NOT NULL AND ?2 IS NOT NULL")),
        ("local_trash",format!("((kind='note' AND object_id IN ({N})) OR (kind='session' AND object_id IN ({S})) OR (kind='project' AND object_id IN ({P})))")),
    ]
}

fn filtered_ids(value: &mut Value, field: &str, deleted: &BTreeSet<String>) {
    if let Some(items) = value.get_mut(field).and_then(Value::as_array_mut) {
        items.retain(|item| !item.as_str().is_some_and(|id| deleted.contains(id)));
    }
}

fn redacted_trash(
    mut value: Value,
    notes: &BTreeSet<String>,
    sessions: &BTreeSet<String>,
    trash_ids: &BTreeSet<String>,
    bindings: &BTreeSet<String>,
) -> Value {
    if let Some(snapshot) = value.get_mut("snapshot") {
        if let Some(session) = snapshot.get_mut("session") {
            if notes.contains(text(session, "noteId")) {
                session["noteId"] = Value::Null;
            }
        }
        if let Some(project) = snapshot.get_mut("project") {
            filtered_ids(project, "noteIds", notes);
            filtered_ids(project, "sessionIds", sessions);
        }
        for key in ["managedNotes", "managedBindings", "syncBindings"] {
            if let Some(items) = snapshot.get_mut(key).and_then(Value::as_array_mut) {
                items.retain(|item| {
                    !notes.contains(text(item, "noteId"))
                        && !sessions.contains(text(item, "sessionId"))
                });
            }
        }
        if let Some(items) = snapshot
            .get_mut("syncOperations")
            .and_then(Value::as_array_mut)
        {
            items.retain(|item| !bindings.contains(text(item, "bindingId")));
        }
    }
    if trash_ids.contains(text(&value, "noteTrashId")) {
        value["noteTrashId"] = Value::Null;
        value["noteRetained"] = json!(false);
    }
    value
}

fn references(value: &Value, tree: &str) -> bool {
    match value {
        Value::String(value) => value
            .replace('\\', "/")
            .to_lowercase()
            .contains(&tree.to_lowercase()),
        Value::Array(items) => items.iter().any(|item| references(item, tree)),
        Value::Object(items) => items.values().any(|item| references(item, tree)),
        _ => false,
    }
}

fn independent_reference(
    db: &Connection,
    tree: &str,
    excluded_notes: &BTreeSet<String>,
    excluded_sessions: &BTreeSet<String>,
    excluded_projects: &BTreeSet<String>,
) -> CoreResult<bool> {
    let mut statement = db
        .prepare("SELECT id,content FROM notes")
        .map_err(|error| err("永久删除独立笔记引用", error))?;
    for row in statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| err("永久删除独立笔记引用", error))?
    {
        let (id, content) = row.map_err(|error| err("永久删除独立笔记引用", error))?;
        if !excluded_notes.contains(&id) && references(&json!(content), tree) {
            return Ok(true);
        }
    }
    let mut statement = db
        .prepare("SELECT kind,object_id,data FROM local_trash")
        .map_err(|error| err("永久删除保留快照引用", error))?;
    for row in statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|error| err("永久删除保留快照引用", error))?
    {
        let (kind, id, raw) = row.map_err(|error| err("永久删除保留快照引用", error))?;
        if kind == "note" && excluded_notes.contains(&id)
            || kind == "session" && excluded_sessions.contains(&id)
            || kind == "project" && excluded_projects.contains(&id)
        {
            continue;
        }
        let value =
            serde_json::from_str(&raw).map_err(|error| err("永久删除保留快照引用格式", error))?;
        if references(&value, tree) {
            return Ok(true);
        }
    }
    for table in [
        "model_runs",
        "journal_club_runs",
        "context_analysis_runs",
        "summary_runs",
        "summaries",
        "agent_sessions",
    ] {
        let exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |row| row.get(0),
            )
            .map_err(|error| err("永久删除保留引用", error))?;
        if !exists {
            continue;
        }
        let mut statement = db
            .prepare(&format!("SELECT data FROM {table}"))
            .map_err(|error| err("永久删除历史引用", error))?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| err("永久删除历史引用", error))?;
        for raw in rows {
            let value: Value =
                serde_json::from_str(&raw.map_err(|error| err("永久删除历史引用", error))?)
                    .map_err(|error| err("永久删除历史内容格式", error))?;
            if table == "agent_sessions" && excluded_sessions.contains(text(&value, "id")) {
                continue;
            }
            if references(&value, tree) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn file_path(core: &Core, file: &Value) -> CoreResult<PathBuf> {
    let relative = text(file, "relativePath");
    let path = managed_files::safe_relative_path(relative)?;
    if relative == "." {
        return Err("永久删除文件不能指向受管根目录。".into());
    }
    let root = match text(file, "root") {
        "notes" => {
            if relative != format!("{}.md", text(file, "ownerId")) || text(file, "kind") != "file" {
                return Err("笔记文件归属不一致。".into());
            }
            core.paths.notes()
        }
        "vault" => {
            let expected = format!(
                "projects/{}/knowledge/{}/{}/content",
                text(file, "ownerId"),
                text(file, "fileId"),
                text(file, "version")
            );
            if text(file, "treeRoot") != expected
                || !(relative == expected || relative.starts_with(&(expected + "/")))
            {
                return Err("项目资料文件归属不一致。".into());
            }
            core.paths.vault_dir.clone()
        }
        _ => return Err("永久删除文件根目录无效。".into()),
    };
    let path = root.join(path);
    managed_files::reject_reparse(&path)?;
    Ok(path)
}

fn shared_file(
    db: &Connection,
    file: &Value,
    excluded_projects: &BTreeSet<String>,
    excluded_sessions: &BTreeSet<String>,
    excluded_notes: &BTreeSet<String>,
) -> CoreResult<bool> {
    if text(file, "root") != "vault" {
        return Ok(false);
    }
    let tree = text(file, "treeRoot");
    for retained in crate::retained_managed_trees(db)? {
        if retained.domain == "projects" && excluded_projects.contains(&retained.owner_id) {
            continue;
        }
        if retained.relative_root == tree
            || retained
                .relative_root
                .starts_with(&(tree.to_string() + "/"))
            || tree.starts_with(&(retained.relative_root + "/"))
        {
            return Ok(true);
        }
    }
    independent_reference(
        db,
        tree,
        excluded_notes,
        excluded_sessions,
        excluded_projects,
    )
}

fn inspect_file(core: &Core, file: &Value) -> (String, String, Value) {
    let path = match file_path(core, file) {
        Ok(path) => path,
        Err(message) => return ("pending".into(), message, Value::Null),
    };
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return ("missing".into(), "文件已经不存在。".into(), Value::Null)
        }
        Err(error) => return ("pending".into(), err("清理文件检查", error), Value::Null),
    };
    if text(file, "kind") == "directory" {
        return if metadata.is_dir() {
            ("delete".into(), String::new(), json!({"directory":true}))
        } else {
            (
                "pending".into(),
                "受管目录类型已变化，保留当前文件。".into(),
                Value::Null,
            )
        };
    }
    if !metadata.is_file() {
        return (
            "pending".into(),
            "受管文件类型已变化，保留当前路径。".into(),
            Value::Null,
        );
    }
    let actual = match managed_files::file_hash(&path) {
        Ok(hash) => hash,
        Err(message) => return ("pending".into(), message, Value::Null),
    };
    let identity = json!({"bytes":metadata.len(),"sha256":actual});
    if actual != text(file, "sha256")
        || metadata.len() != file["bytes"].as_u64().unwrap_or(u64::MAX)
    {
        return (
            "pending".into(),
            "文件含有未确认的独立修改，数据库可删除，文件保留待处理。".into(),
            identity,
        );
    }
    ("delete".into(), String::new(), identity)
}

fn remove_confirmed(path: &std::path::Path, manifest: &Value) -> CoreResult<()> {
    managed_files::reject_reparse(path)?;
    #[cfg(windows)]
    {
        use sha2::{Digest, Sha256};
        use std::{
            io::Read,
            os::windows::{
                fs::{MetadataExt, OpenOptionsExt},
                io::AsRawHandle,
            },
        };
        use windows_sys::Win32::Storage::FileSystem::{
            FileDispositionInfo, SetFileInformationByHandle, DELETE, FILE_DISPOSITION_INFO,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ,
        };
        let directory = manifest["kind"] == "directory";
        #[cfg(test)]
        test_phase("before_delete_ancestor_pinning");
        // Open each parent itself from the volume root. A pinned parent cannot be
        // renamed while the next component is opened and checked for reparse points.
        let (path, _ancestors, expected) = pin_delete_ancestors(path)?;
        #[cfg(test)]
        test_phase("after_delete_ancestors_pinned");
        let access = DELETE
            | if directory {
                FILE_READ_ATTRIBUTES
            } else {
                0x80000000
            };
        // Deny writes and path replacement for the entire verification/deletion interval.
        let mut handle = fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)
            .map_err(|error| err("锁定已确认文件", error))?;
        #[cfg(test)]
        test_phase("after_delete_file_open");
        verify_delete_handle_path(&handle, &expected)?;
        let metadata = handle
            .metadata()
            .map_err(|error| err("核验删除句柄", error))?;
        if metadata.file_attributes() & 0x400 != 0
            || directory != metadata.is_dir()
            || !directory && !metadata.is_file()
        {
            return Err("删除句柄类型变化或指向重解析点，原路径保留。".into());
        }
        if !directory {
            let mut digest = Sha256::new();
            let mut buffer = [0u8; 65536];
            loop {
                let count = handle
                    .read(&mut buffer)
                    .map_err(|error| err("核验删除文件内容", error))?;
                if count == 0 {
                    break;
                }
                digest.update(&buffer[..count]);
            }
            if metadata.len() != manifest["bytes"].as_u64().unwrap_or(u64::MAX)
                || format!("{:x}", digest.finalize()) != text(manifest, "sha256")
            {
                return Err("文件在确认后变化，保留当前内容。".into());
            }
        }
        managed_files::reject_reparse(&path)?;
        verify_delete_handle_path(&handle, &expected)?;
        #[cfg(test)]
        test_phase("after_file_handle_verified");
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // Mark the exact verified handle. Closing it removes only that file or empty directory.
        if unsafe {
            SetFileInformationByHandle(
                handle.as_raw_handle(),
                FileDispositionInfo,
                (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        } == 0
        {
            return Err(err("删除已核验文件句柄", std::io::Error::last_os_error()));
        }
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        if manifest["kind"] == "directory" {
            fs::remove_dir(path).map_err(|error| err("删除已确认空目录", error))
        } else {
            if managed_files::file_hash(path)? != text(manifest, "sha256")
                || fs::metadata(path)
                    .map_err(|error| err("核验删除文件大小", error))?
                    .len()
                    != manifest["bytes"].as_u64().unwrap_or(u64::MAX)
            {
                return Err("文件在确认后变化，保留当前内容。".into());
            }
            managed_files::reject_reparse(path)?;
            fs::remove_file(path).map_err(|error| err("删除已确认文件", error))
        }
    }
}

#[cfg(windows)]
fn pin_delete_ancestors(path: &std::path::Path) -> CoreResult<(PathBuf, Vec<fs::File>, PathBuf)> {
    use std::{
        os::windows::fs::{MetadataExt, OpenOptionsExt},
        path::Component,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let absolute = std::path::absolute(path).map_err(|error| err("解析删除绝对路径", error))?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err("删除路径越过卷根目录。".into());
                }
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    let mut parents = normalized
        .parent()
        .ok_or("删除路径缺少父目录。")?
        .ancestors()
        .collect::<Vec<_>>();
    parents.reverse();
    let mut handles = Vec::new();
    let mut expected: Option<PathBuf> = None;
    for parent in parents {
        let handle = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(parent)
            .map_err(|error| err("锁定删除祖先目录", error))?;
        let metadata = handle
            .metadata()
            .map_err(|error| err("核验删除祖先句柄", error))?;
        if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
            return Err("删除祖先目录类型变化或指向重解析点，原文件保留。".into());
        }
        // Derive the chain from the volume-root handle, then check every opened
        // ancestor. A temporarily redirected earlier component must never make
        // an external last-parent handle become the trusted expected path.
        let actual = delete_handle_path(&handle)?;
        if let Some(previous) = &mut expected {
            let component = parent.file_name().ok_or("删除祖先缺少路径组件。")?;
            previous.push(component);
            if *previous != actual {
                return Err("删除祖先句柄实际归属已变化，原文件保留。".into());
            }
        } else {
            expected = Some(actual);
        }
        handles.push(handle);
        #[cfg(test)]
        test_phase("after_delete_ancestor_pinned");
    }
    let mut expected = expected.ok_or("删除路径缺少受管祖先句柄。")?;
    expected.push(normalized.file_name().ok_or("删除路径缺少文件名。")?);
    Ok((normalized, handles, expected))
}

#[cfg(windows)]
fn delete_handle_path(handle: &fs::File) -> CoreResult<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED, VOLUME_NAME_DOS,
    };
    let flags = FILE_NAME_NORMALIZED | VOLUME_NAME_DOS;
    let required = unsafe {
        GetFinalPathNameByHandleW(handle.as_raw_handle(), std::ptr::null_mut(), 0, flags)
    };
    if required == 0 {
        return Err(err("读取删除句柄实际路径", std::io::Error::last_os_error()));
    }
    if required > 65536 {
        return Err("删除句柄实际路径过长，原路径保留。".into());
    }
    let mut buffer = vec![0u16; required as usize];
    let written = unsafe {
        GetFinalPathNameByHandleW(handle.as_raw_handle(), buffer.as_mut_ptr(), required, flags)
    };
    if written == 0 {
        return Err(err("读取删除句柄实际路径", std::io::Error::last_os_error()));
    }
    if written >= required {
        return Err("删除句柄实际路径在核验期间变化，原路径保留。".into());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(
        &buffer[..written as usize],
    )))
}

#[cfg(windows)]
fn verify_delete_handle_path(handle: &fs::File, expected: &std::path::Path) -> CoreResult<()> {
    if delete_handle_path(handle)? != expected {
        return Err("删除句柄实际归属已变化，原路径保留。".into());
    }
    Ok(())
}

struct Plan {
    public: Value,
    notes: String,
    sessions: String,
    projects: String,
    changes: Vec<(String, String, Value)>,
}

fn plan(core: &Core, db: &Connection, workspace: &str, selected: Vec<String>) -> CoreResult<Plan> {
    let records = records(db, &selected)?;
    let by_kind = |kind: &str| {
        records
            .iter()
            .filter(|record| record["kind"] == kind)
            .map(|record| text(record, "objectId").to_string())
            .collect::<BTreeSet<_>>()
    };
    let notes = by_kind("note");
    let sessions = by_kind("session");
    let projects = by_kind("project");
    for session in &sessions {
        ensure_session_idle(db, &super::raw_session(db, session)?)?;
    }
    for note in &notes {
        let session: Option<String> = db
            .query_row(
                "SELECT session_id FROM reading_notes WHERE note_id=?1",
                [note],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| err("永久删除笔记活动", error))?;
        if let Some(session) = session {
            ensure_session_idle(db, &super::raw_session(db, &session)?)?;
        }
    }
    let n = serde_json::to_string(&notes).unwrap();
    let s = serde_json::to_string(&sessions).unwrap();
    let p = serde_json::to_string(&projects).unwrap();
    let signatures = deletion_queries()
        .into_iter()
        .map(|(table, predicate)| row_signature(db, table, &predicate, &n, &s, &p))
        .collect::<CoreResult<Vec<_>>>()?;
    let mut changes = Vec::new();
    let mut bindings = BTreeSet::new();
    let mut statement = db
        .prepare(&format!(
            "SELECT id FROM note_sync_bindings WHERE note_id IN ({N}) OR session_id IN ({S})"
        ))
        .map_err(|error| err("永久删除同步范围", error))?;
    for id in statement
        .query_map(params![n, s], |row| row.get::<_, String>(0))
        .map_err(|error| err("永久删除同步范围", error))?
    {
        bindings.insert(id.map_err(|error| err("永久删除同步身份", error))?);
    }
    let mut all_selected_trash = BTreeSet::new();
    let mut statement = db.prepare(&format!("SELECT id FROM local_trash WHERE (kind='note' AND object_id IN ({N})) OR (kind='session' AND object_id IN ({S})) OR (kind='project' AND object_id IN ({P}))")).map_err(|error|err("永久删除历史快照范围",error))?;
    for id in statement
        .query_map(params![n, s, p], |row| row.get::<_, String>(0))
        .map_err(|error| err("永久删除历史快照范围", error))?
    {
        all_selected_trash.insert(id.map_err(|error| err("永久删除历史快照身份", error))?);
    }
    for table in ["projects", "agent_sessions", "local_trash"] {
        let mut statement = db
            .prepare(&format!("SELECT id,data FROM {table} ORDER BY id"))
            .map_err(|error| err("永久删除保留关系", error))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| err("永久删除保留关系", error))?;
        for row in rows {
            let (id, raw) = row.map_err(|error| err("永久删除保留关系", error))?;
            let mut value: Value =
                serde_json::from_str(&raw).map_err(|error| err("永久删除保留关系格式", error))?;
            if table == "projects" {
                if projects.contains(&id) {
                    continue;
                }
                filtered_ids(&mut value, "noteIds", &notes);
                filtered_ids(&mut value, "sessionIds", &sessions);
            } else if table == "agent_sessions" {
                if sessions.contains(&id) {
                    continue;
                }
                if notes.contains(text(&value, "noteId")) {
                    value["noteId"] = Value::Null;
                }
            } else {
                if notes.contains(text(&value, "objectId")) && value["kind"] == "note"
                    || sessions.contains(text(&value, "objectId")) && value["kind"] == "session"
                    || projects.contains(text(&value, "objectId")) && value["kind"] == "project"
                {
                    continue;
                }
                value = redacted_trash(value, &notes, &sessions, &all_selected_trash, &bindings);
            }
            if value.to_string() != serde_json::from_str::<Value>(&raw).unwrap().to_string() {
                changes.push((table.to_string(), id, value));
            }
        }
    }
    let mut files = Vec::new();
    let mut versions = Vec::new();
    let mut retained = vec![
        json!({"kind":"external-sources","reason":"Zotero 原始文献和附件、MinerU 原缓存、外部科研文件、提供方会话及历史备份保留。"}),
    ];
    for record in &records {
        if record["kind"] == "note" {
            let archive = &record["snapshot"]["projectionFile"];
            let fallback = text(&record["snapshot"]["note"], "content");
            let sha = archive["sha256"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| hash(fallback.as_bytes()));
            let bytes = archive["bytes"].as_u64().unwrap_or(fallback.len() as u64);
            files.push(json!({"domain":"notes","ownerId":record["objectId"],"root":"notes","relativePath":format!("{}.md",text(record,"objectId")),"kind":"file","bytes":bytes,"sha256":sha}));
        }
        if record["kind"] == "session" {
            retained.push(json!({"kind":"independent-note","objectId":record["snapshot"]["session"]["noteId"],"reason":"只有笔记自己的回收标识入选时才永久删除笔记。"}));
        }
        if record["kind"] == "project" {
            let original = text(&record["snapshot"]["project"], "workingDirectory");
            if !original.is_empty() {
                retained.push(json!({"kind":"external-project-directory","path":original,"reason":"项目工作目录是外部引用，保留原目录。"}));
            }
        }
    }
    for tree in crate::project_knowledge::retained_trees(db)? {
        if !projects.contains(&tree.owner_id) {
            continue;
        }
        let parts: Vec<_> = tree.relative_root.split('/').collect();
        let file_id = parts[3];
        let version = parts[4];
        versions.push(json!({"projectId":tree.owner_id,"fileId":file_id,"version":version}));
        for entry in &tree.manifest.entries {
            let relative = if entry.relative_path == "." {
                tree.relative_root.clone()
            } else {
                format!("{}/{}", tree.relative_root, entry.relative_path)
            };
            files.push(json!({"domain":"project-knowledge","ownerId":tree.owner_id,"fileId":file_id,"version":version,"treeRoot":tree.relative_root,"root":"vault","relativePath":relative,"kind":if entry.kind==EntryKind::File{"file"}else{"directory"},"bytes":entry.bytes,"sha256":entry.sha256}));
        }
    }
    files.sort_by(|a, b| {
        text(a, "root")
            .cmp(text(b, "root"))
            .then(text(a, "relativePath").cmp(text(b, "relativePath")))
    });
    files.dedup_by(|a, b| a["root"] == b["root"] && a["relativePath"] == b["relativePath"]);
    let mut file_fingerprints = Vec::new();
    for file in &mut files {
        let path = match text(file, "root") {
            "notes" => core.paths.notes(),
            _ => core.paths.vault_dir.clone(),
        }
        .join(text(file, "relativePath"));
        file["path"] = json!(path);
        let (status, reason, current) = inspect_file(core, file);
        let shared = shared_file(db, file, &projects, &sessions, &notes)?;
        file["state"] = json!(if shared { "retained" } else { &status });
        file["reason"] = json!(if shared {
            "仍被独立历史或其他受管对象引用，保留文件。"
        } else {
            &reason
        });
        file_fingerprints.push(json!({"file":file,"current":current}));
    }
    let objects: Vec<_> = records.iter().map(|record|json!({"trashId":record["id"],"kind":record["kind"],"objectId":record["objectId"],"title":record["title"]})).collect();
    let relation_count: usize = signatures
        .iter()
        .map(|value| value["count"].as_u64().unwrap_or(0) as usize)
        .sum::<usize>()
        + changes.len();
    let relations: Vec<_> = signatures.iter().map(|value|json!({"table":value["table"],"count":value["count"]})).chain(changes.iter().map(|(table,id,_)|json!({"table":table,"objectId":id,"count":1,"action":"detach-reference"}))).collect();
    let fingerprint = hash(&serde_json::to_vec(&json!({"workspaceId":workspace,"records":records,"signatures":signatures,"changes":changes,"files":file_fingerprints})).map_err(|error|err("永久删除预览摘要",error))?);
    let warnings: Vec<_> = files
        .iter()
        .filter(|file| file["state"] == "pending")
        .map(|file| json!({"path":file["path"],"message":file["reason"]}))
        .collect();
    Ok(Plan {
        public: json!({"version":1,"workspaceId":workspace,"trashIds":selected,"fingerprint":fingerprint,"objects":objects,"counts":{"objects":objects.len(),"relations":relation_count,"versions":versions.len(),"managedFiles":files.len()},"relations":relations,"versions":versions,"managedFiles":files,"retainedExternal":retained,"warnings":warnings}),
        notes: n,
        sessions: s,
        projects: p,
        changes,
    })
}

fn operation(value: &Value, id: &str, workspace: &str) -> CoreResult<Value> {
    check_state_workspace(value, workspace)?;
    let operation = value["operations"]
        .get(id)
        .filter(|operation| operation["workspaceId"] == workspace && operation["operationId"] == id)
        .ok_or("没有找到本工作区已确认的永久删除操作。")?;
    if !operation["files"].is_array() || operation["databaseDeleted"] != true {
        return Err("永久删除操作回执损坏，原文件保留。".into());
    }
    Ok(operation.clone())
}

fn update_status(operation: &mut Value) {
    let pending = operation["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|file| file["status"] == "pending")
        .count();
    operation["pendingFiles"] = json!(pending);
    operation["status"] = json!(if pending == 0 { "completed" } else { "partial" });
    operation["updatedAt"] = json!(now());
}

impl Core {
    pub(super) fn local_trash_purge_preview(&self, args: &Value) -> CoreResult<Value> {
        let workspace = workspace(self, args)?;
        let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        check_state_workspace(&state(&db)?, &workspace)?;
        let selected = if args["all"] == true {
            if args.get("trashIds").is_some() {
                return Err("全部预览与固定列表不能同时指定。".into());
            }
            let mut statement = db
                .prepare("SELECT id FROM local_trash WHERE restored_at IS NULL ORDER BY id")
                .map_err(|error| err("回收站全部预览", error))?;
            let selected = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|error| err("回收站全部预览", error))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| err("回收站全部预览", error))?;
            if selected.is_empty() {
                return Err("回收站已经为空。".into());
            }
            if selected.len() > 10_000 {
                return Err("回收记录超过 10000 项，请按固定列表分批预览与确认。".into());
            }
            selected
        } else {
            ids(args)?
        };
        plan(self, &db, &workspace, selected).map(|plan| plan.public)
    }

    pub(super) fn local_trash_purge(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("永久删除不可撤销，请先核对预览并明确确认。".into());
        }
        let workspace = workspace(self, args)?;
        let id = required_id(args, "operationId")?;
        let selected = ids(args)?;
        let fingerprint = args["fingerprint"]
            .as_str()
            .or_else(|| args["previewFingerprint"].as_str())
            .filter(|value| value.len() == 64)
            .ok_or("永久删除需要原预览 fingerprint。")?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("永久删除事务锁", error))?;
        let mut value = state(&tx)?;
        check_state_workspace(&value, &workspace)?;
        if value["operations"].get(id).is_some() {
            let previous = operation(&value, id, &workspace)?;
            if previous["trashIds"] != json!(selected) || previous["fingerprint"] != fingerprint {
                return Err("该 operationId 已用于不同删除范围，原操作保留。".into());
            }
            drop(tx);
            drop(db);
            return self
                .local_trash_purge_retry(&json!({"workspaceId":workspace,"operationId":id}));
        }
        self.model_pending_guard()?;
        let plan = plan(self, &tx, &workspace, selected)?;
        if plan.public["fingerprint"] != fingerprint {
            return Err("回收记录、关联或文件在预览后已变化，请重新预览；未删除任何数据。".into());
        }
        #[cfg(test)]
        test_phase("before_database_delete");
        for (table, predicate) in deletion_queries() {
            tx.execute(
                &format!("DELETE FROM {table} WHERE {predicate}"),
                params![plan.notes, plan.sessions, plan.projects],
            )
            .map_err(|error| err("永久删除关联记录", error))?;
        }
        for (table, id, mut record) in plan.changes {
            if table == "projects" {
                record["updatedAt"] = json!(now());
            }
            if table == "agent_sessions" {
                record["revision"] = json!(record["revision"].as_u64().unwrap_or(0) + 1);
                record["updatedAt"] = json!(now());
            }
            let sql = if table == "agent_sessions" {
                "UPDATE agent_sessions SET data=?1,updated_at=?3 WHERE id=?2".to_string()
            } else {
                format!("UPDATE {table} SET data=?1 WHERE id=?2 AND ?3 IS NOT NULL")
            };
            tx.execute(&sql, params![record.to_string(), id, now()])
                .map_err(|error| err("永久删除保留关系更新", error))?;
        }
        let mut operation = plan.public.clone();
        let mut files = operation["managedFiles"].take();
        for file in files.as_array_mut().unwrap() {
            file["status"] = json!(if file["state"] == "retained" {
                "retained"
            } else if file["state"] == "missing" {
                "missing"
            } else {
                "pending"
            });
        }
        operation.as_object_mut().unwrap().remove("managedFiles");
        operation["files"] = files;
        operation["operationId"] = json!(id);
        operation["databaseDeleted"] = json!(true);
        operation["confirmedAt"] = json!(now());
        operation["localSaved"] = json!(true);
        operation["zoteroModified"] = json!(false);
        operation["providerConversationDeleted"] = json!(false);
        for object in operation["objects"].as_array().unwrap() {
            value["tombstones"][format!("{}:{}", text(object, "kind"), text(object, "objectId"))] = json!({"kind":object["kind"],"objectId":object["objectId"],"operationId":id,"purgedAt":operation["confirmedAt"]});
        }
        value["workspaceId"] = json!(workspace);
        update_status(&mut operation);
        value["operations"][id] = operation;
        save_state(&tx, &value)?;
        let mut foreign = tx
            .prepare("PRAGMA foreign_key_check")
            .map_err(|error| err("永久删除外键核验", error))?;
        if foreign
            .query([])
            .map_err(|error| err("永久删除外键核验", error))?
            .next()
            .map_err(|error| err("永久删除外键核验", error))?
            .is_some()
        {
            return Err("永久删除外键核验失败，事务未提交。".into());
        }
        drop(foreign);
        tx.commit()
            .map_err(|error| err("永久删除数据库提交", error))?;
        drop(db);
        #[cfg(test)]
        test_phase("after_database_delete");
        self.local_trash_purge_retry(&json!({"workspaceId":workspace,"operationId":id}))
    }

    pub(super) fn local_trash_purge_get(&self, args: &Value) -> CoreResult<Value> {
        let workspace = workspace(self, args)?;
        let id = required_id(args, "operationId")?;
        let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        let value = state(&db)?;
        check_state_workspace(&value, &workspace)?;
        if value["operations"].get(id).is_none() {
            return Ok(json!({"found":false,"workspaceId":workspace,"operationId":id}));
        }
        operation(&value, id, &workspace)
    }

    pub(super) fn local_trash_purge_retry(&self, args: &Value) -> CoreResult<Value> {
        let workspace = workspace(self, args)?;
        let id = required_id(args, "operationId")?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("永久删除文件重试锁", error))?;
        let mut value = state(&tx)?;
        let mut operation = operation(&value, id, &workspace)?;
        let mut files = operation["files"].as_array().unwrap().clone();
        files.sort_by(|a, b| {
            text(a, "kind").cmp(text(b, "kind")).reverse().then(
                text(b, "relativePath")
                    .len()
                    .cmp(&text(a, "relativePath").len()),
            )
        });
        for file in &mut files {
            if file["status"] != "pending" {
                continue;
            }
            let expected = tombstone(
                &tx,
                if file["domain"] == "notes" {
                    "note"
                } else {
                    "project"
                },
                text(file, "ownerId"),
            )?;
            if expected
                .as_ref()
                .is_none_or(|stone| stone["operationId"] != id)
            {
                file["message"] = json!("对象生命周期已变化，未继续旧文件清理。");
                continue;
            }
            match shared_file(
                &tx,
                file,
                &BTreeSet::new(),
                &BTreeSet::new(),
                &BTreeSet::new(),
            ) {
                Ok(true) => {
                    file["status"] = json!("retained");
                    file["message"] = json!("仍有独立历史或其他受管对象引用，文件保留。");
                    continue;
                }
                Ok(false) => {}
                Err(message) => {
                    file["message"] = json!(message);
                    continue;
                }
            }
            let (status, reason, _) = inspect_file(self, file);
            if status == "missing" {
                file["status"] = json!("missing");
                continue;
            }
            if status != "delete" {
                file["message"] = json!(reason);
                continue;
            }
            let path = match file_path(self, file) {
                Ok(path) => path,
                Err(message) => {
                    file["message"] = json!(message);
                    continue;
                }
            };
            match remove_confirmed(&path, file) {
                Ok(()) => {
                    file["status"] = json!("deleted");
                    file["message"] = Value::Null;
                }
                Err(message) => file["message"] = json!(message),
            }
        }
        operation["files"] = json!(files);
        update_status(&mut operation);
        value["operations"][id] = operation.clone();
        save_state(&tx, &value)?;
        tx.commit()
            .map_err(|error| err("永久删除清理回执", error))?;
        Ok(operation)
    }
}

#[cfg(test)]
thread_local! { static TEST_PHASE: std::cell::RefCell<Option<Box<dyn Fn(&str)>>> = std::cell::RefCell::new(None); }
#[cfg(test)]
fn test_phase(phase: &str) {
    TEST_PHASE.with(|hook| {
        if let Some(hook) = hook.borrow().as_ref() {
            hook(phase);
        }
    });
}
#[cfg(test)]
pub(super) fn restore_test_phase() {
    test_phase("after_restore_database");
}
#[cfg(test)]
pub(super) fn restore_file_test_phase() {
    test_phase("while_restore_file_locked");
}
#[cfg(test)]
#[path = "purge_tests.rs"]
mod tests;
