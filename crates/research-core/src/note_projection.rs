//! Markdown is a rebuildable projection. The committed SQLite row is the saved note.
use crate::{err, hash, id, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

fn valid_note_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
}

fn projection_temporary_name(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else { return false; };
    let Some((note_id, suffix)) = name.rsplit_once(".md.projection-") else { return false; };
    let Some(sequence) = suffix.strip_suffix(".tmp") else { return false; };
    valid_note_id(note_id) && !sequence.is_empty() && sequence.chars().all(|character| character.is_ascii_digit())
}

fn file_bytes(path: &Path) -> CoreResult<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(err("笔记文件检查", error)),
    };
    let mut linked = metadata.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        linked |= metadata.file_attributes() & 0x400 != 0;
    }
    if linked || !metadata.is_file() {
        return Err("笔记文件：目标不是普通文件，未读取或覆盖链接及目录。".into());
    }
    fs::read(path)
        .map(Some)
        .map_err(|error| err("笔记文件读取", error))
}

fn projection_data(db: &Connection, note_id: &str) -> CoreResult<Value> {
    let raw: Option<String> = db
        .query_row(
            "SELECT data FROM note_projections WHERE note_id=?1",
            [note_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| err("笔记文件处理历史", error))?;
    let value = match raw {
        Some(raw) => {
            serde_json::from_str::<Value>(&raw).map_err(|error| err("笔记文件处理历史", error))?
        }
        None => json!({}),
    };
    if !value.is_object() {
        return Err("笔记文件：处理历史格式无效，未覆盖原记录。".into());
    }
    resolution_history(&value)?;
    Ok(value)
}

fn resolution_history(data: &Value) -> CoreResult<Vec<Value>> {
    match data.get("resolutionHistory") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(history)) if history.iter().all(Value::is_object) => Ok(history.clone()),
        _ => Err("笔记文件：处理历史格式无效，未覆盖原记录。".into()),
    }
}

fn current_projection(path: &Path, database: Option<&str>) -> Value {
    let mut current = json!({"path":path,"databaseContent":database,"databaseHash":database.map(|content|hash(content.as_bytes())),"fileContent":null,"fileHash":null,"fileAvailable":false});
    match file_bytes(path) {
        Ok(Some(bytes)) => {
            current["fileHash"] = json!(hash(&bytes));
            current["fileAvailable"] = json!(true);
            match String::from_utf8(bytes) {
                Ok(content) => current["fileContent"] = json!(content),
                Err(_) => {
                    current["readError"] = json!("Markdown 不是有效 UTF-8 文本，原始字节仍保留。")
                }
            }
        }
        Ok(None) => {}
        Err(error) => current["readError"] = json!(error),
    }
    current
}

#[cfg(windows)]
fn write_confirmed_file(
    path: &Path,
    content: &str,
    baseline: &str,
    original_hash: &str,
) -> (&'static str, Value) {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::windows::fs::OpenOptionsExt;
    // Deny other writes and replacement while the confirmed bytes are checked and updated.
    let mut file = match OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(1)
        .custom_flags(0x00200000) // FILE_FLAG_OPEN_REPARSE_POINT
        .open(path)
    {
        Ok(file) => file,
        Err(error) => {
            return (
                "failed",
                json!({"message":err("Markdown 文件保存",error),"retryable":true}),
            )
        }
    };
    use std::os::windows::fs::MetadataExt;
    if file.metadata().map(|metadata| !metadata.is_file() || metadata.file_attributes() & 0x400 != 0).unwrap_or(true) {
        return ("failed", json!({"message":"Markdown 文件不是可覆盖的普通文件，原目标保留。","retryable":true}));
    }
    #[cfg(test)] crate::backup_restore::test_phase("restore_file_locked");
    let mut previous = Vec::new();
    if let Err(error) = file.read_to_end(&mut previous) {
        return (
            "failed",
            json!({"message":err("Markdown 锁定版本读取",error),"retryable":true}),
        );
    }
    let current_hash = hash(&previous);
    let target_hash = hash(content.as_bytes());
    if current_hash == target_hash {
        return ("saved", json!({}));
    }
    if current_hash != baseline {
        return (
            "conflict",
            json!({"message":"文件在确认后又有新版本，未覆盖。","fileHash":current_hash,"databaseHash":target_hash,"fileContent":String::from_utf8_lossy(&previous)}),
        );
    }
    let written = file
        .seek(SeekFrom::Start(0))
        .and_then(|_| file.write_all(content.as_bytes()))
        .and_then(|_| file.set_len(content.len() as u64))
        .and_then(|_| file.sync_all());
    if let Err(error) = written {
        let mut data = json!({"message":err("Markdown 文件保存",error),"retryable":true});
        let mut partial = Vec::new();
        if file
            .seek(SeekFrom::Start(0))
            .and_then(|_| file.read_to_end(&mut partial))
            .is_ok()
        {
            data["ownedFailedWrite"] = json!({"originalHash":original_hash,"targetHash":target_hash,"currentHash":hash(&partial)});
        }
        return ("failed", data);
    }
    #[cfg(test)] crate::backup_restore::test_phase("restore_file_written");
    ("saved", json!({}))
}


