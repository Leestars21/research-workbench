//! Restore prepares a private database, then holds the destination writer lock until commit.
use crate::{err, hash, id, migrate, note_projection, now, schema_complete, text, Core, CoreResult, SCHEMA_VERSION};
use rusqlite::{backup::{Backup, StepResult}, params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{fs, path::{Path, PathBuf}, time::{Duration, Instant}};

fn copy_to_completion(copy: &Backup<'_, '_>, context: &str) -> CoreResult<()> {
    let started = Instant::now();
    loop {
        match copy.step(100).map_err(|error| err(context, error))? {
            StepResult::Done => return Ok(()),
            StepResult::More | StepResult::Busy | StepResult::Locked => {
                if started.elapsed() >= Duration::from_secs(30) {
                    return Err(format!("{context}：等待数据库锁或复制超时，未完成的替换已回滚。"));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => return Err(format!("{context}：未识别的 SQLite 备份状态")),
        }
    }
}

fn lock_destination(copy: &Backup<'_, '_>) -> CoreResult<()> {
    let started = Instant::now();
    loop {
        // SQLite 3.46 begins the destination write transaction before the page loop.
        match copy.step(0).map_err(|error| err("恢复写入锁", error))? {
            StepResult::More => return Ok(()),
            StepResult::Busy | StepResult::Locked if started.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            StepResult::Busy | StepResult::Locked => return Err("恢复写入锁：仍有其他连接写入，请结束后重试。".into()),
            _ => return Err("恢复写入锁：准备副本没有可复制的数据库页，当前数据未替换。".into()),
        }
    }
}

fn ensure_idle(db: &Connection) -> CoreResult<()> {
    let running: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE status='running') OR EXISTS(SELECT 1 FROM task_runs WHERE state='running') OR EXISTS(SELECT 1 FROM discovery_runs WHERE state='running') OR EXISTS(SELECT 1 FROM reading_attempts WHERE status IN ('draft','generating')) OR EXISTS(SELECT 1 FROM summary_runs WHERE status='running')",
        [], |row| row.get(0),
    ).map_err(|error| err("恢复活动任务检查", error))?;
    if running { return Err("仍有运行中的任务或未完成阅读尝试，请先结束后恢复。".into()); }
    Ok(())
}

#[cfg(test)]
thread_local! {
    static TEST_HOOK: std::cell::RefCell<Option<Box<dyn FnMut(&str)>>> = std::cell::RefCell::new(None);
}

#[cfg(test)]
pub(crate) fn set_test_hook(hook: impl FnMut(&str) + 'static) {
    TEST_HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

#[cfg(test)]
pub(crate) fn test_phase(phase: &str) {
    TEST_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() { hook(phase); }
    });
}

fn copy_database(source: &Connection, destination: &mut Connection, timeout: Duration) -> CoreResult<()> {
    let backup=Backup::new(source,destination).map_err(|error|err("恢复数据库复制",error))?;
    let started=Instant::now();
    loop {
        match backup.step(100).map_err(|error|err("恢复数据库复制",error))? {
            StepResult::Done => return Ok(()),
            StepResult::More => {},
            StepResult::Busy | StepResult::Locked => std::thread::sleep(Duration::from_millis(10)),
            _ => return Err("数据库恢复复制返回未知状态，未完成替换。".into()),
        }
        if started.elapsed()>=timeout {return Err("数据库恢复复制超时，未完成替换；请停止占用后重试。".into());}
    }
}

struct RestoreStage { directory: PathBuf }
impl RestoreStage {
    fn create(cache: &Path) -> CoreResult<Self> {
        let directory=cache.join(id("restore-stage"));
        fs::create_dir(&directory).map_err(|error|err("恢复临时副本目录，当前数据未修改",error))?;
        Ok(Self{directory})
    }
    fn database(&self) -> PathBuf {self.directory.join("workbench.sqlite")}
}

impl Drop for RestoreStage {
    fn drop(&mut self) {
        // Only this invocation's fixed files are removed, never a recursive path.
        for name in ["workbench.sqlite","workbench.sqlite-wal","workbench.sqlite-shm","workbench.sqlite-journal"] {
            let _=fs::remove_file(self.directory.join(name));
        }
        let _=fs::remove_dir(&self.directory);
    }
}

