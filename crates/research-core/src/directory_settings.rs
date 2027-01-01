//! Directory inspection and verified workspace copies. Original data is retained.
use crate::{err, hash, id, now, text, Core, CorePaths, CoreResult};
use crate::workspaces::{atomic_json, normalized_path, reject_research_source};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{fs, io::Write, path::{Path, PathBuf}};

#[derive(Clone)]
struct CopyFile { source: PathBuf, target: PathBuf, bytes: u64, digest: String }
#[derive(Clone)]
struct CopyDirectory { source: PathBuf, target: PathBuf }
struct SourceInventory { files: Vec<CopyFile>, directories: Vec<CopyDirectory>, manifest_hash: Option<String>, descriptor: Value }
pub struct MigrationWriteGuard { _connection: Connection }

pub fn record_migration_switch(path: &Path) -> CoreResult<()> {
    let mut receipt: Value=serde_json::from_slice(&fs::read(path).map_err(|error|err("迁移记录",error))?).map_err(|error|err("迁移记录",error))?;
    receipt["status"]=json!("switched-original-retained");
    receipt["switchedAt"]=json!(now());
    atomic_json(path,&receipt)
}

pub fn record_migration_failure(path: &Path, message: &str) -> CoreResult<()> {
    let mut receipt:Value=serde_json::from_slice(&fs::read(path).map_err(|error|err("迁移失败记录",error))?).map_err(|error|err("迁移失败记录",error))?;
    receipt["status"]=json!("switch-failed-original-retained");
    receipt["error"]=json!(message);
    atomic_json(path,&receipt)
}

fn digest(path: &Path) -> CoreResult<String> {
    crate::managed_files::file_hash(path)
}

fn paths(paths: &CorePaths) -> Vec<(&'static str,PathBuf)> {
    vec![("root",paths.root.clone()),("databaseDir",paths.database_dir.clone()),("vaultDir",paths.vault_dir.clone()),("cacheDir",paths.cache_dir.clone()),("reportsDir",paths.reports_dir.clone()),("backupsDir",paths.backups_dir.clone()),("logsDir",paths.logs_dir.clone())]
}

fn check(path: &Path, writable: bool) -> CoreResult<Value> {
    if !path.is_absolute() { return Err("目录需要绝对路径。".into()); }
    if !path.exists() { return Ok(json!({"path":path,"exists":false,"readable":false,"writable":false,"error":"目录不存在，可以先创建目录。"})); }
    if !path.is_dir() { return Err("所选路径不是文件夹。".into()); }
    let readable = fs::read_dir(path).is_ok();
    let mut result = json!({"path":path,"exists":true,"readable":readable,"writeChecked":writable});
    if writable {
        reject_research_source(path)?;
        let probe = path.join(format!(".rwb-path-{}.tmp",id("check")));
        let written = fs::OpenOptions::new().create_new(true).write(true).open(&probe).and_then(|mut file| { file.write_all(b"research-workbench-directory-check")?; file.sync_all() });
        let cleanup = if probe.exists() { fs::remove_file(&probe) } else { Ok(()) };
        result["writable"] = json!(written.is_ok() && cleanup.is_ok());
        if let Err(error) = written { result["error"]=json!(error.to_string()); }
        if let Err(error) = cleanup { result["error"]=json!(format!("检测文件未能清理：{error}")); }
    }
    Ok(result)
}

pub(crate) fn validate_output_path(path: &Path) -> CoreResult<()> {
    if !path.is_absolute() { return Err("文件输出位置需要绝对路径。".into()); }
    reject_links(path)?;
    reject_research_source(path)?;
    if path.exists() && !path.is_dir() { return Err("所选输出路径不是文件夹。".into()); }
    Ok(())
}

pub(crate) fn check_output_path(path: &Path) -> CoreResult<Value> {
    validate_output_path(path)?;
    check(path, true)
}

fn empty_destination(path: &Path) -> CoreResult<()> {
    if !path.is_absolute() { return Err("迁移目标目录必须为绝对路径。".into()); }
    reject_links(path)?;
    reject_research_source(path)?;
    if path.exists() && (!path.is_dir() || fs::read_dir(path).map_err(|error|err("检查迁移目标",error))?.next().is_some()) {
        return Err(format!("迁移目标必须为空，不覆盖已有文件：{}",path.display()));
    }
    Ok(())
}

fn reject_links(path: &Path) -> CoreResult<()> {
    crate::managed_files::reject_reparse(path)
}