#[cfg(windows)]
fn write_restored_file(path: &Path, content: &str, baseline: &str, original_hash: &str, existed: bool) -> (&'static str, Value) {
    if existed { return write_confirmed_file(path, content, baseline, original_hash); }
    use std::io::{Read, Seek, SeekFrom};
    use std::os::windows::fs::OpenOptionsExt;
    // CreateNew refuses a file another writer created after the initial missing-file check.
    let mut file = match OpenOptions::new().read(true).write(true).create_new(true).share_mode(1).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return ("conflict", json!({"message":"恢复期间新增了 Markdown 文件，原文件与数据库内容已保留，请重新核对。","databaseHash":hash(content.as_bytes())})),
        Err(error) => return ("failed", json!({"message":err("恢复 Markdown 文件创建",error),"retryable":true})),
    };
    #[cfg(test)] crate::backup_restore::test_phase("restore_file_locked");
    if let Err(error) = file.write_all(content.as_bytes()).and_then(|_|file.sync_all()) {
        let mut data = json!({"message":err("恢复 Markdown 文件保存",error),"retryable":true});
        let mut partial = Vec::new();
        if file.seek(SeekFrom::Start(0)).and_then(|_|file.read_to_end(&mut partial)).is_ok() {
            data["ownedFailedWrite"] = json!({"originalHash":original_hash,"targetHash":hash(content.as_bytes()),"currentHash":hash(&partial)});
        }
        return ("failed",data);
    }
    #[cfg(test)] crate::backup_restore::test_phase("restore_file_written");
    ("saved",json!({}))
}

fn write_backup_once(path: &Path, bytes: &[u8]) -> CoreResult<()> {
    if let Some(previous) = file_bytes(path)? {
        if previous == bytes {
            return Ok(());
        }
        return Err("笔记文件：同一备份路径已有不同内容，未覆盖原副本。".into());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| err("笔记冲突副本创建", error))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| err("笔记冲突副本保存", error))
}