fn integrity(db: &Connection) -> CoreResult<()> {
    let check:String=db.query_row("PRAGMA integrity_check",[],|row|row.get(0)).map_err(|error|err("恢复完整性核验",error))?;
    if check!="ok" {return Err(format!("备份完整性核验失败：{check}；当前数据未修改。"));}
    Ok(())
}

fn locked_snapshot_path(path: &Path) -> bool {
    path.components().any(|component| match component {
        std::path::Component::Normal(name) => name.to_string_lossy().to_ascii_lowercase().starts_with("before-restore-locked-"),
        _ => false,
    })
}

fn requested_locked_snapshot_path(requested: &Path, backups: &Path, allowed: &Path) -> bool {
    if let Ok(relative)=requested.strip_prefix(backups).or_else(|_|requested.strip_prefix(allowed)) {
        return locked_snapshot_path(relative);
    }
    // Choose the earliest alias of the backups root so `locked/..` remains in the suffix.
    for prefix in requested.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if prefix.canonicalize().ok().as_deref()==Some(allowed) {
            return requested.strip_prefix(prefix).is_ok_and(locked_snapshot_path);
        }
    }
    false
}

impl Core {
    pub(crate) fn backup_restore(&self,args:&Value) -> CoreResult<Value> {
        if args["confirmed"]!=true {return Err("恢复会用备份替换当前工作站数据；需明确确认 confirmed:true".into());}
        let requested=PathBuf::from(text(args,"path"));
        let dir=requested.canonicalize().map_err(|error|err("恢复备份目录",error))?;
        let allowed=self.paths.backups_dir.canonicalize().map_err(|error|err("恢复目录",error))?;
        if dir==allowed || !dir.starts_with(&allowed) {return Err("只允许恢复当前工作站备份列表中的目录".into());}
        // The reserved format also applies to descendants and aliases of an unfinished snapshot.
        let locked_snapshot=requested_locked_snapshot_path(&requested,&self.paths.backups_dir,&allowed)
            || locked_snapshot_path(dir.strip_prefix(&allowed).map_err(|error|err("恢复目录",error))?);
        let source_filename=crate::sqlite_snapshot_target::target(&dir.join("workbench.sqlite")).map_err(|error|err("恢复来源",error))?;
        let source=Connection::open_with_flags(&source_filename,OpenFlags::SQLITE_OPEN_READ_ONLY|OpenFlags::SQLITE_OPEN_URI).map_err(|error|err("恢复来源",error))?;
        source.busy_timeout(Duration::from_millis(250)).map_err(|error|err("恢复来源锁",error))?;
        source.execute_batch("BEGIN").map_err(|error|err("恢复来源快照",error))?;
        integrity(&source)?;
        let version:i64=source.query_row("PRAGMA user_version",[],|row|row.get(0)).map_err(|error|err("恢复版本",error))?;
        if !(1..=SCHEMA_VERSION).contains(&version) {return Err("备份版本不兼容，当前数据未修改。".into());}

        // Migration can recreate a missing table as empty. Check the same read snapshot first.
        if version == SCHEMA_VERSION && !schema_complete(&source)? {
            return Err("备份结构不完整或定义不符，当前数据未修改。".into());
        }

        // Finish all schema and index changes in an isolated copy before touching
        // the current connection. The original backup is always opened read only.
        let stage=RestoreStage::create(&self.paths.cache_dir)?;
        let staged_filename=crate::sqlite_snapshot_target::target(&stage.database()).map_err(|error|err("恢复临时副本",error))?;
        let mut staged=Connection::open_with_flags(&staged_filename,OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_CREATE|OpenFlags::SQLITE_OPEN_URI).map_err(|error|err("恢复临时副本",error))?;
        staged.busy_timeout(Duration::from_millis(250)).map_err(|error|err("恢复临时锁",error))?;
        copy_database(&source,&mut staged,Duration::from_secs(15))?;
        drop(source);
        staged.pragma_update(None,"foreign_keys",true).map_err(|error|err("恢复临时外键",error))?;
        let tx=staged.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("恢复临时迁移锁",error))?;
        migrate(&tx)?;
        tx.execute("INSERT INTO notes_fts(notes_fts) VALUES('rebuild')",[]).map_err(|error|err("恢复临时笔记索引",error))?;
        tx.execute("INSERT INTO chunks_fts(chunks_fts) VALUES('rebuild')",[]).map_err(|error|err("恢复临时原文索引",error))?;
        tx.pragma_update(None,"user_version",SCHEMA_VERSION).map_err(|error|err("恢复临时版本",error))?;
        let notes={
            let mut statement=tx.prepare("SELECT id,content FROM notes WHERE NOT EXISTS(SELECT 1 FROM local_trash WHERE kind='note' AND object_id=notes.id AND restored_at IS NULL)").map_err(|error|err("恢复临时笔记",error))?;
            let rows=statement.query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).map_err(|error|err("恢复临时笔记",error))?;
            rows.collect::<Result<Vec<_>,_>>().map_err(|error|err("恢复临时笔记",error))?
        };
        for (note_id,_) in &notes {
            if !crate::reading::valid_id(note_id) {return Err("恢复来源包含无效笔记标识，当前数据未修改。".into());}
        }
        {
            let mut statement=tx.prepare("PRAGMA foreign_key_check").map_err(|error|err("恢复准备外键核验",error))?;
            if statement.query([]).map_err(|error|err("恢复准备外键核验",error))?.next().map_err(|error|err("恢复准备外键核验",error))?.is_some() {
                return Err("恢复准备外键核验失败，当前数据库未替换".into());
            }
        }
        tx.commit().map_err(|error|err("恢复临时迁移提交",error))?;
        integrity(&staged)?;
        if !schema_complete(&staged)? {return Err("恢复临时结构核验失败，当前数据未修改。".into());}
        crate::model_runs::validate_records(&staged)?;
        crate::context_analysis::validate_records(&staged)?;
        crate::journal_club::validate_records(&staged)?;
        crate::journal_club_figures::validate_records(&staged)?;
        let trees=crate::retained_managed_trees(&staged)?;
        let manifest_path=dir.join("manifest.json");
        let manifest:Value=match fs::read(&manifest_path) {
            Ok(bytes)=>serde_json::from_slice(&bytes).map_err(|error|err("恢复备份清单",error))?,
            Err(error) if error.kind()==std::io::ErrorKind::NotFound && trees.is_empty() && !locked_snapshot=>Value::Null,
            Err(error)=>return Err(err("恢复备份清单",error)),
        };
        if locked_snapshot && (!manifest.is_object() || manifest["version"]!=1 || manifest["schemaVersion"]!=version
            || manifest["integrity"]!="ok" || manifest["restoreDestinationLocked"]!=true
            || manifest["notesAuthority"]!="sqlite-snapshot"
            || !manifest["workspaceId"].as_str().is_some_and(crate::workspaces::valid_workspace_id)
            || manifest["managedFiles"]["formatVersion"]!=1 || manifest["managedFiles"]["verified"]!=true
            || !manifest["managedFiles"]["trees"].is_array()) {
            return Err("恢复前锁定快照清单缺失、无效或未完成，当前数据未修改。".into());
        }
        if !manifest.is_null() && (manifest["version"]!=1 || manifest["schemaVersion"]!=version) {
            return Err("备份清单格式或数据库版本不一致，当前数据未修改。".into());
        }
        let archived=crate::workspaces::archived_workspace_id(&staged)?;
        let workspace=match manifest.get("workspaceId") {
            Some(value)=>{
                let value=value.as_str().filter(|id|crate::workspaces::valid_workspace_id(id)).ok_or("备份工作区身份无效，当前数据未修改。")?;
                if archived.as_deref().is_some_and(|id|id!=value) {return Err("备份工作区身份与历史记录不一致，当前数据未修改。".into());}
                value.to_string()
            },
            None=>archived.unwrap_or_else(||crate::workspace_id(&self.root)),
        };

        self.model_pending_guard()?;
        if !self.active_model_runs.lock().map_err(|_|"模块任务活动锁失效")?.is_empty() {return Err("仍有运行中的任务，请先停止后恢复；当前数据未修改。".into());}
        {
            let db=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?;
            ensure_idle(&db)?;
            self.journal_activity_guard(&db)?;
        }
        let before=self.backup()?;
        let initial_before_path=PathBuf::from(text(&before,"path"));
        let prepared=(|| -> CoreResult<(Vec<String>,String,Value,PathBuf)> {
            #[cfg(test)] test_phase("before_destination_lock");
            let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let journal: String = db.query_row("PRAGMA journal_mode", [], |row| row.get(0)).map_err(|error| err("恢复日志模式", error))?;
            if !journal.eq_ignore_ascii_case("wal") { return Err("恢复需要 WAL 日志模式，请关闭其他连接并重新打开工作区后重试。".into()); }
            let current = Connection::open_with_flags(self.paths.database(), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE)
                .map_err(|error| err("恢复前独立读取", error))?;
            current.busy_timeout(Duration::from_secs(5)).map_err(|error| err("恢复前独立读取", error))?;
            let copy = Backup::new(&staged, &mut db).map_err(|error| err("恢复数据库", error))?;
            lock_destination(&copy)?;
            // No API may access `db` while Backup owns it. A private-cache WAL reader sees
            // every commit preceding the destination lock while later writers must wait.
            ensure_idle(&current)?;
            self.journal_activity_guard(&current)?;
            self.model_pending_guard()?;
            if !self.active_model_runs.lock().map_err(|_|"模块任务活动锁失效")?.is_empty() {return Err("仍有运行中的任务，请先停止后恢复；当前数据未修改。".into());}
            #[cfg(test)] test_phase("destination_locked");
            // Preserve the first valid backup. Publish a separate complete snapshot after locking.
            let before_path=self.paths.backups_dir.join(id("before-restore-locked"));
            fs::create_dir(&before_path).map_err(|error|err("恢复前锁定快照目录",error))?;
            #[cfg(test)] test_phase("locked_snapshot_directory_created");
            {
                let snapshot_path=before_path.join("workbench.sqlite");
                let snapshot_filename=crate::sqlite_snapshot_target::target(&snapshot_path).map_err(|error|err("恢复前锁定快照",error))?;
                fs::OpenOptions::new().write(true).create_new(true).open(&snapshot_path).map_err(|error|err("恢复前独立快照文件",error))?;
                let mut snapshot = Connection::open_with_flags(&snapshot_filename,OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_URI).map_err(|error| err("恢复前锁定快照", error))?;
                {
                    let refresh = Backup::new(&current, &mut snapshot).map_err(|error| err("恢复前锁定快照", error))?;
                    copy_to_completion(&refresh, "恢复前锁定快照")?;
                }
                let snapshot_integrity: String = snapshot.query_row("PRAGMA integrity_check", [], |row| row.get(0)).map_err(|error| err("恢复前锁定快照核验", error))?;
                if snapshot_integrity != "ok" { return Err(format!("恢复前锁定快照核验失败：{snapshot_integrity}")); }
                note_projection::backup_files(&self.paths.notes(), &snapshot, &before_path)?;
                let managed = crate::managed_files::backup_trees(&self.paths.vault_dir, &before_path, &crate::retained_managed_trees(&snapshot)?)?;
                let current_identity=crate::workspaces::archived_workspace_id(&snapshot)?.unwrap_or_else(||crate::workspace_id(&self.root));
                crate::workspaces::atomic_json(&before_path.join("manifest.json"), &json!({"version":1,"schemaVersion":SCHEMA_VERSION,"workspaceId":current_identity,"createdAt":now(),"integrity":snapshot_integrity,"pdfCopied":crate::managed_files::includes_library_pdf(&managed),"contents":["workbench.sqlite","notes","original-markdown","managed"],"managedFiles":managed,"notesAuthority":"sqlite-snapshot","restoreDestinationLocked":true,"initialBeforeRestoreBackup":initial_before_path})).map_err(|error| err("恢复前锁定快照清单", error))?;
            }
            #[cfg(test)] test_phase("locked_snapshot_saved");
            // Backup permits reads/writes on its distinct source connection. This transaction
            // changes only the prepared source; an error drops Backup and rolls back destination.
            let managed=crate::managed_files::restore_trees_verified(&self.paths.vault_dir,&dir,&trees,&manifest["managedFiles"])?;
            let mut identity=crate::workspaces::RestoreIdentity::prepare(&self.paths,&workspace)?;
            let tx = staged.unchecked_transaction().map_err(|error| err("恢复笔记基线事务", error))?;
            let mut note_ids = Vec::new();
            for (note_id, content) in notes {
                if note_id.is_empty() || !note_id.chars().all(|character| character.is_ascii_alphanumeric() || character == '-') { continue; }
                let previous: Option<String> = current.query_row("SELECT content FROM notes WHERE id=?1", [&note_id], |row| row.get(0)).optional().map_err(|error| err("恢复前笔记基线", error))?;
                note_projection::queue(&tx, &note_id, previous.as_deref(), &content)?;
                let raw: String = tx.query_row("SELECT data FROM note_projections WHERE note_id=?1", [&note_id], |row| row.get(0)).map_err(|error| err("恢复准备笔记记录", error))?;
                let mut data: Value = serde_json::from_str(&raw).map_err(|error| err("恢复准备笔记记录", error))?;
                let object = data.as_object_mut().ok_or("恢复准备笔记记录不是对象")?;
                for key in ["ownedFailedWrite", "message", "fileHash", "databaseHash", "fileContent", "retryable"] { object.remove(key); }
                data["restore"] = json!({"source":dir,"beforeRestoreBackup":before_path,"createdAt":now()});
                data["restoreProjection"] = json!(true);
                let baseline = previous.as_deref().map(|value| hash(value.as_bytes())).unwrap_or_default();
                tx.execute("UPDATE note_projections SET projected_hash=?1,data=?2 WHERE note_id=?3", params![baseline, data.to_string(), note_id]).map_err(|error| err("恢复准备笔记基线", error))?;
                note_ids.push(note_id);
            }
            tx.commit().map_err(|error| err("恢复笔记基线提交", error))?;
            #[cfg(test)] {
                let _ = copy.step(1).map_err(|error| err("恢复数据库", error))?;
                test_phase("replacement_started");
            }
            if let Err(error)=copy_to_completion(&copy, "恢复数据库") {
                return Err(match identity.rollback() {Ok(())=>error,Err(rollback)=>format!("{error}；{rollback}。恢复前完整备份：{}",before_path.display())});
            }
            identity.commit();
            drop(copy);
            drop(db);
            #[cfg(test)] test_phase("database_restored");
            Ok((note_ids, "ok".to_string(), managed, before_path))
        })()?;
        drop(staged);
        drop(stage);
        self.mineru_invalidate();
        self.zotero_forget();
        let projections: Vec<Value> = prepared.0.iter().map(|note_id| {
            self.project_note(note_id).unwrap_or_else(|message| json!({"noteId":note_id,"status":"failed","message":message,"retryable":true,"localSaved":true}))
        }).collect();
        let pending = projections.iter().any(|projection| !matches!(projection["status"].as_str(), Some("saved" | "deleted")));
        Ok(json!({"status":"restored","databaseRestored":true,"workspaceId":workspace,"sourceSchemaVersion":version,"schemaVersion":SCHEMA_VERSION,"managedFiles":prepared.2,"markdown":{"status":if pending{"pending"}else{"saved"},"issues":projections.iter().filter(|item|item["status"]!="saved").collect::<Vec<_>>()},"path":dir,"beforeRestoreBackup":prepared.3,"initialBeforeRestoreBackup":initial_before_path,"integrity":prepared.1,"refreshWorkspace":true,"localSaved":true,"projection":{"status":if pending{"pending"}else{"saved"},"retryable":pending,"items":projections},"warning":if pending{Some("数据库已恢复；部分笔记文件需要重试或处理独立修改，恢复前备份已保留。")}else{None}}))
    }
}

#[cfg(test)]
pub(crate) fn copy_with_timeout(source:&Connection,destination:&mut Connection,timeout:Duration)->CoreResult<()> {
    copy_database(source,destination,timeout)
}