fn collect(directory: &Path, destination: &Path, excluded: &[PathBuf], files: &mut Vec<CopyFile>, directories: &mut Vec<CopyDirectory>) -> CoreResult<()> {
    if !directory.exists() { return Ok(()); }
    reject_links(directory)?;
    let metadata = fs::symlink_metadata(directory).map_err(|error|err("迁移目录",error))?;
    if metadata.file_type().is_symlink() { return Err(format!("迁移目录包含链接，请先明确它的数据范围：{}",directory.display())); }
    directories.push(CopyDirectory{source:directory.to_path_buf(),target:destination.to_path_buf()});
    for entry in fs::read_dir(directory).map_err(|error|err("迁移目录",error))? {
        let entry = entry.map_err(|error|err("迁移目录",error))?;
        let source = entry.path();
        if excluded.iter().any(|path| crate::workspaces::same_path(path,&source)) { continue; }
        reject_links(&source)?;
        let metadata=fs::symlink_metadata(&source).map_err(|error|err("迁移文件",error))?;
        if metadata.file_type().is_symlink() { return Err(format!("迁移范围包含链接，原目录已保留：{}",source.display())); }
        let target=destination.join(entry.file_name());
        if metadata.is_dir() { collect(&source,&target,excluded,files,directories)?; }
        else if metadata.is_file() { files.push(CopyFile{digest:digest(&source)?,source,target,bytes:metadata.len()}); }
        else { return Err("迁移范围包含无法复制的特殊文件。".into()); }
        if files.len()>100000 { return Err("工作区超过 100000 个文件，请缩小目录范围后迁移。".into()); }
    }
    Ok(())
}

fn validate_roles(role_paths: &CorePaths, shell_directory: Option<&Path>) -> CoreResult<()> {
    let paths=paths(role_paths);
    let normalized:Vec<String>=paths.iter().map(|(_,path)|normalized_path(path)).collect::<CoreResult<_>>()?;
    let webview=shell_directory.map(normalized_path).transpose()?;
    for (index,role) in normalized.iter().enumerate().skip(1) {
        if index==1 && role==&normalized[0] { continue; }
        if webview.as_ref().is_some_and(|path|role==path || role.starts_with(&(path.clone()+"/")) || path.starts_with(&(role.clone()+"/"))) {
            return Err("数据目录不能使用应用管理的 webview 目录，请选择独立的数据目录。".into());
        }
        if role==&normalized[0] || normalized[0].starts_with(&(role.clone()+"/")) {
            return Err("笔记、缓存、导出、备份、日志或自定义数据库目录不能等于工作区根目录或包含根目录。".into());
        }
        for (second_index,other) in normalized.iter().enumerate().skip(index+1) {
            if second_index==1 && other==&normalized[0] { continue; }
            if role==other || role.starts_with(&(other.clone()+"/")) || other.starts_with(&(role.clone()+"/")) {
                return Err("数据库、笔记、缓存、导出、备份和日志目录不能互相覆盖。".into());
            }
        }
    }
    Ok(())
}

fn source_inventory(core: &Core, next: &CorePaths, extra_excluded: &[PathBuf]) -> CoreResult<SourceInventory> {
    reject_links(&core.paths.root)?;
    let source_paths=paths(&core.paths);
    let target_paths=paths(next);
    let database=core.paths.database();
    let manifest=core.paths.root.join(".research-workbench.json");
    let manifest_hash=if manifest.is_file(){Some(digest(&manifest)?)}else{None};
    let descriptor=crate::workspace_descriptor(&core.paths);
    if manifest_hash.as_ref().is_some_and(|expected|digest(&manifest).ok().as_ref()!=Some(expected)) { return Err("工作区清单在读取时变化，请重新检查迁移计划。".into()); }
    let mut excluded=vec![database.clone(),PathBuf::from(format!("{}-wal",database.display())),PathBuf::from(format!("{}-shm",database.display())),manifest];
    // Only the native shell supplies this path; callers cannot omit arbitrary research files.
    excluded.extend(core.shell_data_directory.iter().cloned());
    excluded.extend(extra_excluded.iter().cloned());
    excluded.extend(source_paths.iter().skip(1).filter(|(_,path)|!crate::workspaces::same_path(path,&core.paths.root)).map(|(_,path)|path.clone()));
    let mut files=Vec::new();
    let mut directories=Vec::new();
    collect(&core.paths.root,&next.root,&excluded,&mut files,&mut directories)?;
    for ((key,source),(_,target)) in source_paths.iter().zip(target_paths.iter()).skip(1) {
        reject_links(source)?;
        if *key=="databaseDir" && crate::workspaces::same_path(source,&core.paths.root) { continue; }
        let mut exclusions=extra_excluded.to_vec();
        if *key=="databaseDir" { exclusions.extend([database.clone(),PathBuf::from(format!("{}-wal",database.display())),PathBuf::from(format!("{}-shm",database.display()))]); }
        collect(source,target,&exclusions,&mut files,&mut directories)?;
    }
    files.sort_by(|first,second|first.target.cmp(&second.target));
    directories.sort_by(|first,second|first.target.cmp(&second.target));
    Ok(SourceInventory{files,directories,manifest_hash,descriptor})
}

fn signature(inventory: &SourceInventory) -> CoreResult<String> {
    serde_json::to_string(&json!({"manifestHash":inventory.manifest_hash,"descriptor":inventory.descriptor,"files":inventory.files.iter().map(|file|json!({"source":file.source,"target":file.target,"hash":file.digest})).collect::<Vec<_>>(),"directories":inventory.directories.iter().map(|directory|json!({"source":directory.source,"target":directory.target})).collect::<Vec<_>>()})).map(|text|hash(text.as_bytes())).map_err(|error|err("迁移文件清单",error))
}

