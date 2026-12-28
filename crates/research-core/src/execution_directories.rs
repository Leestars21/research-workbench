//! Execution locations are preferences for new tasks, separate from data and source paths.
use crate::{err, now, text, Core, CoreResult};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const FEATURES: [&str; 2] = ["research", "automation"];
const KINDS: [(&str, &str, &str); 3] = [
    ("agent", "Agent 默认执行目录", "agent-workspace"),
    ("research", "文献调研执行目录", "research-workspace"),
    ("automation", "自动化任务执行目录", "automation-workspace"),
];

impl Core {
    pub(crate) fn execution_directories(&self) -> CoreResult<Value> {
        let settings = self.settings()?;
        let functions = settings["functionWorkingDirectories"].as_object();
        let global = settings["agentWorkingDirectory"].as_str().filter(|path| !path.trim().is_empty());
        let global_path = global.map(PathBuf::from).unwrap_or_else(|| self.paths.root.clone());
        let items = KINDS.into_iter().map(|(kind, label, recommended)| {
            let configured = if kind == "agent" { global } else {
                functions.and_then(|values| values.get(kind)).and_then(Value::as_str).filter(|path| !path.trim().is_empty())
            };
            json!({"key":kind,"label":label,"configuredPath":configured,"path":configured.map(PathBuf::from).unwrap_or_else(||global_path.clone()),
                "source":if configured.is_some(){"configured"}else if global.is_some(){"global"}else{"workspace"},
                "recommendedPath":self.paths.root.join(recommended),"historicalDirectoriesChanged":false})
        }).collect::<Vec<_>>();
        Ok(json!({"items":items,"settings":{"agentWorkingDirectory":settings["agentWorkingDirectory"],"functionWorkingDirectories":settings["functionWorkingDirectories"]},
            "managedSkillDirectory":self.paths.vault_dir.join("skills"),"workspaceDirectory":self.paths.root,"historicalDirectoriesChanged":false}))
    }

    pub(crate) fn check_execution_directory(&self, args: &Value) -> CoreResult<Value> {
        self.check_execution_path(Path::new(text(args, "path")))
    }