fn resolution_backup(
    backups: &Path,
    operation: &Value,
    database: &str,
    original_file: &[u8],
) -> CoreResult<Value> {
    fs::create_dir_all(backups).map_err(|error| err("笔记冲突备份目录", error))?;
    let base = backups
        .canonicalize()
        .map_err(|error| err("笔记冲突备份目录核验", error))?;
    let identity = hash(
        format!(
            "{}\0{}",
            text(operation, "noteId"),
            text(operation, "operationId")
        )
        .as_bytes(),
    );
    let directory = backups.join(format!("note-projection-{}", &identity[..32]));
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(err("笔记冲突备份目录", error)),
    }
    let metadata =
        fs::symlink_metadata(&directory).map_err(|error| err("笔记冲突备份目录核验", error))?;
    let resolved = directory
        .canonicalize()
        .map_err(|error| err("笔记冲突备份目录核验", error))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || resolved.parent() != Some(base.as_path())
    {
        return Err("笔记文件：备份目录不在当前工作区备份目录内，未写入。".into());
    }
    let database_path = directory.join("database.md");
    let file_path = directory.join("original-file.md");
    let manifest_path = directory.join("manifest.json");
    if let Some(bytes) = file_bytes(&manifest_path)? {
        let manifest: Value =
            serde_json::from_slice(&bytes).map_err(|error| err("笔记冲突备份清单", error))?;
        for key in [
            "noteId",
            "operationId",
            "payloadHash",
            "databaseHash",
            "fileHash",
            "choice",
        ] {
            if manifest[key] != operation[key] {
                return Err("笔记文件：该 operationId 已有不同备份，未覆盖。".into());
            }
        }
    }
    write_backup_once(&database_path, database.as_bytes())?;
    write_backup_once(&file_path, original_file)?;
    if !manifest_path.exists() {
        let manifest = json!({"formatVersion":1,"noteId":operation["noteId"],"operationId":operation["operationId"],"choice":operation["choice"],"payloadHash":operation["payloadHash"],"databaseHash":operation["databaseHash"],"fileHash":operation["fileHash"],"createdAt":now(),"databasePath":database_path,"filePath":file_path});
        write_backup_once(&manifest_path, manifest.to_string().as_bytes())?;
    }
    Ok(
        json!({"directory":directory,"databasePath":database_path,"filePath":file_path,"manifestPath":manifest_path}),
    )
}

pub(crate) fn backup_files(
    notes: &Path,
    snapshot: &Connection,
    directory: &Path,
) -> CoreResult<()> {
    let saved = directory.join("notes");
    let originals = directory.join("original-markdown");
    fs::create_dir_all(&saved).map_err(|e| err("笔记快照目录", e))?;
    fs::create_dir_all(&originals).map_err(|e| err("原笔记文件备份目录", e))?;
    // Preserve independent Markdown edits as well as the coherent database projection.
    for entry in fs::read_dir(notes).map_err(|e| err("笔记备份", e))? {
        let entry = entry.map_err(|e| err("笔记备份", e))?;
        // SQLite supplies the saved body of a projection. Its reserved temporary path
        // disappears on commit and must not race an independent original-file backup.
        if projection_temporary_name(&entry.file_name()) { continue; }
        if entry.file_type().map_err(|e| err("笔记备份", e))?.is_file() {
            fs::copy(entry.path(), originals.join(entry.file_name()))
                .map_err(|e| err("原笔记文件备份", e))?;
        }
    }
    let mut statement = snapshot
        .prepare("SELECT id,content FROM notes")
        .map_err(|e| err("笔记快照", e))?;
    let rows = statement
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| err("笔记快照", e))?;
    for row in rows {
        let (note_id, content) = row.map_err(|e| err("笔记快照", e))?;
        if !note_id.is_empty()
            && note_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            fs::write(saved.join(format!("{note_id}.md")), content)
                .map_err(|e| err("笔记快照文件", e))?;
        }
    }
    Ok(())
}

pub(crate) fn queue(
    db: &Connection,
    note_id: &str,
    previous: Option<&str>,
    content: &str,
) -> CoreResult<()> {
    if crate::local_lifecycle::deleted(db,"note",note_id)? { return Ok(()); }
    let previous_hash = previous
        .map(|value| hash(value.as_bytes()))
        .unwrap_or_default();
    db.execute(
        "INSERT INTO note_projections(note_id,projected_hash,target_hash,state,data,updated_at) VALUES(?1,?2,?3,'pending','{}',?4) ON CONFLICT(note_id) DO UPDATE SET target_hash=excluded.target_hash,state='pending',updated_at=excluded.updated_at",
        params![note_id, previous_hash, hash(content.as_bytes()), now()],
    ).map_err(|e| err("笔记文件待保存记录", e))?;
    crate::note_sync::queue(db, note_id)?;
    Ok(())
}

impl Core {
    pub(crate) fn project_note(&self, note_id: &str) -> CoreResult<Value> {
        self.project_note_checked(note_id, None, None)
    }