fn plan(core: &Core, args: &Value) -> CoreResult<(CorePaths,SourceInventory)> {
    let destination=PathBuf::from(text(args,"path"));
    empty_destination(&destination)?;
    let next=CorePaths::configured(&destination,&args["paths"])?;
    validate_roles(&core.paths,core.shell_data_directory.as_deref())?;
    validate_roles(&next,core.shell_data_directory.as_deref())?;
    let source_paths=paths(&core.paths);
    let target_paths=paths(&next);
    let source_normal: Vec<String>=source_paths.iter().map(|(_,path)|normalized_path(path)).collect::<CoreResult<_>>()?;
    let target_normal: Vec<String>=target_paths.iter().map(|(_,path)|normalized_path(path)).collect::<CoreResult<_>>()?;
    for (_,path) in &target_paths { empty_destination(path)?; }
    for target in &target_normal {
        for source in &source_normal {
            if target==source || target.starts_with(&(source.clone()+"/")) || source.starts_with(&(target.clone()+"/")) {
                return Err("迁移目标与现有数据目录交叉，请选择独立的空目录。".into());
            }
        }
    }
    Ok((next.clone(),source_inventory(core,&next,&[])?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_creation_checks_writes_and_protected_sources_stay_unchanged() {
        let temp=tempfile::tempdir().unwrap();
        let core=Core::open(temp.path().join("source")).unwrap();
        let target=temp.path().join("new-directory");
        assert_eq!(core.call("directories.check",json!({"path":target,"writable":true})).unwrap()["exists"],false);
        assert!(core.call("directories.create",json!({"path":target})).is_err());
        assert_eq!(core.call("directories.create",json!({"path":target,"confirmed":true})).unwrap()["writable"],true);
        assert_eq!(fs::read_dir(&target).unwrap().count(),0);
        let protected=temp.path().join("zotero"); fs::create_dir(&protected).unwrap(); fs::write(protected.join("zotero.sqlite"),b"original").unwrap();
        assert!(core.call("directories.check",json!({"path":protected,"writable":true})).is_err());
        assert_eq!(fs::read(protected.join("zotero.sqlite")).unwrap(),b"original");
    }

    #[test]
    fn verified_workspace_copy_preserves_identity_data_files_and_custom_log_path() {
        let temp=tempfile::tempdir().unwrap(); let source=temp.path().join("source"); let target=temp.path().join("destination"); let logs=temp.path().join("custom-logs");
        let core=Core::open(&source).unwrap();
        let note=core.call("notes.save",json!({"title":"Synthetic note","content":"Exact $x=5$ and human content"})).unwrap()["note"].clone();
        fs::write(core.paths.cache_dir.join("retained.txt"),b"unaltered cache").unwrap();
        fs::create_dir(core.paths.cache_dir.join("empty-user-folder")).unwrap();
        let project=core.call("projects.save",json!({"name":"Synthetic project","noteIds":[note["id"]]})).unwrap();
        let args=json!({"path":target,"paths":{"logsDir":logs}});
        let preview=core.call("workspaces.migration.preview",args.clone()).unwrap();
        assert!(!target.exists());
        let mut args=args; args["previewToken"]=preview["token"].clone(); args["confirmed"]=json!(true);
        let copied=core.call("workspaces.migration.prepare",args).unwrap();
        assert_eq!(copied["integrity"],"ok");
        let reopened=Core::open(&target).unwrap();
        assert_eq!(crate::workspace_id(&source),crate::workspace_id(&target));
        assert_eq!(reopened.paths.logs_dir,logs);
        assert_eq!(reopened.call("notes.get",json!({"id":note["id"]})).unwrap()["note"]["content"],note["content"]);
        assert_eq!(reopened.call("projects.get",json!({"id":project["id"]})).unwrap()["project"],project);
        assert_eq!(fs::read(reopened.paths.cache_dir.join("retained.txt")).unwrap(),b"unaltered cache");
        assert!(reopened.paths.cache_dir.join("empty-user-folder").is_dir());
        assert!(source.join("workbench.sqlite").is_file());
        assert_eq!(fs::read(core.paths.cache_dir.join("retained.txt")).unwrap(),b"unaltered cache");
        assert!(Path::new(text(&copied,"receiptPath")).is_file());
    }

    #[test]
    fn migration_retains_live_shell_profile_and_copies_nested_user_webview_files() {
        let temp=tempfile::tempdir().unwrap();let source=temp.path().join("source");let target=temp.path().join("target");let profile=source.join("webview");let core=Core::open(&source).unwrap().with_shell_data_directory(profile.clone());
        fs::create_dir(&profile).unwrap();let live=profile.join("live-profile");fs::write(&live,b"shell profile").unwrap();
        #[cfg(windows)]
        let _locked={use std::os::windows::fs::OpenOptionsExt;fs::OpenOptions::new().read(true).share_mode(0).open(&live).unwrap()};
        let nested=core.paths.cache_dir.join("webview");fs::create_dir(&nested).unwrap();fs::write(nested.join("user-data"),b"research data").unwrap();
        let preview=core.call("workspaces.migration.preview",json!({"path":target})).unwrap();
        fs::write(profile.join("new-runtime-file"),b"runtime changes").unwrap();
        let copied=core.call("workspaces.migration.prepare",json!({"path":target,"previewToken":preview["token"],"confirmed":true})).unwrap();
        assert_eq!(copied["integrity"],"ok");assert!(!target.join("webview").exists());assert!(live.exists());
        assert_eq!(fs::read(target.join("cache/webview/user-data")).unwrap(),b"research data");
        assert!(validate_roles(&CorePaths::configured(&source,&json!({"vaultDir":profile.join("notes")})).unwrap(),Some(&profile)).is_err());
        let ordinary=Core::open(temp.path().join("ordinary")).unwrap();fs::create_dir(ordinary.paths.root.join("webview")).unwrap();fs::write(ordinary.paths.root.join("webview/user-data"),b"ordinary user data").unwrap();
        let next=CorePaths::defaults(temp.path().join("ordinary-copy"));let inventory=source_inventory(&ordinary,&next,&[]).unwrap();
        assert!(inventory.files.iter().any(|file|file.target==next.root.join("webview/user-data")));
    }

    #[test]
    fn migration_rejects_stale_plan_overwrite_and_intersecting_paths_without_switching() {
        let temp=tempfile::tempdir().unwrap(); let source=temp.path().join("source"); let target=temp.path().join("destination"); let core=Core::open(&source).unwrap();
        fs::write(core.paths.logs_dir.join("kept.log"),b"first").unwrap();
        let preview=core.call("workspaces.migration.preview",json!({"path":target})).unwrap();
        fs::write(core.paths.logs_dir.join("kept.log"),b"later edit").unwrap();
        assert!(core.call("workspaces.migration.prepare",json!({"path":target,"confirmed":true,"previewToken":preview["token"]})).is_err());
        assert!(!target.exists());
        assert!(core.call("workspaces.migration.preview",json!({"path":source.join("nested")})).is_err());
        fs::create_dir(&target).unwrap(); fs::write(target.join("existing.md"),b"user content").unwrap();
        assert!(core.call("workspaces.migration.preview",json!({"path":target})).is_err());
        assert_eq!(fs::read(target.join("existing.md")).unwrap(),b"user content");
        assert_eq!(core.paths.root,source);
    }

    #[test]
    fn final_inventory_detects_new_human_files_directories_and_manifest_but_excludes_own_backup() {
        let temp=tempfile::tempdir().unwrap();let core=Core::open(temp.path().join("source")).unwrap();let next=CorePaths::defaults(temp.path().join("target"));
        let original=source_inventory(&core,&next,&[]).unwrap();
        let backup=core.paths.backups_dir.join("own-migration-backup");fs::create_dir(&backup).unwrap();fs::write(backup.join("receipt.json"),b"generated").unwrap();
        assert_eq!(signature(&original).unwrap(),signature(&source_inventory(&core,&next,std::slice::from_ref(&backup)).unwrap()).unwrap());
        let manual=core.paths.notes().join("human-added.md");fs::write(&manual,b"new human content").unwrap();
        assert_ne!(signature(&original).unwrap(),signature(&source_inventory(&core,&next,std::slice::from_ref(&backup)).unwrap()).unwrap());
        fs::remove_file(manual).unwrap();
        fs::create_dir(core.paths.cache_dir.join("new-empty-folder")).unwrap();
        assert_ne!(signature(&original).unwrap(),signature(&source_inventory(&core,&next,std::slice::from_ref(&backup)).unwrap()).unwrap());
        fs::remove_dir(core.paths.cache_dir.join("new-empty-folder")).unwrap();
        atomic_json(&core.paths.root.join(".research-workbench.json"),&json!({"schemaVersion":1,"id":"workspace-changed","name":"Changed","paths":core.paths.describe()})).unwrap();
        assert_ne!(signature(&original).unwrap(),signature(&source_inventory(&core,&next,std::slice::from_ref(&backup)).unwrap()).unwrap());
    }

    #[test]
    fn custom_role_cannot_contain_workbench_root_even_when_other_roles_are_external() {
        let temp=tempfile::tempdir().unwrap();let core=Core::open(temp.path().join("source")).unwrap();
        assert!(core.call("workspaces.migration.preview",json!({"path":temp.path().join("vault/root"),"paths":{"databaseDir":temp.path().join("db"),"vaultDir":temp.path().join("vault"),"cacheDir":temp.path().join("cache"),"reportsDir":temp.path().join("exports"),"backupsDir":temp.path().join("backups"),"logsDir":temp.path().join("logs")}})).is_err());
        assert!(!temp.path().join("vault").exists());
    }

    #[test]
    fn source_writer_is_locked_until_guard_drops_and_committed_wal_is_in_snapshot() {
        let temp=tempfile::tempdir().unwrap();let core=Core::open(temp.path().join("source")).unwrap();let target=temp.path().join("target");
        core.db.lock().unwrap().execute_batch("PRAGMA wal_autocheckpoint=0;").unwrap();
        core.put_setting("walRetained",&json!("committed before migration")).unwrap();
        let preview=core.call("workspaces.migration.preview",json!({"path":target})).unwrap();
        let (_receipt,guard)=core.prepare_workspace_migration(&json!({"path":target,"confirmed":true,"previewToken":preview["token"]})).unwrap();
        let other=Connection::open(core.paths.database()).unwrap();other.busy_timeout(std::time::Duration::ZERO).unwrap();
        assert!(other.execute("INSERT INTO settings(key,value,updated_at) VALUES('lateWriter','true','now')",[]).is_err());
        let reopened=Core::open(&target).unwrap();
        assert_eq!(reopened.get_setting("walRetained").unwrap(),Some(json!("committed before migration")));
        drop(guard);
        assert!(other.execute("INSERT INTO settings(key,value,updated_at) VALUES('lateWriter','true','now')",[]).is_ok());
    }

    #[test]
    fn active_owned_mineru_paths_move_while_external_roots_and_historical_snapshots_stay_original() {
        let temp=tempfile::tempdir().unwrap();let core=Core::open(temp.path().join("source")).unwrap();let target=temp.path().join("target");
        let cache=core.paths.cache_dir.join("123");fs::create_dir(&cache).unwrap();fs::write(cache.join("full.md"),b"exact original parse").unwrap();
        let external=temp.path().join("external-mineru");fs::create_dir(&external).unwrap();
        core.put_setting("mineruRoot",&json!(core.paths.cache_dir)).unwrap();
        let historic=json!({"path":cache.join("full.md"),"original":"immutable provenance"});
        let db=core.db.lock().unwrap();
        db.execute("INSERT INTO mineru_overrides(attachment_key,paper_id,cache_dir,data,updated_at) VALUES('A','paper-a',?1,?2,'now')",rusqlite::params![cache.to_string_lossy(),json!({"cacheDir":cache,"method":"user-asserted"}).to_string()]).unwrap();
        db.execute("INSERT INTO mineru_overrides(attachment_key,paper_id,cache_dir,data,updated_at) VALUES('B','paper-b',?1,?2,'now')",rusqlite::params![external.to_string_lossy(),json!({"cacheDir":external,"method":"user-asserted"}).to_string()]).unwrap();
        db.execute("INSERT INTO source_versions(library_identity,paper_id,attachment_key,content_sha256,status,data,checked_at) VALUES('library','paper-a','A','hash','current',?1,'now')",[historic.to_string()]).unwrap();drop(db);
        let preview=core.call("workspaces.migration.preview",json!({"path":target})).unwrap();
        core.call("workspaces.migration.prepare",json!({"path":target,"confirmed":true,"previewToken":preview["token"]})).unwrap();
        let reopened=Core::open(&target).unwrap();let db=reopened.db.lock().unwrap();
        let owned:String=db.query_row("SELECT cache_dir FROM mineru_overrides WHERE attachment_key='A'",[],|row|row.get(0)).unwrap();
        let outside:String=db.query_row("SELECT cache_dir FROM mineru_overrides WHERE attachment_key='B'",[],|row|row.get(0)).unwrap();
        let history:String=db.query_row("SELECT data FROM source_versions",[],|row|row.get(0)).unwrap();
        assert_eq!(PathBuf::from(owned),reopened.paths.cache_dir.join("123"));assert_eq!(PathBuf::from(outside),external);assert_eq!(serde_json::from_str::<Value>(&history).unwrap(),historic);
        drop(db);assert_eq!(reopened.get_setting("mineruRoot").unwrap(),Some(json!(reopened.paths.cache_dir)));assert_eq!(fs::read(cache.join("full.md")).unwrap(),b"exact original parse");
    }

    #[cfg(unix)]
    #[test]
    fn destination_link_and_link_ancestor_are_rejected() {
        let temp=tempfile::tempdir().unwrap();let real=temp.path().join("real");fs::create_dir(&real).unwrap();let linked=temp.path().join("linked");std::os::unix::fs::symlink(&real,&linked).unwrap();
        assert!(empty_destination(&linked).is_err());assert!(empty_destination(&linked.join("child")).is_err());assert_eq!(fs::read_dir(real).unwrap().count(),0);
    }
}

fn copy_verified(source: &Path, target: &Path, expected: &str) -> CoreResult<()> {
    reject_links(source)?;
    reject_links(target)?;
    if target.exists() { return Err(format!("目标已存在，未覆盖：{}",target.display())); }
    fs::create_dir_all(target.parent().ok_or("迁移目标目录无效")?).map_err(|error|err("创建迁移目标",error))?;
    let mut options=fs::OpenOptions::new();options.read(true);
    #[cfg(windows)] {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000);
    }
    let mut input=options.open(source).map_err(|error|err("读取迁移来源",error))?;
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if input.metadata().map_err(|error|err("迁移来源句柄",error))?.file_attributes() & 0x400 != 0 {return Err("迁移来源句柄指向重解析点，原数据已保留。".into());}
    }
    reject_links(source)?;
    let mut output=fs::OpenOptions::new().create_new(true).write(true).open(target).map_err(|error|err("写入迁移副本",error))?;
    std::io::copy(&mut input,&mut output).map_err(|error|err("复制迁移文件",error))?;
    output.sync_all().map_err(|error|err("同步迁移文件",error))?;
    drop(output);
    reject_links(source)?;
    if digest(target)? != expected { return Err(format!("副本完整性检查失败，原数据已保留：{}",target.display())); }
    Ok(())
}

