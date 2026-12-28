//! Narrow, read-only recognition of supported legacy files; never run old code.
use super::{source_json, SOURCE_CONFIGS};
use crate::{err, hash, limit, text, CoreResult};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn excluded(name: &str) -> bool {
    let name = name.to_lowercase();
    name.starts_with('.') || ["archive", "archives", "archived", "backup", "backups"].contains(&name.as_str()) || ["credential", "secret", "token", "password", "api_key", "apikey", "cookie", "归档", "备份"].iter().any(|part|name.contains(part))
}
pub(super) fn safe_file(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else { return false; };
    let mut current = root.to_path_buf();
    for part in relative.components() {
        let name = part.as_os_str().to_string_lossy();
        if excluded(&name) { return false; }
        current.push(part);
        if fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_symlink()) { return false; }
    }
    path.canonicalize().is_ok_and(|path| path.starts_with(root)) && path.is_file()
}
fn identity(path: &Path) -> Value {
    let Ok(metadata) = fs::metadata(path) else { return Value::Null; };
    json!({"bytes":metadata.len(),"modified":metadata.modified().ok().and_then(|time|time.duration_since(std::time::UNIX_EPOCH).ok()).map(|duration|duration.as_nanos().to_string())})
}
fn read_database(root: &Path) -> CoreResult<Connection> {
    let path = root.join("data/runtime/literature_registry.sqlite");
    if !safe_file(root, &path) { return Err("未找到可安全读取的旧数据库".into()); }
    // Skip active WAL sources rather than participate in their shared-memory state.
    if root.join("data/runtime/literature_registry.sqlite-wal").exists() {
        return Err("旧数据库有 WAL，已跳过数据库读取以保留原共享状态；配置、任务和报告仍可识别".into());
    }
    let mut uri = url::Url::from_file_path(&path).map_err(|_|"旧数据库路径无法转换为只读 URI".to_string())?;
    uri.query_pairs_mut().append_pair("mode","ro").append_pair("immutable","1");
    let db = Connection::open_with_flags(uri.as_str(), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI).map_err(|error|err("旧数据库只读读取",error))?;
    db.busy_timeout(std::time::Duration::from_secs(3)).map_err(|error|err("只读数据库",error))?;
    db.execute_batch("PRAGMA query_only=ON;").map_err(|error|err("只读数据库",error))?;
    Ok(db)
}
fn database_status(root: &Path) -> Value {
    let path = root.join("data/runtime/literature_registry.sqlite");
    if !path.exists() { return json!({"path":path,"available":false,"status":"missing","readOnly":true}); }
    let checked = (|| -> CoreResult<Value> {
        let db = read_database(root)?;
        let mut counts = serde_json::Map::new();
        for table in ["papers","screening_runs","screening_results","source_attempts","user_decisions"] {
            let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",[table],|row|row.get(0)).map_err(|error|err("旧数据库格式",error))?;
            if exists {
                let count: i64 = db.query_row(&format!("SELECT COUNT(*) FROM {table}"),[],|row|row.get(0)).map_err(|error|err("旧数据库计数",error))?;
                counts.insert(table.into(),json!(count));
            }
        }
        let history_columns: i64 = db.query_row("SELECT COUNT(*) FROM pragma_table_info('screening_runs') WHERE name IN ('run_id','run_date','lookback_days','report_path','created_at')",[],|row|row.get(0)).map_err(|error|err("旧历史表格式",error))?;
        let recognized = counts.contains_key("papers") || history_columns == 5;
        Ok(json!({"path":path,"available":true,"status":if recognized{"recognized"}else{"unknown-format"},"schemaRecognized":recognized,"historyRecognized":history_columns==5,"counts":counts,"readOnly":true}))
    })();
    checked.unwrap_or_else(|reason|json!({"path":path,"available":true,"status":"unknown-format","schemaRecognized":false,"reason":reason,"readOnly":true}))
}
fn collect_reports(root: &Path, directory: &Path, depth: usize, reports: &mut Vec<Value>, unknown: &mut Vec<Value>) -> CoreResult<()> {
    if depth > 4 || reports.len() + unknown.len() >= 1000 { return Ok(()); }
    let mut paths = fs::read_dir(directory).map_err(|error|err("旧报告目录",error))?.filter_map(Result::ok).collect::<Vec<_>>();
    paths.sort_by_key(|entry|entry.file_name());
    for entry in paths {
        if reports.len() + unknown.len() >= 1000 { break; }
        let name = entry.file_name().to_string_lossy().to_string();
        if excluded(&name) || entry.file_type().is_ok_and(|kind|kind.is_symlink()) { continue; }
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind|kind.is_dir()) { collect_reports(root,&path,depth+1,reports,unknown)?; continue; }
        if !safe_file(root,&path) { continue; }
        let extension = path.extension().and_then(|value|value.to_str()).unwrap_or("").to_lowercase();
        if !["md","txt"].contains(&extension.as_str()) {
            unknown.push(json!({"path":path,"status":"unknown-format","reason":"此文件类型不作为旧历史报告读取"}));
            continue;
        }
        let relative = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\',"/");
        let bytes = identity(&path);
        let available = bytes["bytes"].as_u64().is_some_and(|length|length<=2*1024*1024);
        reports.push(json!({"id":format!("report-{}",&hash(relative.as_bytes())[..16]),"name":name,"date":path.parent().and_then(|parent|parent.file_name()).unwrap_or_default().to_string_lossy(),"reportPath":path,"relativePath":relative,"reportAvailable":available,"status":if available{"recognized"}else{"too-large"},"kind":"historical-report","source":"legacy-read-only","fileIdentity":bytes}));
        if reports.len() + unknown.len() >= 1000 { break; }
    }
    Ok(())
}
fn tasks(root: &Path) -> CoreResult<Vec<Value>> {
    let directory = root.join("research_tasks");
    if !directory.is_dir() || fs::symlink_metadata(&directory).is_ok_and(|metadata|metadata.file_type().is_symlink()) { return Ok(vec![]); }
    let mut rows = Vec::new();
    for entry in fs::read_dir(&directory).map_err(|error|err("旧任务目录",error))?.filter_map(Result::ok).take(100) {
        if excluded(&entry.file_name().to_string_lossy()) || !entry.file_type().is_ok_and(|kind|kind.is_dir()) { continue; }
        let path = entry.path().join("task_state.json");
        let mut row = json!({"id":entry.file_name().to_string_lossy(),"path":path,"status":"missing","readOnly":true});
        if path.exists() {
            row["status"] = json!("unknown-format");
            if safe_file(root,&path) {
                match source_json(&path) {
                    Ok(value) if value["schema_version"]==1 && value["name"].is_string() && value["task_type"].is_string() => {
                        row["status"] = json!("recognized");
                        for field in ["name","task_type","execution_status","schedule","heartbeat","report_directory"] { row[field] = value[field].clone(); }
                        row["sourceSha256"] = json!(hash(&fs::read(&path).map_err(|error|err("旧任务指纹",error))?));
                    },
                    Ok(_) => row["reason"] = json!("任务状态 JSON 的字段或版本不受支持"),
                    Err(reason) => row["reason"] = json!(reason),
                }
            } else { row["reason"] = json!("链接或目录边界不受支持，未读取"); }
        }
        rows.push(row);
    }
    rows.sort_by_key(|row|text(row,"id").to_string());
    Ok(rows)
}
fn history_rows(root: &Path) -> CoreResult<Value> {
    let mut items = Vec::new();
    let directory = root.join("reports");
    let mut unknown = Vec::new();
    if directory.is_dir() && !fs::symlink_metadata(&directory).is_ok_and(|metadata|metadata.file_type().is_symlink()) { collect_reports(root,&directory,0,&mut items,&mut unknown)?; }
    if let Ok(db) = read_database(root) {
        if let Ok(mut statement) = db.prepare("SELECT run_id,run_date,lookback_days,report_path,created_at FROM screening_runs ORDER BY created_at DESC LIMIT 1000") {
            let rows = statement.query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?,row.get::<_,Option<String>>(3)?,row.get::<_,String>(4)?))).map_err(|error|err("旧任务历史",error))?;
            for row in rows.flatten() {
                let (id,date,window,stored,created) = row;
                let mapped = stored.as_deref().and_then(|stored| {
                    let normalized = stored.replace('\\',"/");
                    let suffix = normalized.find("reports/").map(|index|&normalized[index..])?;
                    let path = root.join(suffix);
                    (safe_file(root,&path) && path.extension().and_then(|value|value.to_str()).is_some_and(|extension|["md","txt"].contains(&extension.to_lowercase().as_str()))).then_some(path)
                });
                if let Some(path)=mapped.as_ref() { items.retain(|item|text(item,"reportPath")!=path.to_string_lossy()); }
                let file_identity = mapped.as_ref().map(|path|identity(path));
                items.push(json!({"id":id,"date":date,"windowDays":window,"createdAt":created,"reportAvailable":mapped.is_some(),"reportPath":mapped,"fileIdentity":file_identity,"status":if mapped.is_some(){"recognized"}else{"missing"},"kind":"historical-run","source":"legacy-read-only"}));
            }
        }
    }
    items.sort_by(|left,right|text(right,"date").cmp(text(left,"date")));
    Ok(json!({"total":items.len(),"enumerationLimited":items.len()+unknown.len()>=1000,"items":items,"unknownFiles":unknown,"source":"legacy-read-only","sourceModified":false}))
}
pub(super) fn history(root: &Path, args: &Value) -> CoreResult<Value> {
    let root = root.canonicalize().map_err(|error|err("旧调研来源目录",error))?;
    if !root.is_dir() { return Err("请选择已有科研工作区文件夹".into()); }
    let mut result = history_rows(&root)?;
    let mut items = result["items"].as_array().cloned().unwrap_or_default();
    let run = text(args,"runId");
    if !run.is_empty() { items.retain(|row|row["id"]==run); }
    let total = items.len();
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    let items = items.into_iter().skip(offset).take(limit(args) as usize).collect::<Vec<_>>();
    result["items"]=json!(items); result["total"]=json!(total);
    Ok(result)
}
pub(super) fn inspect(path: &Path) -> CoreResult<Value> {
    let root = path.canonicalize().map_err(|error|err("旧调研来源目录",error))?;
    if !root.is_dir() { return Err("请选择已有科研工作区文件夹".into()); }
    let mut configs = Vec::new();
    for (kind,relative) in SOURCE_CONFIGS {
        let path = root.join(relative);
        let mut row = json!({"kind":kind,"path":path,"available":false,"status":"missing"});
        if path.exists() {
            row["status"] = json!("unknown-format");
            if safe_file(&root,&path) {
                match source_json(&path) {
                    Ok(value) if match kind {
                        "research-profile" => value["schema_version"]==1 && value["thesis_title"].is_string(),
                        "query-groups" => matches!(value["schema_version"].as_u64(),Some(1|2)) && value["groups"].is_array(),
                        "priority-journals" => value.is_object() && ["high","medium","additional"].iter().any(|field|value[field].is_array()),
                        "extension-reading" => (value["version"].is_number() || value["version"].is_string()) && value["enabled"].is_boolean(),
                        _ => false,
                    } => {
                        row["available"]=json!(true); row["status"]=json!("recognized"); row["schemaVersion"]=value["schema_version"].clone();
                        row["sha256"]=json!(hash(&fs::read(&path).map_err(|error|err("旧配置指纹",error))?));
                    },
                    Ok(_) => row["reason"]=json!("配置 JSON 的字段或版本不受支持"),
                    Err(reason) => row["reason"]=json!(reason),
                }
            } else { row["reason"]=json!("链接或目录边界不受支持，未读取"); }
        }
        configs.push(row);
    }
    let database = database_status(&root);
    let tasks = tasks(&root)?;
    let history = history_rows(&root)?;
    let read_allowed = configs.iter().any(|row|row["available"]==true) || database["schemaRecognized"]==true || tasks.iter().any(|row|row["status"]=="recognized") || history["total"].as_u64().unwrap_or(0)>0;
    let import_allowed = configs.iter().take(3).all(|row|row["available"]==true);
    let fingerprint = hash(json!({"root":root,"configs":configs,"databaseIdentity":identity(&root.join("data/runtime/literature_registry.sqlite")),"walIdentity":identity(&root.join("data/runtime/literature_registry.sqlite-wal")),"shmIdentity":identity(&root.join("data/runtime/literature_registry.sqlite-shm")),"tasks":tasks,"history":history}).to_string().as_bytes());
    let mut reasons = vec!["只读识别来源；原脚本、凭据、归档和系统调度均未读取或执行，接管保持未开放".to_string()];
    if !read_allowed { reasons.push("未识别到受支持的旧配置、任务或历史报告；请查看各项的缺失与未知格式说明".into()); }
    if !import_allowed { reasons.push("完整策略配置缺失或格式未知，配置导入不可用；可用资料仍可只读关联".into()); }
    let profile = if configs[0]["available"]==true { source_json(&root.join(SOURCE_CONFIGS[0].1))? } else { json!({}) };
    let visible_history=history["items"].as_array().into_iter().flatten().take(20).cloned().collect::<Vec<_>>();
    Ok(json!({"id":format!("legacy-{}",&hash(root.to_string_lossy().replace('\\',"/").to_lowercase().as_bytes())[..16]),"path":root,"kind":"legacy-research","name":root.file_name().unwrap_or_default().to_string_lossy(),"database":database,"configs":configs,"tasks":tasks,"schedules":[],"history":visible_history,"historyTotal":history["total"],"historyEnumerationLimited":history["enumerationLimited"],"unknownFiles":history["unknownFiles"],"paths":{"database":root.join("data/runtime/literature_registry.sqlite"),"reports":root.join("reports"),"tasks":root.join("research_tasks"),"queries":root.join(SOURCE_CONFIGS[1].1)},"policy":{"schemaVersion":profile["schema_version"],"topic":profile["thesis_title"],"weights":profile["classification"]["weights"]},"compatibility":{"readAllowed":read_allowed,"importAllowed":import_allowed,"adoptAllowed":false,"reasons":reasons},"fingerprint":fingerprint,"skippedDirectories":[".git",".codex","archives","backups"],"originalRunnerRead":false,"credentialsRead":false,"sourceModified":false}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, io::Read};
    use sha2::{Digest, Sha256};

    fn write(root: &Path, relative: &str, content: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    fn fingerprints(root: &Path) -> BTreeMap<String, String> {
        fn visit(root: &Path, directory: &Path, result: &mut BTreeMap<String,String>) {
            if !directory.is_dir() { return; }
            for entry in fs::read_dir(directory).unwrap().filter_map(Result::ok) {
                if excluded(&entry.file_name().to_string_lossy()) || entry.file_type().is_ok_and(|kind|kind.is_symlink()) { continue; }
                let path=entry.path();
                if path.is_dir() { visit(root,&path,result); continue; }
                let relative=path.strip_prefix(root).unwrap().to_string_lossy().replace('\\',"/");
                let readable=SOURCE_CONFIGS.iter().any(|(_,source)|*source==relative) || relative.ends_with("/task_state.json") || ["data/runtime/literature_registry.sqlite","data/runtime/literature_registry.sqlite-wal","data/runtime/literature_registry.sqlite-shm"].contains(&relative.as_str()) || relative.starts_with("reports/")&&path.extension().and_then(|value|value.to_str()).is_some_and(|extension|["md","txt"].contains(&extension));
                if !readable { result.insert(relative,"enumerated-only-not-read".into()); continue; }
                let mut file=fs::File::open(&path).unwrap(); let mut digest=Sha256::new(); let mut buffer=[0u8;65536];
                loop { let count=file.read(&mut buffer).unwrap(); if count==0 {break;} digest.update(&buffer[..count]); }
                result.insert(relative,format!("{:x}",digest.finalize()));
            }
        }
        let mut result=BTreeMap::new();
        for directory in ["data/config","data/runtime","research_tasks","reports"] { visit(root,&root.join(directory),&mut result); }
        result
    }
    #[test]
    fn legacy_sources_accept_task_and_reports_without_database_and_preserve_files() {
        let temporary=tempfile::tempdir().unwrap();
        let root=temporary.path().join("legacy");
        write(&root,"data/config/current_research_profile.json",r#"{"schema_version":1,"thesis_title":"Synthetic research"}"#);
        write(&root,"data/config/uq_query_groups.json","{broken json");
        write(&root,"research_tasks/manual/task_state.json",r#"{"schema_version":1,"name":"Manual research","task_type":"manual_chat","execution_status":"completed","schedule":null}"#);
        write(&root,"research_tasks/unknown/task_state.json",r#"{"unknown":true}"#);
        write(&root,"reports/manual/2026-12-01/report.md","# Historical report\n\nOriginal result.");
        write(&root,"reports/archive/old.md","# Must be skipped");
        write(&root,"reports/manual/credentials.txt","Never read this sentinel");
        write(&root,".codex/automations/task/automation.toml","Never read or execute");
        write(&root,"data/automation/run_uq_automation.py","Never read or execute");
        let before=fingerprints(&root);
        let checked=inspect(&root).unwrap();
        assert_eq!(checked["compatibility"]["readAllowed"],true);
        assert_eq!(checked["compatibility"]["importAllowed"],false);
        assert_eq!(checked["database"]["status"],"missing");
        assert_eq!(checked["configs"][0]["status"],"recognized");
        assert_eq!(checked["configs"][1]["status"],"unknown-format");
        assert_eq!(checked["configs"][2]["status"],"missing");
        assert_eq!(checked["historyTotal"],1);
        assert_eq!(checked["tasks"][0]["execution_status"],"completed");
        assert_eq!(checked["tasks"][1]["status"],"unknown-format");
        assert_eq!(checked["originalRunnerRead"],false);
        assert_eq!(checked["credentialsRead"],false);
        assert_eq!(checked["schedules"],json!([]));
        assert_eq!(fingerprints(&root),before);
        let records=history(&root,&json!({"runId":checked["history"][0]["id"],"limit":1})).unwrap();
        assert_eq!(records["items"].as_array().unwrap().len(),1);
        assert_eq!(fs::read_to_string(text(&records["items"][0],"reportPath")).unwrap(),"# Historical report\n\nOriginal result.");
    }
    #[test]
    fn history_lookup_uses_canonical_source_identity_without_relaxing_boundaries() {
        let temporary=tempfile::tempdir().unwrap(); let root=temporary.path().join("legacy");
        write(&root,"reports/manual/report.md","# Original report");
        write(&root,"reports/archive/archived.md","# Skipped archive");
        let before=fingerprints(&root);
        let canonical=root.canonicalize().unwrap();
        let canonical_history=history(&canonical,&json!({"limit":1})).unwrap();
        assert_eq!(canonical_history["total"],1);
        let args=json!({"runId":canonical_history["items"][0]["id"],"limit":1});
        let direct=history(&root,&args).unwrap();
        let dotted=history(&root.join("."),&args).unwrap();
        assert_eq!(direct["items"],canonical_history["items"]);
        assert_eq!(dotted["items"],canonical_history["items"]);
        assert!(std::path::PathBuf::from(text(&direct["items"][0],"reportPath")).starts_with(&canonical));
        assert_eq!(history(&root,&json!({"runId":"unrelated-report","limit":1})).unwrap()["total"],0);
        assert_eq!(fingerprints(&root),before);
    }
    #[test]
    fn legacy_fingerprint_covers_reports_outside_the_visible_twenty() {
        let temporary=tempfile::tempdir().unwrap(); let root=temporary.path().join("legacy");
        for index in 0..25 { write(&root,&format!("reports/{index:02}/report.md"),"# Original report"); }
        let before=inspect(&root).unwrap();
        assert_eq!(before["history"].as_array().unwrap().len(),20);
        assert_eq!(before["historyTotal"],25);
        write(&root,"reports/00/report.md","# Original report with a later correction");
        let after=inspect(&root).unwrap();
        assert_eq!(before["history"],after["history"]);
        assert_ne!(before["fingerprint"],after["fingerprint"]);
    }
    #[test]
    fn legacy_import_skips_unknown_optional_configuration_and_keeps_tasks_paused() {
        let temporary=tempfile::tempdir().unwrap(); let root=temporary.path().join("legacy");
        write(&root,SOURCE_CONFIGS[0].1,r#"{"schema_version":1,"thesis_title":"Synthetic research"}"#);
        write(&root,SOURCE_CONFIGS[1].1,r#"{"schema_version":1,"groups":[]}"#);
        write(&root,SOURCE_CONFIGS[2].1,r#"{"high":[]}"#);
        write(&root,SOURCE_CONFIGS[3].1,"{not supported json");
        let before=fingerprints(&root); let checked=inspect(&root).unwrap();
        assert_eq!(checked["compatibility"]["importAllowed"],true);
        assert_eq!(checked["configs"][3]["status"],"unknown-format");
        let core=crate::Core::open(temporary.path().join("app")).unwrap();
        let imported=core.call("automation.workspace.import",json!({"path":root,"expectedFingerprint":checked["fingerprint"]})).unwrap();
        let destination=std::path::PathBuf::from(text(&imported["connection"],"configurationPath"));
        assert!(destination.join("current_research_profile.json").is_file());
        assert!(!destination.join("extension_reading_config.json").exists());
        assert_eq!(imported["tasks"][0]["status"],"paused");
        assert_eq!(fingerprints(&root),before);
    }
    #[test]
    fn legacy_wal_source_is_skipped_without_creating_or_changing_side_files() {
        let temporary=tempfile::tempdir().unwrap(); let root=temporary.path().join("legacy");
        write(&root,"data/runtime/literature_registry.sqlite","database sentinel");
        write(&root,"data/runtime/literature_registry.sqlite-wal","wal sentinel");
        write(&root,"data/runtime/literature_registry.sqlite-shm","shm sentinel");
        write(&root,"reports/history.md","# Available history");
        let before=fingerprints(&root); let checked=inspect(&root).unwrap();
        assert!(text(&checked["database"],"reason").contains("WAL"));
        assert_eq!(checked["compatibility"]["readAllowed"],true);
        assert_eq!(checked["historyTotal"],1);
        assert_eq!(fingerprints(&root),before);
    }
    #[test]
    #[ignore = "requires explicit real read-only legacy source directory"]
    fn legacy_sources_real_root_is_read_only_and_recognizes_existing_materials() {
        let source=std::env::var("RWB_LEGACY_SOURCE_ROOT").expect("Set RWB_LEGACY_SOURCE_ROOT explicitly; writes stay in isolated test roots");
        let root=Path::new(&source);
        let before=fingerprints(root);
        let checked=inspect(root).unwrap();
        assert_eq!(checked["compatibility"]["readAllowed"],true);
        assert!(checked["configs"].as_array().unwrap().iter().any(|row|row["status"]=="recognized"));
        assert!(checked["tasks"].as_array().unwrap().iter().any(|row|row["status"]=="recognized"));
        assert!(checked["historyTotal"].as_u64().unwrap()>0);
        assert_eq!(checked["credentialsRead"],false);
        assert_eq!(checked["originalRunnerRead"],false);
        assert_eq!(checked["compatibility"]["adoptAllowed"],false);
        assert_eq!(fingerprints(root),before);
        println!("legacy real-root receipt: {}",json!({"path":source,"configs":checked["configs"],"tasks":checked["tasks"],"database":checked["database"],"historyTotal":checked["historyTotal"],"fingerprintedSourceFiles":before.len(),"sourceUnchanged":true,"credentialsRead":false,"originalRunnerRead":false}));
    }
}