    fn project_note_checked(
        &self,
        note_id: &str,
        expected_database: Option<&str>,
        expected_file: Option<&str>,
    ) -> CoreResult<Value> {
        if !valid_note_id(note_id) {
            return Err("笔记文件：标识无效".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        // Prevent an older projection from replacing a newer database revision across windows.
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("笔记文件锁", e))?;
        if crate::local_lifecycle::deleted(&tx,"note",note_id)? { return Ok(json!({"status":"deleted","noteId":note_id,"message":"笔记已在回收站，没有重建文件。"})); }
        let content: String = tx
            .query_row("SELECT content FROM notes WHERE id=?1", [note_id], |r| {
                r.get(0)
            })
            .map_err(|e| err("笔记文件来源", e))?;
        let target_hash = hash(content.as_bytes());
        if expected_database.is_some_and(|expected| expected != target_hash) {
            return Err("笔记文件：数据库版本已经变化，原处理已失效，未覆盖新内容。".into());
        }
        let baseline: Option<String> = tx
            .query_row(
                "SELECT projected_hash FROM note_projections WHERE note_id=?1",
                [note_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| err("笔记文件基线", e))?;
        let baseline = baseline.unwrap_or_else(|| target_hash.clone());
        let previous_data = projection_data(&tx, note_id)?;
        let original_baseline = expected_file
            .unwrap_or_else(|| {
                previous_data["ownedFailedWrite"]["originalHash"]
                    .as_str()
                    .unwrap_or(&baseline)
            })
            .to_string();
        let mut baseline = expected_file.unwrap_or(&baseline).to_string();
        if previous_data["ownedFailedWrite"]["targetHash"] == target_hash
            && (expected_file.is_none()
                || previous_data["ownedFailedWrite"]["originalHash"] == original_baseline)
        {
            if let Some(partial) = previous_data["ownedFailedWrite"]["currentHash"].as_str() {
                baseline = partial.to_string();
            }
        }
        let path = self.paths.notes().join(format!("{note_id}.md"));
        let existing = file_bytes(&path);
        let restoring = previous_data["restoreProjection"] == true;
        #[cfg(windows)]
        let restore_existing = matches!(&existing, Ok(Some(_)));
        #[cfg(test)]
        if restoring { crate::backup_restore::test_phase("before_projection_write"); }
        let (state, current_data) = match existing {
            Ok(Some(bytes)) if hash(&bytes) == target_hash && !restoring => ("saved", json!({})),
            Ok(Some(bytes)) if hash(&bytes) != baseline && hash(&bytes) != target_hash => (
                "conflict",
                json!({"message":"Markdown 文件含有独立修改，数据库内容已保存；双方内容已保留，请查看后处理。","fileHash":hash(&bytes),"databaseHash":target_hash,"fileContent":String::from_utf8_lossy(&bytes)}),
            ),
            Ok(None) if expected_file.is_some() => (
                "conflict",
                json!({"message":"确认之后 Markdown 文件已移走，原副本和数据库内容保留；请重新核对。","fileHash":null,"databaseHash":target_hash}),
            ),
            Ok(_) => {
                #[cfg(windows)]
                if restoring {
                    write_restored_file(&path, &content, &baseline, &original_baseline, restore_existing)
                } else if expected_file.is_some() {
                    write_confirmed_file(&path, &content, &baseline, &original_baseline)
                } else {
                    let temporary = path.with_extension(format!("md.{}.tmp", id("projection")));
                    let written =
                        fs::write(&temporary, &content).and_then(|_| fs::rename(&temporary, &path));
                    if let Err(error) = written {
                        let _ = fs::remove_file(&temporary);
                        (
                            "failed",
                            json!({"message":err("Markdown 文件保存", error),"retryable":true}),
                        )
                    } else {
                        ("saved", json!({}))
                    }
                }
                #[cfg(not(windows))]
                {
                    let temporary = path.with_extension(format!("md.{}.tmp", id("projection")));
                    let written = fs::write(&temporary, &content).and_then(|_| {
                        let current = file_bytes(&path).map_err(std::io::Error::other)?;
                        if current.as_ref().is_some_and(|bytes| {
                            hash(bytes) != baseline && hash(bytes) != target_hash
                        }) {
                            return Err(std::io::Error::other("文件在写入前又有新版本，未覆盖。"));
                        }
                        fs::rename(&temporary, &path)
                    });
                    let _ = fs::remove_file(&temporary);
                    match written {
                        Ok(()) => ("saved", json!({})),
                        Err(error) => (
                            "failed",
                            json!({"message":err("Markdown 文件保存",error),"retryable":true}),
                        ),
                    }
                }
            }
            Err(error) => (
                "failed",
                json!({"message":err("Markdown 文件读取", error),"retryable":true}),
            ),
        };
        let mut data = previous_data;
        if state == "saved" {
            data.as_object_mut().unwrap().remove("ownedFailedWrite");
            data.as_object_mut().unwrap().remove("restoreProjection");
        }
        for key in [
            "message",
            "fileHash",
            "databaseHash",
            "fileContent",
            "retryable",
        ] {
            data.as_object_mut().unwrap().remove(key);
        }
        for (key, value) in current_data.as_object().unwrap() {
            data[key] = value.clone();
        }
        let projected = if state == "saved" {
            &target_hash
        } else {
            &baseline
        };
        tx.execute(
            "INSERT INTO note_projections(note_id,projected_hash,target_hash,state,data,updated_at) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(note_id) DO UPDATE SET projected_hash=excluded.projected_hash,target_hash=excluded.target_hash,state=excluded.state,data=excluded.data,updated_at=excluded.updated_at",
            params![note_id, projected, target_hash, state, data.to_string(), now()],
        ).map_err(|e| err("笔记文件状态", e))?;
        tx.commit().map_err(|e| err("笔记文件状态提交", e))?;
        Ok(
            json!({"noteId":note_id,"status":state,"localSaved":true,"path":path,"message":data["message"],"targetHash":target_hash}),
        )
    }

    pub(crate) fn repair_note_projections(&self) -> CoreResult<()> {
        let ids = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let mut statement = db
                .prepare("SELECT id FROM notes WHERE NOT EXISTS(SELECT 1 FROM local_trash WHERE kind='note' AND object_id=notes.id AND restored_at IS NULL)")
                .map_err(|e| err("笔记文件恢复", e))?;
            let rows = statement
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| err("笔记文件恢复", e))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| err("笔记文件恢复", e))?
        };
        for note_id in ids {
            if note_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
            {
                self.project_note(&note_id)?;
            }
        }
        Ok(())
    }

    pub(crate) fn note_projection_status(&self, args: &Value) -> CoreResult<Value> {
        if !text(args, "id").is_empty() && !valid_note_id(text(args, "id")) {
            return Err("笔记文件：标识无效。".into());
        }
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut statement = db.prepare("SELECT projection.note_id,projection.state,projection.target_hash,projection.projected_hash,projection.data,projection.updated_at,notes.content,COALESCE((SELECT id||CASE WHEN restored_at IS NULL THEN ':deleted' ELSE ':restored' END FROM local_trash WHERE kind='note' AND object_id=projection.note_id ORDER BY rowid DESC LIMIT 1),'') FROM note_projections AS projection LEFT JOIN notes ON notes.id=projection.note_id WHERE (?1='' OR projection.note_id=?1) AND NOT EXISTS(SELECT 1 FROM local_trash WHERE kind='note' AND object_id=projection.note_id AND restored_at IS NULL)").map_err(|e| err("笔记文件状态", e))?;
        let rows = statement.query_map([text(args, "id")], |r| {
            let data: String = r.get(4)?;
            let note_id: String = r.get(0)?;
            let database: Option<String> = r.get(6)?;
            let current = if valid_note_id(&note_id) { current_projection(&self.paths.notes().join(format!("{note_id}.md")), database.as_deref()) } else { json!({"readError":"笔记标识无效，未读取文件。"}) };
            Ok(json!({"noteId":note_id,"status":r.get::<_,String>(1)?,"targetHash":r.get::<_,String>(2)?,"projectedHash":r.get::<_,String>(3)?,"detail":serde_json::from_str::<Value>(&data).unwrap_or(Value::Null),"current":current,"updatedAt":r.get::<_,String>(5)?,"lifecycleToken":r.get::<_,String>(7)?}))
        }).map_err(|e| err("笔记文件状态", e))?;
        let items = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| err("笔记文件状态", e))?;
        Ok(json!({"items":items}))
    }

    fn resolve_note_projection(&self, args: &Value) -> CoreResult<Value> {
        let note_id = text(args, "id");
        let operation_id = text(args, "operationId");
        let choice = text(args, "resolution");
        if !valid_note_id(note_id) || !crate::reading::valid_id(operation_id) {
            return Err("笔记文件：笔记或 operationId 标识无效。".into());
        }
        if args["confirmed"] != true {
            return Err("笔记文件：请明确确认采用文件、数据库或合并版本。".into());
        }
        if !matches!(choice, "file" | "database" | "merge") {
            return Err("笔记文件：处理方式必须为 file、database 或 merge。".into());
        }
        let expected_hash = |key: &str| -> CoreResult<String> {
            let value = text(args, key);
            if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(format!("笔记文件：{key} 必须是完整 SHA-256。"));
            }
            Ok(value.to_ascii_lowercase())
        };
        let database_hash = expected_hash("expectedDatabaseHash")?;
        let file_hash = expected_hash("expectedFileHash")?;
        let merge = if choice == "merge" {
            let content = args["content"]
                .as_str()
                .ok_or("笔记文件：人工合并需要文本 content。")?;
            if content.len() > 5 * 1024 * 1024 {
                return Err("笔记文件：合并内容超过 5MB。".into());
            }
            Some(content)
        } else {
            if args.get("content").is_some() {
                return Err("笔记文件：只有 merge 可以提供 content。".into());
            }
            None
        };
        let mut payload = json!({"noteId":note_id,"choice":choice,"databaseHash":database_hash,"fileHash":file_hash,"content":merge});
        if !text(args,"lifecycleToken").is_empty() { payload["lifecycleToken"] = args["lifecycleToken"].clone(); }
        let payload_hash = hash(payload.to_string().as_bytes());
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("笔记文件处理锁", error))?;
        if crate::local_lifecycle::deleted(&tx,"note",note_id)? { return Err("笔记已在回收站，请恢复后再处理文件副本。".into()); }
        if crate::local_lifecycle::epoch(&tx,"note",note_id)? != text(args,"lifecycleToken") { return Err("笔记的删除或恢复状态已变化，请重新读取后处理文件；旧请求没有覆盖它。".into()); }
        let mut data = projection_data(&tx, note_id)?;
        let mut history = resolution_history(&data)?;
        if let Some(previous) = history
            .iter()
            .find(|operation| text(operation, "operationId") == operation_id)
        {
            if text(previous, "payloadHash") != payload_hash {
                return Err("笔记文件：该 operationId 已用于不同处理，未覆盖原结果。".into());
            }
            let previous = previous.clone();
            drop(tx);
            drop(db);
            return self.resume_projection_resolution(note_id, &previous, true);
        }
        let database: String = tx
            .query_row("SELECT content FROM notes WHERE id=?1", [note_id], |row| {
                row.get(0)
            })
            .map_err(|error| err("笔记文件处理来源", error))?;
        if hash(database.as_bytes()) != database_hash {
            return Err("笔记文件：数据库版本已经变化，请重新核对后处理。".into());
        }
        let path = self.paths.notes().join(format!("{note_id}.md"));
        let bytes =
            file_bytes(&path)?.ok_or("笔记文件：文件已移走，请先核对当前状态或使用原重试入口。")?;
        if hash(&bytes) != file_hash {
            return Err("笔记文件：文件版本已经变化，请重新核对后处理。".into());
        }
        let selected = match choice {
            "file" => String::from_utf8(bytes.clone())
                .map_err(|_| "笔记文件：文件不是有效 UTF-8，原文件没有覆盖。")?,
            "merge" => merge.unwrap_or_default().to_string(),
            _ => database.clone(),
        };
        if selected.len() > 5 * 1024 * 1024 {
            return Err("笔记文件：采用的内容超过 5MB。".into());
        }
        let mut operation = json!({"noteId":note_id,"operationId":operation_id,"choice":choice,"payloadHash":payload_hash,"databaseHash":database_hash,"fileHash":file_hash,"appliedDatabaseHash":hash(selected.as_bytes()),"status":"pending-projection","startedAt":now()});
        let backup = resolution_backup(&self.paths.backups_dir, &operation, &database, &bytes)?;
        operation["backupPath"] = backup["directory"].clone();
        operation["backup"] = backup;
        if file_bytes(&path)?
            .as_ref()
            .map(|bytes| hash(bytes))
            .as_deref()
            != Some(file_hash.as_str())
        {
            return Err("笔记文件：备份期间文件又有新版本，原双方副本已保留，未覆盖。".into());
        }
        if choice != "database" {
            tx.execute(
                "UPDATE notes SET content=?1,updated_at=?2 WHERE id=?3",
                params![selected, now(), note_id],
            )
            .map_err(|error| err("笔记文件版本采用", error))?;
            queue(&tx, note_id, Some(&database), &selected)?;
            self.preserve_projected_note_edit(&tx, note_id)?;
        }
        history.push(operation.clone());
        data["resolutionHistory"] = json!(history);
        tx.execute("INSERT INTO note_projections(note_id,projected_hash,target_hash,state,data,updated_at) VALUES(?1,?2,?3,'pending',?4,?5) ON CONFLICT(note_id) DO UPDATE SET projected_hash=excluded.projected_hash,target_hash=excluded.target_hash,state='pending',data=excluded.data,updated_at=excluded.updated_at",params![note_id,file_hash,operation["appliedDatabaseHash"].as_str().unwrap_or_default(),data.to_string(),now()]).map_err(|error|err("笔记文件处理记录",error))?;
        tx.commit()
            .map_err(|error| err("笔记文件处理提交", error))?;
        drop(db);
        self.resume_projection_resolution(note_id, &operation, false)
    }

    fn resume_projection_resolution(
        &self,
        note_id: &str,
        original: &Value,
        reused: bool,
    ) -> CoreResult<Value> {
        let operation = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            resolution_history(&projection_data(&db, note_id)?)?
                .into_iter()
                .find(|entry| entry["operationId"] == original["operationId"])
                .ok_or("笔记文件：没有找到已提交处理记录。")?
        };
        if operation["payloadHash"] != original["payloadHash"] {
            return Err("笔记文件：处理记录身份不一致。".into());
        }
        if matches!(text(&operation, "status"), "completed" | "superseded") {
            return self.projection_resolution_reply(note_id, &operation, reused);
        }
        let projected = self.project_note_checked(note_id,Some(text(&operation,"appliedDatabaseHash")),Some(text(&operation,"fileHash")))
            .unwrap_or_else(|message|json!({"noteId":note_id,"status":"failed","localSaved":true,"message":message,"targetHash":operation["appliedDatabaseHash"]}));
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("笔记文件处理确认锁", error))?;
        let mut data = projection_data(&tx, note_id)?;
        let mut history = resolution_history(&data)?;
        let index = history
            .iter()
            .position(|entry| entry["operationId"] == operation["operationId"])
            .ok_or("笔记文件：处理记录已失去关联。")?;
        let mut completed = history[index].clone();
        if matches!(text(&completed, "status"), "completed" | "superseded") {
            drop(tx);
            drop(db);
            return self.projection_resolution_reply(note_id, &completed, reused);
        }
        let database: String = tx
            .query_row("SELECT content FROM notes WHERE id=?1", [note_id], |row| {
                row.get(0)
            })
            .map_err(|error| err("笔记文件处理版本确认", error))?;
        let current = current_projection(
            &self.paths.notes().join(format!("{note_id}.md")),
            Some(&database),
        );
        let superseded = current["databaseHash"] != completed["appliedDatabaseHash"];
        let saved = !superseded
            && projected["status"] == "saved"
            && current["fileHash"] == completed["appliedDatabaseHash"];
        let state = if superseded {
            "superseded"
        } else if saved {
            "completed"
        } else if projected["status"] == "failed" {
            "projection-failed"
        } else {
            "projection-conflict"
        };
        completed["status"] = json!(state);
        completed["lastAttemptAt"] = json!(now());
        let mut attempts = completed["projectionAttempts"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        attempts.push(json!({"at":completed["lastAttemptAt"],"status":state,"message":projected["message"],"databaseHash":current["databaseHash"],"fileHash":current["fileHash"]}));
        completed["projectionAttempts"] = json!(attempts);
        completed["result"] = json!({"status":if saved {"saved"} else if superseded {"superseded"} else if projected["status"]=="failed" {"failed"} else {"conflict"},"targetHash":completed["appliedDatabaseHash"],"path":current["path"],"message":projected["message"]});
        if saved {
            completed["completedAt"] = json!(now());
        }
        history[index] = completed.clone();
        data["resolutionHistory"] = json!(history);
        if !superseded && !saved {
            data["message"] = if projected["status"] == "failed" {
                projected["message"].clone()
            } else {
                json!("文件在确认后又有新版本，双方副本保留，请重新核对。")
            };
            if projected["status"] != "failed" {
                for (source, target) in [
                    ("fileHash", "fileHash"),
                    ("fileContent", "fileContent"),
                    ("databaseHash", "databaseHash"),
                ] {
                    data[target] = current[source].clone();
                }
            }
            tx.execute(
                "UPDATE note_projections SET state=?1 WHERE note_id=?2",
                params![
                    if projected["status"] == "failed" {
                        "failed"
                    } else {
                        "conflict"
                    },
                    note_id
                ],
            )
            .map_err(|error| err("笔记文件处理失败状态", error))?;
        }
        tx.execute(
            "UPDATE note_projections SET data=?1,updated_at=?2 WHERE note_id=?3",
            params![data.to_string(), now(), note_id],
        )
        .map_err(|error| err("笔记文件处理回执", error))?;
        tx.commit()
            .map_err(|error| err("笔记文件处理回执提交", error))?;
        drop(db);
        self.projection_resolution_reply(note_id, &completed, reused)
    }

    fn projection_resolution_reply(
        &self,
        note_id: &str,
        operation: &Value,
        reused: bool,
    ) -> CoreResult<Value> {
        let status = self.note_projection_status(&json!({"id":note_id}))?["items"][0].clone();
        let current = &status["current"];
        let database_changed = current["databaseHash"] != operation["appliedDatabaseHash"];
        let file_changed = if operation["status"] == "completed" {
            current["fileHash"] != operation["appliedDatabaseHash"]
        } else {
            current["fileHash"] != operation["fileHash"]
                && current["fileHash"] != operation["appliedDatabaseHash"]
        };
        let invalidated = database_changed || file_changed || operation["status"] == "superseded";
        let mut result = json!({"noteId":note_id,"status":status["status"],"localSaved":true,"resolved":operation["status"]=="completed" && !invalidated,"reused":reused,"invalidated":invalidated,"currentChanged":database_changed||file_changed,"operation":operation,"backup":operation["backup"],"projection":status,"current":current,"message":if invalidated {json!("原操作已有记录，之后版本已经变化；没有重新写入旧内容。")} else {status["detail"]["message"].clone()}});
        let session_id: Option<String> = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            db.query_row(
                "SELECT session_id FROM reading_notes WHERE note_id=?1",
                [note_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| err("笔记文件处理会话读取", error))?
        };
        if let Some(session_id) = session_id {
            let deleted = {
                let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
                crate::local_lifecycle::deleted(&db,"session",&session_id)?
            };
            if deleted {
                result["note"] = self.call("notes.get",json!({"id":note_id}))?["note"].clone();
                result["sessionDeleted"] = json!(true);
            } else {
                let detail = self.call("reading.get", json!({"sessionId":session_id}))?;
                result["session"] = detail["session"].clone();
                result["note"] = detail["note"].clone();
            }
        }
        Ok(result)
    }

    pub(crate) fn note_projection_repair(&self, args: &Value) -> CoreResult<Value> {
        if args.get("resolution").is_some() {
            return self.resolve_note_projection(args);
        }
        if text(args, "id").is_empty() {
            self.repair_note_projections()?;
            self.note_projection_status(args)
        } else {
            self.project_note(text(args, "id"))
        }
    }
}