fn relocated_cache_path(value: &str, original: &CorePaths, next: &CorePaths) -> CoreResult<Option<PathBuf>> {
    if value.is_empty() || !Path::new(value).is_absolute() { return Ok(None); }
    let source=normalized_path(Path::new(value))?;
    let prefix=normalized_path(&original.cache_dir)?;
    if source==prefix { return Ok(Some(next.cache_dir.clone())); }
    Ok(source.strip_prefix(&(prefix+"/")).map(|relative|next.cache_dir.join(relative)))
}

fn relocate_active_paths(next: &CorePaths, original: &CorePaths) -> CoreResult<Value> {
    let mut db=Connection::open(next.database()).map_err(|error|err("迁移活动路径",error))?;
    let tx=db.transaction().map_err(|error|err("迁移活动路径",error))?;
    let mut changes=Vec::new();
    let manual:Option<String>=tx.query_row("SELECT value FROM settings WHERE key='mineruRoot'",[],|row|row.get(0)).optional().map_err(|error|err("迁移MinerU设置",error))?;
    if let Some(raw)=manual {
        let value:Value=serde_json::from_str(&raw).map_err(|error|err("迁移MinerU设置",error))?;
        if let Some(path)=value.as_str().map(|value|relocated_cache_path(value,original,next)).transpose()?.flatten() {
            tx.execute("UPDATE settings SET value=?1,updated_at=?2 WHERE key='mineruRoot'",rusqlite::params![json!(path).to_string(),now()]).map_err(|error|err("迁移MinerU设置",error))?;
            changes.push(json!({"record":"settings.mineruRoot","source":value,"target":path}));
        }
    }
    for table in ["mineru_overrides","attachment_index"] {
        let mut statement=tx.prepare(&format!("SELECT rowid,cache_dir,data FROM {table}")).map_err(|error|err("迁移解析活动路径",error))?;
        let rows=statement.query_map([],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?))).map_err(|error|err("迁移解析活动路径",error))?.collect::<Result<Vec<_>,_>>().map_err(|error|err("迁移解析活动路径",error))?;
        drop(statement);
        for (row_id,source,raw) in rows {
            let mut data:Value=serde_json::from_str(&raw).map_err(|error|err("迁移解析活动记录",error))?;
            let stored=if text(&data,"cacheDir").is_empty(){source.clone()}else{text(&data,"cacheDir").to_string()};
            if let Some(target)=relocated_cache_path(&stored,original,next)? {
                data["cacheDir"]=json!(target);
                tx.execute(&format!("UPDATE {table} SET cache_dir=?1,data=?2 WHERE rowid=?3"),rusqlite::params![target.to_string_lossy(),data.to_string(),row_id]).map_err(|error|err("迁移解析活动记录",error))?;
                changes.push(json!({"record":table,"source":stored,"target":target}));
            }
        }
    }
    let mut statement=tx.prepare("SELECT paper_id,path FROM index_state").map_err(|error|err("迁移活动索引",error))?;
    let rows=statement.query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).map_err(|error|err("迁移活动索引",error))?.collect::<Result<Vec<_>,_>>().map_err(|error|err("迁移活动索引",error))?;
    drop(statement);
    for (paper_id,source) in rows { if let Some(target)=relocated_cache_path(&source,original,next)? { tx.execute("UPDATE index_state SET path=?1 WHERE paper_id=?2",rusqlite::params![target.to_string_lossy(),paper_id]).map_err(|error|err("迁移活动索引",error))?; changes.push(json!({"record":"index_state","source":source,"target":target})); } }
    tx.commit().map_err(|error|err("迁移活动路径提交",error))?;
    let integrity:String=db.query_row("PRAGMA integrity_check",[],|row|row.get(0)).map_err(|error|err("迁移活动路径核验",error))?;
    if integrity!="ok" { return Err("活动路径调整后的数据库完整性检查失败，原工作区已保留。".into()); }
    Ok(json!(changes))
}