    fn check_execution_path(&self, path: &Path) -> CoreResult<Value> {
        crate::directory_settings::validate_output_path(path)?;
        let requested = crate::workspaces::normalized_path(path)?;
        let settings = self.settings()?;
        let (_, mineru) = self.mineru_root_report();
        let mut sources: Vec<PathBuf> = mineru["candidates"].as_array().into_iter().flatten()
            .filter(|candidate| text(candidate, "origin") != "workspace-cache")
            .filter_map(|candidate| candidate["path"].as_str()).map(PathBuf::from).collect();
        if let Some(zotero) = self.zotero_data_dir() { sources.push(zotero); }
        if let Some(connections) = settings["automationConnections"]["items"].as_array() {
            sources.extend(connections.iter().filter(|connection| text(connection, "disconnectedAt").is_empty())
                .filter_map(|connection| connection["path"].as_str()).map(PathBuf::from));
        }
        if let Some(roles) = settings["researchRoles"]["items"].as_array() {
            sources.extend(roles.iter().filter(|role| text(&role["origin"], "kind") == "source-policy-read-only")
                .filter_map(|role| role["sourceWorkspace"].as_str()).filter(|path| !path.trim().is_empty()).map(PathBuf::from));
        }
        {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
            let mut statement = db.prepare("SELECT cache_dir FROM mineru_overrides").map_err(|error| err("解析来源目录", error))?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0)).map_err(|error| err("解析来源目录", error))?;
            for row in rows { sources.push(PathBuf::from(row.map_err(|error| err("解析来源目录", error))?)); }
        }
        for source in sources {
            let source = crate::workspaces::normalized_path(&source)?;
            let owned_cache = crate::workspaces::normalized_path(&self.paths.cache_dir)?;
            if source == owned_cache || source.starts_with(&(owned_cache + "/")) { continue; }
            if requested == source || requested.starts_with(&(source + "/")) {
                return Err("执行目录不能使用 Zotero、MinerU 或外部调研的原始资料目录。请选择独立工作目录。".into());
            }
        }
        crate::directory_settings::check_output_path(path)
    }

    pub(crate) fn validate_execution_agent_directory(&self, value: &Value) -> CoreResult<Value> {
        let path = crate::agent_identity::working_directory(value)?;
        if let Some(path) = path.as_str() {
            let result = self.check_execution_path(Path::new(path))?;
            if result["readable"] != true || result["writable"] != true { return Err("执行目录无法读取或写入，请检查权限。".into()); }
        }
        Ok(path)
    }

    pub(crate) fn validate_execution_directory_settings(&self, value: &Value) -> CoreResult<Value> {
        if value.is_null() { return Ok(json!({})); }
        let values = value.as_object().ok_or("功能工作目录需要包含用途和路径的配置。")?;
        let mut checked = serde_json::Map::new();
        for (kind, path) in values {
            if !FEATURES.contains(&kind.as_str()) { return Err("未知的功能执行目录用途。".into()); }
            let path = crate::agent_identity::working_directory(path)?;
            if let Some(path) = path.as_str() {
                let result = self.check_execution_path(Path::new(path))?;
                if result["readable"] != true || result["writable"] != true { return Err("执行目录无法读取或写入，请检查权限。".into()); }
            }
            checked.insert(kind.clone(), path);
        }
        Ok(Value::Object(checked))
    }

    pub(crate) fn set_execution_directory(&self, args: &Value) -> CoreResult<Value> {
        let kind = text(args, "kind");
        if !KINDS.iter().any(|entry| entry.0 == kind) { return Err("请选择执行目录的用途。".into()); }
        let chosen = text(args, "path").trim();
        let path = if chosen.is_empty() { Value::Null } else {
            let result = self.check_execution_path(Path::new(chosen))?;
            if result["exists"] != true { return Err("执行目录不存在，请确认创建后再保存。".into()); }
            if result["readable"] != true || result["writable"] != true { return Err("执行目录无法读取或写入，请检查权限。".into()); }
            json!(chosen)
        };
        if kind == "agent" { self.put_setting("agentWorkingDirectory", &path)?; }
        else {
            let mut db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error| err("保存执行目录", error))?;
            let previous: Option<String> = tx.query_row("SELECT value FROM settings WHERE key='functionWorkingDirectories'", [], |row| row.get(0)).optional().map_err(|error| err("读取执行目录", error))?;
            let mut functions = previous.map(|value| serde_json::from_str::<Value>(&value)).transpose().map_err(|error| err("执行目录配置", error))?.filter(|value| !value.is_null()).unwrap_or(json!({}));
            let values = functions.as_object_mut().ok_or("功能执行目录配置无效，请重新保存。")?;
            if path.is_null() { values.remove(kind); } else { values.insert(kind.to_string(), path); }
            tx.execute("INSERT INTO settings(key,value,updated_at) VALUES('functionWorkingDirectories',?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at", params![functions.to_string(), now()]).map_err(|error| err("保存执行目录", error))?;
            tx.commit().map_err(|error| err("保存执行目录", error))?;
        }
        self.execution_directories()
    }

    pub(crate) fn initialize_execution_directory(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true { return Err("创建执行目录需要确认。".into()); }
        if !KINDS.iter().any(|entry| entry.0 == text(args, "kind")) { return Err("请选择执行目录的用途。".into()); }
        let path = Path::new(text(args, "path"));
        self.check_execution_path(path)?;
        let existed = path.exists();
        self.call("directories.create", json!({"path":path,"confirmed":true}))?;
        let mut result = self.set_execution_directory(args)?;
        result["initialized"] = json!(true);
        result["directoryCreated"] = json!(!existed);
        result["existingFilesPreserved"] = json!(true);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn execution_preferences_reopen_without_changing_old_directories_or_schema() {
        let temp = tempfile::tempdir().unwrap();
        let core = Core::open(temp.path().join("workspace")).unwrap();
        core.put_setting("zoteroProfileDiscovery", &json!(false)).unwrap();
        let global = temp.path().join("global"); let research = temp.path().join("research");
        fs::create_dir(&global).unwrap(); fs::create_dir(&research).unwrap();
        fs::write(global.join("existing.md"), b"original user file").unwrap();
        let project = core.call("projects.save", json!({"name":"Original project","workingDirectory":global})).unwrap();
        let session = core.call("reading.create", json!({"title":"Historical directory","cwd":global})).unwrap()["session"].clone();
        let provider = json!({"adapter":"app-server","threadId":"original-thread","retention":"retained","confirmedRetention":null,"cwd":global});
        core.call("reading.save", json!({"sessionId":session["id"],"expectedRevision":session["revision"],"providerConversation":provider,"draft":"Original draft"})).unwrap();
        core.call("directories.execution.set", json!({"kind":"agent","path":global})).unwrap();
        core.call("directories.execution.set", json!({"kind":"research","path":research})).unwrap();
        let root = core.paths.root.clone();
        drop(core);
        let reopened = Core::open(root).unwrap();
        let items = reopened.call("directories.execution.get", json!({})).unwrap();
        assert_eq!(items["items"][1]["path"], json!(research));
        assert_eq!(items["items"][2]["path"], json!(global));
        reopened.call("directories.execution.set", json!({"kind":"research","path":""})).unwrap();
        assert_eq!(reopened.call("directories.execution.get", json!({})).unwrap()["items"][1]["path"], json!(global));
        let reading = reopened.call("reading.get", json!({"sessionId":session["id"]})).unwrap();
        assert_eq!(reading["session"]["cwd"], json!(global));
        assert_eq!(reading["session"]["providerConversation"], provider);
        assert_eq!(reading["session"]["draft"], "Original draft");
        assert_eq!(reopened.call("projects.get", json!({"id":project["id"]})).unwrap()["project"]["workingDirectory"], json!(global));
        assert_eq!(fs::read(global.join("existing.md")).unwrap(), b"original user file");
        let version: i64 = reopened.db.lock().unwrap().query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
        assert_eq!(version, 6);
    }

    #[test]
    fn initialization_requires_confirmation_and_preserves_existing_files() {
        let temp = tempfile::tempdir().unwrap(); let core = Core::open(temp.path().join("workspace")).unwrap();
        core.put_setting("zoteroProfileDiscovery", &json!(false)).unwrap();
        let directory = temp.path().join("new-agent");
        assert!(core.call("directories.execution.initialize", json!({"kind":"agent","path":directory})).is_err());
        assert!(!directory.exists());
        assert!(core.call("directories.execution.set", json!({"kind":"agent","path":directory})).is_err());
        core.call("directories.execution.initialize", json!({"kind":"agent","path":directory,"confirmed":true})).unwrap();
        fs::write(directory.join("AGENTS.md"), b"user rules").unwrap();
        core.call("directories.execution.initialize", json!({"kind":"agent","path":directory,"confirmed":true})).unwrap();
        assert_eq!(fs::read(directory.join("AGENTS.md")).unwrap(), b"user rules");
        assert_eq!(fs::read_dir(directory).unwrap().count(), 1);
        assert!(core.call("directories.execution.set", json!({"kind":"agent","path":"relative"})).is_err());
    }

    #[test]
    fn external_mineru_and_zotero_sources_are_rejected_without_writes() {
        let temp = tempfile::tempdir().unwrap(); let core = Core::open(temp.path().join("workspace")).unwrap();
        core.put_setting("zoteroProfileDiscovery", &json!(false)).unwrap();
        let source = temp.path().join("mineru"); fs::create_dir(&source).unwrap(); fs::write(source.join("full.md"), b"external original").unwrap();
        core.put_setting("mineruRoot", &json!(source)).unwrap();
        assert!(core.call("directories.execution.set", json!({"kind":"research","path":source})).is_err());
        assert!(core.call("directories.execution.check", json!({"path":source})).is_err());
        assert!(core.call("settings.set", json!({"key":"agentWorkingDirectory","value":source})).is_err());
        assert!(core.call("settings.set", json!({"key":"functionWorkingDirectories","value":{"research":source}})).is_err());
        assert!(core.call("directories.execution.initialize", json!({"kind":"agent","path":source.join("created"),"confirmed":true})).is_err());
        assert!(!source.join("created").exists());
        assert_eq!(fs::read_dir(&source).unwrap().count(), 1);
        assert_eq!(fs::read(source.join("full.md")).unwrap(), b"external original");
        assert!(core.validate_execution_directory_settings(&json!({"unsupported":temp.path()})).is_err());
        let zotero = temp.path().join("zotero"); fs::create_dir(&zotero).unwrap(); fs::write(zotero.join("zotero.sqlite"), b"external original library").unwrap();
        assert!(core.call("directories.execution.check", json!({"path":zotero})).is_err());
        assert_eq!(fs::read_dir(zotero).unwrap().count(), 1);
    }

    #[test]
    fn single_attachment_mineru_sources_are_rejected_but_owned_cache_is_available() {
        let (temp, core) = crate::test_support::core();
        let source = temp.path().join("attachment-source"); fs::create_dir(&source).unwrap(); fs::write(source.join("full.md"), b"original attachment").unwrap();
        core.db.lock().unwrap().execute("INSERT INTO mineru_overrides VALUES('ATTACH','paper',?1,'{}','original')", params![source.to_string_lossy()]).unwrap();
        assert!(core.call("directories.execution.check", json!({"path":source})).is_err());
        assert!(core.call("directories.execution.initialize", json!({"kind":"automation","path":source.join("created"),"confirmed":true})).is_err());
        assert_eq!(fs::read_dir(source).unwrap().count(), 1);
        assert_eq!(core.call("directories.execution.check", json!({"path":core.paths.cache_dir})).unwrap()["writable"], true);
    }

    #[test]
    fn saved_missing_legacy_paths_are_loaded_without_rewriting_them() {
        let (temp, core) = crate::test_support::core();
        let original = temp.path().join("legacy-missing-directory");
        core.put_setting("agentWorkingDirectory", &json!(original)).unwrap();
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        assert_eq!(reopened.call("directories.execution.get", json!({})).unwrap()["items"][0]["path"], json!(original));
        assert_eq!(reopened.get_setting("agentWorkingDirectory").unwrap(), Some(json!(original)));
        assert!(!original.exists());
    }

    #[test]
    fn concurrent_function_directory_updates_preserve_both_choices() {
        use std::sync::{Arc, Barrier};
        let (temp, core) = crate::test_support::core();
        core.put_setting("functionWorkingDirectories", &Value::Null).unwrap();
        let first = Arc::new(core);
        let second = Arc::new(Core::open(temp.path()).unwrap());
        let research = temp.path().join("research"); let automation = temp.path().join("automation");
        fs::create_dir(&research).unwrap(); fs::create_dir(&automation).unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let workers = [(first.clone(), "research", research.clone()), (second, "automation", automation.clone())].into_iter().map(|(core, kind, path)| {
            let barrier = barrier.clone();
            std::thread::spawn(move || { barrier.wait(); core.call("directories.execution.set", json!({"kind":kind,"path":path})).unwrap(); })
        }).collect::<Vec<_>>();
        for worker in workers { worker.join().unwrap(); }
        let values = first.get_setting("functionWorkingDirectories").unwrap().unwrap();
        assert_eq!(values["research"], json!(research));
        assert_eq!(values["automation"], json!(automation));
    }
}