impl Core {
    pub(crate) fn directory_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "directories.list" => self.directory_list(),
            "directories.outputs.get" => self.output_directories(),
            "directories.outputs.set" => self.set_output_directory(args),
            "directories.execution.get" => self.execution_directories(),
            "directories.execution.check" => self.check_execution_directory(args),
            "directories.execution.set" => self.set_execution_directory(args),
            "directories.execution.initialize" => self.initialize_execution_directory(args),
            "directories.check" => check(Path::new(text(args,"path")),args["writable"]==true),
            "directories.create" => {
                let path=Path::new(text(args,"path"));
                if args["confirmed"]!=true { Err("创建目录需要确认。".into()) }
                else if !path.is_absolute() { Err("创建目录需要绝对路径。".into()) }
                else { reject_research_source(path).and_then(|_|fs::create_dir_all(path).map_err(|error|err("创建目录",error))).and_then(|_|check(path,true)) }
            },
            "workspaces.migration.preview" => self.migration_preview(args),
            "workspaces.migration.prepare" => self.prepare_workspace_migration(args).map(|(receipt,_guard)|receipt),
            _ => return None,
        })
    }

    fn directory_list(&self) -> CoreResult<Value> {
        let mut rows: Vec<Value>=paths(&self.paths).into_iter().map(|(key,path)| {
            let purpose=match key {
                "root"=>"当前科研工作区及其目录清单",
                "databaseDir"=>"科研知识、会话、草稿与项目记录",
                "vaultDir"=>"科研笔记及工作站衍生资料",
                "cacheDir"=>"文献缓存、解析索引及来源映射",
                "reportsDir"=>"原有报告与工作区默认输出位置",
                "backupsDir"=>"工作区备份、迁移记录及笔记冲突副本",
                "logsDir"=>"工作站管理的日志目录",
                _=>"工作区数据",
            };
            json!({"key":key,"path":path,"owned":true,"configurable":key!="root","changeMode":"migration","purpose":purpose})
        }).collect();
        rows.push(json!({"key":"notesDir","path":self.paths.notes(),"owned":true,"configurable":false,"changeMode":"managed","purpose":"笔记工作区内的科研笔记，随笔记工作区迁移"}));
        rows.push(json!({"key":"databasePath","path":self.paths.database(),"owned":true,"configurable":false,"changeMode":"managed","purpose":"科研知识与会话记录文件，随数据库目录迁移"}));
        let settings=self.settings()?;
        if let Some(path)=settings["mineruRoot"].as_str().filter(|value|!value.is_empty()) {
            rows.push(json!({"key":"mineruRoot","path":path,"owned":false,"readOnly":true,"changeMode":"external","configurable":true}));
        }
        if let Some(path)=self.zotero_data_dir() {
            rows.push(json!({"key":"zoteroDataDir","path":path,"owned":false,"readOnly":true,"changeMode":"external","configurable":true,"configured":settings["zoteroDataDir"].as_str().is_some_and(|value|!value.trim().is_empty())}));
        }
        let (mineru_roots,_)=self.mineru_root_report();
        for path in mineru_roots { if !rows.iter().any(|row|row["path"].as_str().is_some_and(|old|crate::workspaces::same_path(Path::new(old),&path))) { rows.push(json!({"key":"effectiveMineruRoot","path":path,"owned":false,"readOnly":true})); } }
        if let Some(connections)=self.get_setting("automationConnections")? {
            for connection in connections["items"].as_array().into_iter().flatten().filter(|connection|text(connection,"disconnectedAt").is_empty()) {
                rows.push(json!({"key":"researchSourceDir","path":connection["path"],"owned":false,"readOnly":true,"changeMode":"external","configurable":true,"purpose":"已关联文献调研来源的配置、历史与报告，只读访问","connectionId":connection["id"],"mode":connection["mode"]}));
            }
        }
        Ok(json!({"items":rows,"defaults":CorePaths::defaults(&self.paths.root).describe(),
            "applicationDataDir":self.shell_data_directory.as_ref().and_then(|path|path.parent()),
            "defaultApplicationDataDir":crate::development_default_root().or_else(||dirs::data_local_dir().map(|path|path.join("ResearchWorkbench")))}))
    }

    fn migration_preview(&self,args:&Value) -> CoreResult<Value> {
        {
            let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
            self.journal_activity_guard(&db)?;
        }
        let (destination,inventory)=plan(self,args)?;
        let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        crate::verify_managed_trees(&self.paths.vault_dir,&crate::retained_managed_trees(&db)?)?;
        let pages:u64=db.query_row("PRAGMA page_count",[],|row|row.get(0)).map_err(|error|err("迁移数据库页数",error))?;
        let page_size:u64=db.query_row("PRAGMA page_size",[],|row|row.get(0)).map_err(|error|err("迁移数据库页数",error))?;
        let mut receipt=json!({"source":self.paths.describe(),"target":destination.describe(),"files":inventory.files.len()+1,"directories":inventory.directories.len(),"bytes":inventory.files.iter().map(|file|file.bytes).sum::<u64>()+pages*page_size,"sourceRetained":true,"externalSourcesMoved":false});
        receipt["token"]=json!(signature(&inventory)?);
        Ok(receipt)
    }

    pub fn prepare_workspace_migration(&self,args:&Value) -> CoreResult<(Value,MigrationWriteGuard)> {
        {
            let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
            self.journal_activity_guard(&db)?;
        }
        let connection=Connection::open_with_flags(self.paths.database(),OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(|error|err("迁移源写入锁",error))?;
        connection.busy_timeout(std::time::Duration::from_secs(3)).map_err(|error|err("迁移源写入锁",error))?;
        connection.execute_batch("BEGIN IMMEDIATE").map_err(|error|err("迁移源仍被其他程序写入，请关闭后重试",error))?;
        let guard=MigrationWriteGuard{_connection:connection};
        self.journal_activity_guard(&guard._connection)?;
        let prepared=self.migration_prepare_locked(args)?;
        Ok((prepared,guard))
    }

    fn migration_prepare_locked(&self,args:&Value) -> CoreResult<Value> {
        if args["confirmed"]!=true { return Err("迁移工作区需要确认；原目录未改变。".into()); }
        self.model_pending_guard()?;
        if self.busy()? { return Err("还有工作区任务在执行，请结束后迁移。".into()); }
        let preview=self.migration_preview(args)?;
        if args["previewToken"]!=preview["token"] { return Err("文件或迁移目标已变化，请重新检查迁移计划。".into()); }
        let (destination,inventory)=plan(self,args)?;
        if args["sourceWorkspaceId"].as_str().is_some_and(|expected|inventory.descriptor["id"].as_str()!=Some(expected)) { return Err("工作区清单标识已变化，请重新打开并核对原工作区。".into()); }
        let files=&inventory.files;
        let source_signature=signature(&inventory)?;
        let backup=self.paths.backups_dir.join(id("workspace-migration"));
        fs::create_dir_all(&backup).map_err(|error|err("迁移备份",error))?;
        let receipt_path=backup.join("migration.json");
        let mut receipt=json!({"status":"preparing","createdAt":now(),"source":self.paths.describe(),"target":destination.describe(),"sourceRetained":true,"files":files.len()+1,"externalSourcesMoved":false,"sourceManifestSha256":inventory.manifest_hash,"sourceWorkspaceId":inventory.descriptor["id"]});
        receipt["fileManifest"]=json!(files.iter().enumerate().map(|(index,file)|json!({"source":file.source,"target":file.target,"backup":backup.join("original").join(index.to_string()),"sha256":file.digest,"bytes":file.bytes})).collect::<Vec<_>>());
        receipt["directoryManifest"]=json!(inventory.directories.iter().map(|directory|json!({"source":directory.source,"target":directory.target})).collect::<Vec<_>>());
        atomic_json(&receipt_path,&receipt)?;
        let result=(|| -> CoreResult<Value> {
            let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
            self.model_pending_guard()?;
            self.journal_activity_guard(&db)?;
            let source_version:i64=db.query_row("PRAGMA data_version",[],|row|row.get(0)).map_err(|error|err("迁移源版本",error))?;
            let snapshot=backup.join("workbench.sqlite");
            let snapshot_filename=crate::sqlite_snapshot_target::target(&snapshot).map_err(|error|err("迁移快照",error))?;
            let mut snapshot_db=Connection::open_with_flags(&snapshot_filename,OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_CREATE|OpenFlags::SQLITE_OPEN_URI).map_err(|error|err("迁移快照",error))?;
            { let backup=rusqlite::backup::Backup::new(&db,&mut snapshot_db).map_err(|error|err("迁移数据库快照",error))?; backup.run_to_completion(64,std::time::Duration::from_millis(5),None).map_err(|error|err("迁移数据库快照",error))?; }
            let integrity:String=snapshot_db.query_row("PRAGMA integrity_check",[],|row|row.get(0)).map_err(|error|err("迁移快照完整性",error))?;
            if integrity!="ok" { return Err("迁移数据库快照完整性检查失败。".into()); }
            let managed_trees=crate::retained_managed_trees(&snapshot_db)?;
            crate::verify_managed_trees(&self.paths.vault_dir,&managed_trees)?;
            receipt["managedFiles"]=json!({"formatVersion":1,"trees":managed_trees,"verified":true});
            snapshot_db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").map_err(|error|err("迁移快照日志合并",error))?;
            drop(snapshot_db);
            for (index,file) in files.iter().enumerate() { copy_verified(&file.source,&backup.join("original").join(index.to_string()),&file.digest)?; }
            if let Some(expected)=&inventory.manifest_hash { copy_verified(&self.paths.root.join(".research-workbench.json"),&backup.join("original-workspace.json"),expected)?; }
            receipt["status"]=json!("backed-up"); atomic_json(&receipt_path,&receipt)?;
            destination.prepare()?;
            for directory in &inventory.directories { reject_links(&directory.target)?; fs::create_dir_all(&directory.target).map_err(|error|err("迁移空目录",error))?; }
            for (index,file) in files.iter().enumerate() { copy_verified(&backup.join("original").join(index.to_string()),&file.target,&file.digest)?; }
            self.journal_activity_guard(&db)?;
            copy_verified(&snapshot,&destination.database(),&digest(&snapshot)?)?;
            crate::verify_managed_trees(&destination.vault_dir,&managed_trees)?;
            let current_inventory=source_inventory(self,&destination,std::slice::from_ref(&backup))?;
            if signature(&current_inventory)?!=source_signature { return Err("源文件、目录或工作区清单在迁移时发生变化，已保留原路径、备份与副本。请关闭其他编辑器后重新迁移。".into()); }
            let final_version:i64=db.query_row("PRAGMA data_version",[],|row|row.get(0)).map_err(|error|err("迁移源版本核对",error))?;
            if final_version!=source_version { return Err("数据库在迁移时被其他程序更新，已保留原路径。请关闭其他工作区程序后重试。".into()); }
            receipt["activePathChanges"]=relocate_active_paths(&destination,&self.paths)?;
            let descriptor=&inventory.descriptor;
            let manifest=json!({"schemaVersion":1,"id":descriptor["id"],"name":descriptor["name"],"paths":destination.describe(),"defaultResearchTopic":descriptor["defaultResearchTopic"],"migrationReceipt":receipt_path});
            atomic_json(&destination.root.join(".research-workbench.json"),&manifest)?;
            receipt["status"]=json!("verified-copy-awaiting-switch"); receipt["integrity"]=json!(integrity);
            atomic_json(&receipt_path,&receipt)?;
            Ok(json!({"path":destination.root,"receiptPath":receipt_path,"sourceRetained":true,"integrity":"ok"}))
        })();
        if let Err(error)=&result { receipt["status"]=json!("failed-original-retained"); receipt["error"]=json!(error); let _=atomic_json(&receipt_path,&receipt); }
        result
    }
}
