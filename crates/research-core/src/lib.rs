mod attachments;
mod agent_route_settings;
mod annotation_api;
mod annotation_sync;
#[cfg(test)]
mod attachment_tests;
mod context;
mod context_analysis;
mod diagnostics;
#[cfg(test)]
mod context_tests;
#[cfg(test)]
mod mineru_tests;
mod discovery;
mod search_services;
mod business_tools;
mod evidence;
mod fulltext;
mod html_notes;
mod research_state;
mod knowledge;
mod journals;
mod library_order;
mod local_library;
mod local_capture;
mod mcp_readonly;
pub use mcp_readonly::{is_mcp_command, McpGate};
mod library_migration;
#[path = "../../../runtime/csl_host.rs"]
pub mod csl_host;
#[cfg(test)]
mod local_library_integration_tests;
#[cfg(test)]
mod knowledge_tests;
mod metadata;
#[cfg(test)]
mod metadata_tests;
mod mineru;
mod providers;
mod provider_import;
mod provider_import_runtime;
mod provider_stream;
mod provider_probes;
mod native_agent;
#[cfg(test)]
mod native_agent_tests;
#[cfg(test)]
mod provider_g1_import_tests;
#[cfg(test)]
mod provider_g1_http_tests;
#[cfg(test)]
mod provider_g1_boundaries_tests;
mod research;
mod secrets;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;
#[cfg(test)]
mod workspace_tests;
mod summaries;
mod translate;
mod zotero;
mod workspaces;
mod legacy_workspace;
mod application_help;
mod release_defaults;
mod research_roles;
mod sources;
mod reading;
mod agent_identity;
mod source_facts;
mod reading_zotero;
mod note_sync;
mod note_projection;
mod backup_restore;
mod sqlite_snapshot_target;
#[cfg(test)]
mod sqlite_snapshot_target_tests;
#[cfg(test)]
mod longpath_backup_tests;
#[cfg(test)]
mod longpath_test_fixture;
#[cfg(test)]
mod longpath_manifest_tests;
mod local_lifecycle;
mod projects;
mod model_runs;
mod config_targets;
mod managed_files;
mod skills;
mod project_knowledge;
mod project_repository;
#[cfg(test)]
mod project_repository_tests;
mod journal_club;
mod journal_club_figures;
#[cfg(test)]
mod journal_club_tests;
#[cfg(test)]
mod managed_files_tests;
#[cfg(test)]
mod skill_tests;
#[cfg(test)]
mod skill_lifecycle_tests;
#[cfg(test)]
mod model_run_tests;
#[cfg(test)]
mod backup_restore_tests;
mod directory_settings;
mod execution_directories;
mod output_directories;
#[cfg(test)]
mod continuous_migration_tests;
#[cfg(test)]
mod upgrade_closeout_tests;
#[cfg(test)]
mod agent_data_compatibility_tests;
#[cfg(test)]
mod config_target_tests;
#[cfg(test)]
mod reading_integration_tests;
pub use legacy_workspace::inspect_legacy_workspace;
pub use workspaces::{CorePaths, WorkspaceRegistry, create_workspace, inspect_workspace, workspace_id, workspace_descriptor};
pub use directory_settings::{record_migration_switch, record_migration_failure, MigrationWriteGuard};
pub use workspaces::same_path as same_workspace_path;

use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub type CoreResult<T> = Result<T, String>;
pub const SCHEMA_VERSION: i64 = 8;

/// Keep the historical data directory stable across application and database versions.
pub fn development_default_root() -> Option<PathBuf> {
    application_data_root().ok()
}

pub fn application_data_root() -> CoreResult<PathBuf> {
    persistent_application_root(dirs::data_local_dir())
}

fn persistent_application_root(local_data: Option<PathBuf>) -> CoreResult<PathBuf> {
    let directory = local_data.filter(|path| path.is_absolute()).ok_or(
        "无法确定本机持久化应用数据目录，请通过 RWB_DATA_DIR 或 --data-dir 指定绝对目录；未使用临时目录保存数据"
    )?;
    Ok(directory.join("ResearchWorkbenchDev"))
}

pub fn default_workspace_root(bootstrap: &Path) -> PathBuf {
    if development_default_root().is_some_and(|directory| workspaces::same_path(&directory, bootstrap)) {
        bootstrap.join("workspaces/default")
    } else {
        bootstrap.to_path_buf()
    }
}
pub struct Core {
    pub(crate) root: PathBuf,
    pub(crate) paths: CorePaths,
    pub(crate) shell_data_directory: Option<PathBuf>,
    pub(crate) db: Mutex<Connection>,
    pub(crate) http: reqwest::blocking::Client,
    /// Loopback-only client that never uses a system proxy (Zotero Local API).
    pub(crate) local_http: reqwest::blocking::Client,
    pub(crate) mineru_catalog: Mutex<Option<std::sync::Arc<mineru::Catalog>>>,
    /// Short-lived memo of values derived from Zotero profile files and response headers.
    pub(crate) zotero_memo: Mutex<zotero::Memo>,
    pub(crate) journal_refresh: Mutex<journals::RefreshState>,
    pub(crate) secrets: secrets::SecretStore,
    pub(crate) provider_mutation: Mutex<()>,
    pub(crate) provider_batches: Mutex<std::collections::HashMap<String, Value>>,
    /// Requests the user asked to stop, by the request id the caller chose.
    /// Request ids the user asked to stop, with the time of the request.
    pub(crate) cancellations: Mutex<std::collections::HashMap<String, std::time::Instant>>,
    /// Disk running records may belong to interrupted or other instances.
    pub(crate) active_model_runs: Mutex<std::collections::HashSet<String>>,
    /// OS locks keep a group-meeting attempt active across Core instances and windows.
    pub(crate) model_activity_locks: Mutex<std::collections::HashMap<String, std::fs::File>>,
}

pub(crate) fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
pub(crate) fn id(prefix: &str) -> String {
    format!(
        "{prefix}-{}",
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    )
}
pub(crate) fn err(module: &str, e: impl std::fmt::Display) -> String {
    format!("{module}：{e}")
}
pub(crate) fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}
pub(crate) fn limit(v: &Value) -> usize {
    v.get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 100) as usize
}
pub(crate) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(crate) fn normalized_doi(value: &str) -> String {
    value
        .trim()
        .to_lowercase()
        .trim_start_matches("https://doi.org/")
        .trim_start_matches("http://doi.org/")
        .trim_start_matches("doi:")
        .trim()
        .to_string()
}
pub(crate) fn normalized_title(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn initialize_wal(db: &Connection) -> CoreResult<()> {
    let started = std::time::Instant::now();
    loop {
        match db.query_row("PRAGMA journal_mode=WAL", [], |row| row.get::<_, String>(0)) {
            Ok(mode) if mode.eq_ignore_ascii_case("wal") => return Ok(()),
            Ok(mode) => return Err(format!("SQLite WAL初始化：数据库返回了 {mode} 模式")),
            Err(error) => {
                let busy = matches!(error.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked));
                if !busy || started.elapsed() >= std::time::Duration::from_secs(10) {
                    return Err(err("SQLite WAL初始化", error));
                }
                // Concurrent first opens can bypass busy_timeout while changing journal mode.
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    }
}

/// Feature modules own their operations and their tables. Each entry lives in the module's
/// own file, so a feature can grow without touching this file.
///
/// A module schema may only contain `CREATE TABLE|VIRTUAL TABLE|INDEX|TRIGGER IF NOT EXISTS`
/// statements for names no other module uses, one statement per line. Columns added later
/// to a table that has already shipped go into `ADDED_COLUMNS`.
const MODULE_SCHEMAS: [&str; 15] = [
    local_capture::SCHEMA,
    local_library::SCHEMA,
    context::SCHEMA,
    diagnostics::SCHEMA,
    providers::SCHEMA,
    research::SCHEMA,
    summaries::SCHEMA,
    translate::SCHEMA,
    journals::SCHEMA,
    local_lifecycle::SCHEMA,
    model_runs::SCHEMA,
    skills::SCHEMA,
    project_knowledge::SCHEMA,
    journal_club::SCHEMA,
    journal_club_figures::SCHEMA,
];
/// How long a cancel mark is kept when its operation never removes it. Longer than any
/// single Core operation runs.
const CANCEL_MARK_LIFETIME: std::time::Duration = std::time::Duration::from_secs(3600);
type ModuleOps = fn(&Core, &str, &Value) -> Option<CoreResult<Value>>;
const MODULE_OPS: [ModuleOps; 29] = [
    Core::local_capture_ops,
    Core::local_library_ops,
    Core::library_migration_ops,
    Core::native_agent_ops,
    Core::context_ops,
    Core::context_analysis_ops,
    Core::diagnostics_ops,
    Core::provider_ops,
    Core::research_ops,
    Core::summary_ops,
    Core::translate_ops,
    Core::source_ops,
    Core::reading_ops,
    Core::reading_zotero_ops,
    Core::note_sync_ops,
    Core::annotation_sync_ops,
    Core::journal_ops,
    Core::research_role_ops,
    Core::local_lifecycle_ops,
    Core::project_ops,
    Core::directory_ops,
    Core::model_run_ops,
    Core::business_tool_ops,
    Core::skill_ops,
    Core::research_search_ops,
    Core::project_knowledge_ops,
    Core::project_repository_ops,
    Core::journal_club_ops,
    Core::journal_club_figure_ops,
];
/// The base schema followed by the tables of every feature module.
pub(crate) fn schema_sql() -> String {
    let mut sql = include_str!("schema.sql").to_string();
    for part in MODULE_SCHEMAS {
        sql.push('\n');
        sql.push_str(part);
    }
    sql
}

/// Columns added to tables that already exist in older workspaces.
const ADDED_COLUMNS: [(&str, &str, &str); 6] = [
    ("chunks", "attachment_key", "TEXT NOT NULL DEFAULT ''"),
    ("chunks", "kind", "TEXT NOT NULL DEFAULT ''"),
    ("chunks", "section_id", "TEXT NOT NULL DEFAULT ''"),
    ("chunks", "block_index", "INTEGER"),
    ("chunks", "raw", "TEXT"),
    ("chunks", "quote_source", "TEXT NOT NULL DEFAULT ''"),
];
pub(crate) fn schema_tables() -> Vec<String> {
    schema_sql()
        .lines()
        .map(str::trim_start)
        .filter_map(|line| {
            line.strip_prefix("CREATE TABLE IF NOT EXISTS ")
                .or_else(|| line.strip_prefix("CREATE VIRTUAL TABLE IF NOT EXISTS "))
        })
        .map(|rest| rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect())
        .collect()
}
fn has_column(db: &Connection, table: &str, column: &str) -> CoreResult<bool> {
    db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)", params![table, column], |r| r.get(0))
        .map_err(|e| err("数据库结构检查", e))
}
/// True when every table and added column of the current schema is present.
fn schema_complete(db: &Connection) -> CoreResult<bool> {
    let tables = schema_tables();
    for table in tables {
        let exists: bool = db
            .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1)", [&table], |r| r.get(0))
            .map_err(|e| err("数据库结构检查", e))?;
        if !exists {
            return Ok(false);
        }
    }
    for (table, column, _) in ADDED_COLUMNS {
        if !has_column(db, table, column)? {
            return Ok(false);
        }
    }
    Ok(local_capture::schema_complete(db)? && local_library::schema_complete(db)? && model_runs::schema_complete(db)? && skills::schema_complete(db)? && project_knowledge::schema_complete(db)? && journal_club::schema_complete(db)? && journal_club_figures::schema_complete(db)?)
}
pub(crate) fn retained_managed_trees(db: &Connection) -> CoreResult<Vec<managed_files::ManagedTreeRef>> {
    let mut trees = skills::retained_trees(db)?;
    trees.extend(project_knowledge::retained_trees(db)?);
    trees.extend(local_capture::retained_trees(db)?);
    trees.extend(journal_club_figures::retained_trees(db)?);
    Ok(trees)
}
pub(crate) fn verify_managed_trees(vault: &Path, trees: &[managed_files::ManagedTreeRef]) -> CoreResult<()> {
    for tree in trees {
        managed_files::verify_tree(&vault.join(managed_files::safe_relative_path(&tree.relative_root)?), &tree.manifest)?;
    }
    Ok(())
}
/// Additive and idempotent. Programs supporting only Schema 2 reject the new version.
fn migrate(db: &Connection) -> CoreResult<()> {
    let notes_fts_exists: bool = db
        .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='notes_fts')", [], |r| r.get(0))
        .map_err(|e| err("笔记索引迁移", e))?;
    // Columns first: the schema file creates indexes that refer to them.
    for (table, column, definition) in ADDED_COLUMNS {
        let table_exists: bool = db
            .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)", [table], |r| r.get(0))
            .map_err(|e| err("数据库迁移", e))?;
        if table_exists && !has_column(db, table, column)? {
            db.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"), [])
                .map_err(|e| err("数据库列迁移", e))?;
        }
    }
    let statements = schema_sql()
        .lines()
        .filter(|line| !line.trim_start().starts_with("PRAGMA "))
        .collect::<Vec<_>>()
        .join("\n");
    db.execute_batch(&statements).map_err(|e| err("数据库迁移", e))?;
    if !schema_complete(db)? { return Err("数据库结构不完整，迁移事务未提交。".into()); }
    if !notes_fts_exists {
        db.execute("INSERT INTO notes_fts(notes_fts) VALUES('rebuild')", [])
            .map_err(|e| err("已有笔记索引迁移", e))?;
    }
    Ok(())
}

impl Core {
    pub fn open(root: impl AsRef<Path>) -> CoreResult<Self> {
        let paths = CorePaths::load(root)?;
        paths.prepare()?;
        let root = paths.root.clone();
        let mut db = Connection::open(paths.database()).map_err(|e| err("SQLite", e))?;
        db.busy_timeout(std::time::Duration::from_secs(10))
            .map_err(|e| err("SQLite", e))?;
        let schema: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| err("SQLite", e))?;
        if schema > SCHEMA_VERSION {
            return Err("数据库版本高于当前程序，需使用匹配版本打开".into());
        }
        // A future analysis envelope must not be silently overwritten by this binary.
        if has_column(&db,"settings","key")? {context_analysis::validate_records(&db)?;}
        let archived_identity=if !root.join(".research-workbench.json").exists() {workspaces::archived_workspace_id(&db)?} else {None};
        db.pragma_update(None,"foreign_keys",true).map_err(|e|err("SQLite外键",e))?;
        if schema<SCHEMA_VERSION||!schema_complete(&db)? {
            initialize_wal(&db)?;
            // Existing data is copied aside before any structural change, even an additive one.
            let existing:i64=db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",[],|r|r.get(0)).map_err(|e|err("迁移前检查",e))?;
            if existing>0 {
                let directory=paths.backups_dir.join(id("pre-migration"));
                fs::create_dir_all(&directory).map_err(|e|err("迁移前备份目录",e))?;
                let target=directory.join("workbench.sqlite");
                let filename=sqlite_snapshot_target::target(&target).map_err(|e|err("迁移前备份",e))?;
                db.execute("VACUUM INTO ?1",[filename.as_str()]).map_err(|e|err("迁移前备份",e))?;
                let snapshot=Connection::open_with_flags(&filename,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY|rusqlite::OpenFlags::SQLITE_OPEN_URI).map_err(|e|err("迁移前备份核验",e))?;
                let check:String=snapshot.query_row("PRAGMA integrity_check",[],|r|r.get(0)).map_err(|e|err("迁移前备份核验",e))?;
                if check!="ok"{return Err(format!("迁移前备份核验失败（{check}），数据库未修改"));}
                let snapshot_schema:i64=snapshot.query_row("PRAGMA user_version",[],|r|r.get(0)).map_err(|e|err("迁移前备份版本",e))?;
                note_projection::backup_files(&paths.notes(), &snapshot, &directory)?;
                let managed = managed_files::backup_trees(&paths.vault_dir, &directory, &retained_managed_trees(&snapshot)?)?;
                fs::write(directory.join("manifest.json"),json!({"version":1,"schemaVersion":snapshot_schema,"workspaceId":archived_identity.clone().unwrap_or_else(||workspace_id(&root)),"observedSchemaVersionAtOpen":schema,"createdAt":now(),"integrity":check,"reason":"pre-migration","pdfCopied":crate::managed_files::includes_library_pdf(&managed),"contents":["workbench.sqlite","notes","original-markdown","managed"],"managedFiles":managed,"notesAuthority":"sqlite-snapshot","originalMarkdownPreserved":true}).to_string()).map_err(|e|err("迁移前备份清单",e))?;
            }
            let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("数据库迁移锁",e))?;
            let current:i64=tx.query_row("PRAGMA user_version",[],|r|r.get(0)).map_err(|e|err("迁移版本复核",e))?;
            if current>SCHEMA_VERSION{return Err("数据库版本高于当前程序，未降级迁移".into());}
            migrate(&tx)?;
            tx.pragma_update(None,"user_version",SCHEMA_VERSION).map_err(|e|err("迁移版本保存",e))?;
            tx.commit().map_err(|e|err("数据库迁移提交",e))?;
        }
        if let Some(identity)=archived_identity {workspaces::RestoreIdentity::prepare(&paths,&identity)?.commit();}
        let http = reqwest::blocking::Client::builder()
            .use_rustls_tls()
            .timeout(std::time::Duration::from_secs(25))
            .connect_timeout(std::time::Duration::from_secs(8))
            .user_agent("ResearchWorkbench/0.1 (personal research desktop)")
            .redirect(reqwest::redirect::Policy::limited(3))
            .build()
            .map_err(|e| err("网络初始化", e))?;
        let local_http = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(25))
            .connect_timeout(std::time::Duration::from_secs(4))
            .user_agent("ResearchWorkbench/0.1 (personal research desktop)")
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| err("本机连接初始化", e))?;
        let core = Self {
            root,
            paths,
            shell_data_directory: None,
            db: Mutex::new(db),
            http,
            local_http,
            mineru_catalog: Mutex::new(None),
            zotero_memo: Mutex::new(zotero::Memo::default()),
            journal_refresh: Mutex::new(journals::RefreshState::default()),
            secrets: secrets::SecretStore::for_process(),
            provider_mutation: Mutex::new(()),
            provider_batches: Mutex::new(std::collections::HashMap::new()),
            cancellations: Mutex::new(std::collections::HashMap::new()),
            active_model_runs: Mutex::new(std::collections::HashSet::new()),
            model_activity_locks: Mutex::new(std::collections::HashMap::new()),
        };
        core.recover_provider_batches()?;
        core.recover_orphaned_runs()?;
        core.repair_note_projections()?;
        let topic=workspace_descriptor(&core.paths)["defaultResearchTopic"].as_str().map(str::to_string);
        if let Some(topic)=topic.filter(|value|!value.trim().is_empty()) {
            if core.get_setting("researchTopic")?.is_none(){core.put_setting("researchTopic",&json!(topic))?;}
        }
        Ok(core)
    }
    pub fn paths(&self) -> CorePaths { self.paths.clone() }
    /// Native-shell state stays at its bootstrap location when research data moves.
    pub fn with_shell_data_directory(mut self, path: PathBuf) -> Self { self.shell_data_directory=Some(path); self }
    pub fn busy(&self) -> CoreResult<bool> {
        self.recover_orphaned_runs()?;
        let db=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?;
        if self.journal_activity_guard(&db).is_err() { return Ok(true); }
        let running:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM task_runs WHERE state='running') OR EXISTS(SELECT 1 FROM discovery_runs WHERE state='running')",[],|r|r.get(0)).map_err(|e|err("工作区活动任务检查",e))?;
        Ok(running||!self.active_model_runs.lock().map_err(|_|"模块任务活动锁失效")?.is_empty())
    }

    fn journal_club_figure_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        self.journal_club_figures_dispatch(op, args).transpose()
    }

    pub fn call(&self, op: &str, args: Value) -> CoreResult<Value> {
        match op {
            "doctor" => self.doctor(),
            "status" => self.status(),
            "workspaces.current"=>Ok(workspace_descriptor(&self.paths)),
            "workspaces.list"=>{
                let mut registry=WorkspaceRegistry::open(self.root.clone())?.list();
                registry["readOnly"]=json!(true);
                registry["registryScope"]=json!("current-core-root");
                Ok(registry)
            },
            "workspaces.inspect"=>inspect_workspace(Path::new(text(&args,"path"))),
            "settings.get" => self.settings(),
            "settings.compareAndSet" => self.compare_and_set_agent_preferences(&args),
            "settings.set" => {
                let key = text(&args, "key");
                if local_lifecycle::internal_setting(key) || providers::internal_setting(key) { return Err("该设置由专用事务维护，普通设置请求不能覆盖它。".into()); }
                if key.is_empty()
                    || ["token", "secret", "apikey", "password", "credential"]
                        .iter()
                        .any(|w| key.to_lowercase().contains(w))
                {
                    return Err("设置：密钥不得写入普通工作站设置".into());
                }
                let value = args.get("value").unwrap_or(&Value::Null);
                let value = if key == "agentWorkingDirectory" { self.validate_execution_agent_directory(value)? } else if key == "functionWorkingDirectories" { self.validate_execution_directory_settings(value)? } else { value.clone() };
                self.put_setting(key, &value)?;
                if matches!(key, "mineruRoot" | "zoteroDataDir" | "zoteroProfileDiscovery" | "zoteroUrl") {
                    self.mineru_invalidate();
                    self.zotero_forget();
                }
                self.settings()
            }
            "workspace.get" => Ok(self.get_setting("workspace")?.unwrap_or(json!({}))),
            "workspace.set" => {
                let value = args.get("value").unwrap_or(&args);
                self.put_setting("workspace", value)?;
                Ok(value.clone())
            }
            "library.collections" => self.zotero_collections(),
            "library.search" => self.zotero_search(&args),
            "library.attachments" => self.zotero_attachments(text(&args, "paperId")),
            "library.annotations" => self.zotero_annotations(&args),
            "library.note.images" => self.zotero_note_images(&args),
            "library.binding" => self.library_binding(&args, false),
            "library.binding.rebind" => self.library_binding(&args, true),
            "paper.get" => self.paper(text(&args,"paperId")),
            "help.read" => application_help::read_help(&args),
            "paper.detail" => self.paper_detail(&args),
            "attachments.resolve" => self.resolve_attachment(text(&self.paper(text(&args, "paperId"))?, "id"), text(&args, "attachmentKey")),
            "attachments.set" => self.attachment_set(&args),
            "attachments.observe" => self.attachment_observe(&args),
            "reader.load" => self.load_pdf(&args),
            "reader.annotation.save" => self.annotation_save(&args),
            "reader.annotation.list" => self.annotation_list(&args),
            "reader.annotation.assign" => self.annotation_assign(&args),
            "mineru.read" => self.mineru_read(&args),
            "mineru.sections" => self.mineru_sections(&args),
            "mineru.resolve" => self.mineru_resolve(text(&args, "paperId"), text(&args, "attachmentKey")),
            "mineru.inspect" => self.mineru_inspect(&args),
            "mineru.validate" => self.mineru_validate(&args),
            "mineru.auto-verify" => self.mineru_auto_verify(&args),
            "mineru.map" => self.mineru_map(&args),
            "mineru.index" | "index" => self.mineru_index(&args),
            "fulltext.index.pages" => self.text_index_pages(&args),
            "notes.save" | "note.save" => self.note_save(&args),
            "notes.list" | "note.list" => self.notes(text(&args, "paperId")),
            "notes.search" => self.notes_search(&args),
            "notes.backlinks" => self.note_backlinks(&args),
            "notes.projection.status" => self.note_projection_status(&args),
            "notes.projection.repair" => self.note_projection_repair(&args),
            "triage.set" => self.triage(&args),
            "papers" => self.cached_papers(&args),
            "search" | "evidence.search" => self.evidence_search(&args),
            "tasks.list" | "tasks" => self.task_list(),
            "tasks.create" => self.task_create(&args),
            "tasks.get" => self.task_get(&args),
            "tasks.save" => self.task_save(&args),
            "tasks.history.config" => self.task_config_history(&args),
            "tasks.restore" => self.task_config_restore(&args),
            "tasks.run" => self.task_run(&args),
            "tasks.pause" | "tasks.resume" | "tasks.cancel" => self.task_state(&args, op),
            "tasks.history" => self.task_history(&args),
            "report" => self.report(&args),
            "backup" => self.backup(),
            "backup.list" => self.backup_list(),
            "backup.restore" => self.backup_restore(&args),
            "request.cancel" => self.cancel_request(&args),
            op if op.starts_with("automation.workspace.")=>self.legacy_call(op,&args),
            _ => MODULE_OPS
                .iter()
                .find_map(|route| route(self, op, &args))
                .unwrap_or_else(|| Err(format!("核心服务：未实现操作 {op}"))),
        }
    }

    /// Marks a request as cancelled. Long operations check their own id between steps;
    /// a request already on the wire finishes, and its result is discarded.
    fn cancel_request(&self, args: &Value) -> CoreResult<Value> {
        let token = text(args, "requestId");
        if token.is_empty() || token.len() > 120 {
            return Err("取消请求：缺少请求标识".into());
        }
        let mut pending = self.cancellations.lock().map_err(|_| "取消登记锁失效".to_string())?;
        // A cancel that arrives after its operation ended leaves a mark nobody removes.
        // Such marks expire by age; clearing the whole set would also drop the mark of a
        // request that is still running.
        if pending.len() > 500 {
            pending.retain(|_, at| at.elapsed() < CANCEL_MARK_LIFETIME);
        }
        pending.insert(token.to_string(), std::time::Instant::now());
        Ok(json!({"requestId":token,"cancelRequested":true}))
    }
    /// True when the user asked to stop the request with this id. An empty id is never cancelled.
    pub(crate) fn cancelled(&self, token: &str) -> bool {
        !token.is_empty() && self.cancellations.lock().map(|pending| pending.contains_key(token)).unwrap_or(false)
    }
    /// Forgets a request id once its operation has ended, whether or not it was cancelled.
    pub(crate) fn cancel_finish(&self, token: &str) {
        if let Ok(mut pending) = self.cancellations.lock() {
            pending.remove(token);
        }
    }

    pub(crate) fn get_setting(&self, key: &str) -> CoreResult<Option<Value>> {
        let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let mut stmt = db
            .prepare("SELECT value FROM settings WHERE key=?1")
            .map_err(|e| err("设置", e))?;
        let mut rows = stmt.query([key]).map_err(|e| err("设置", e))?;
        match rows.next().map_err(|e| err("设置", e))? {
            Some(row) => {
                let s: String = row.get(0).map_err(|e| err("设置", e))?;
                Ok(Some(
                    serde_json::from_str(&s).map_err(|e| err("设置 JSON", e))?,
                ))
            }
            None => Ok(None),
        }
    }
    pub(crate) fn put_setting(&self, key: &str, value: &Value) -> CoreResult<()> {
        self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at", params![key,value.to_string(),now()]).map_err(|e| err("设置", e))?;
        Ok(())
    }
    fn settings(&self) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let mut stmt = db
            .prepare("SELECT key,value FROM settings WHERE key!='workspace'")
            .map_err(|e| err("设置", e))?;
        let mut out = serde_json::Map::new();
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| err("设置", e))?;
        for row in rows {
            let (k, v) = row.map_err(|e| err("设置", e))?;
            if local_lifecycle::internal_setting(&k) { continue; }
            if !k.to_lowercase().contains("token") && !k.to_lowercase().contains("secret") {
                out.insert(k, serde_json::from_str(&v).unwrap_or(Value::Null));
            }
        }
        out.insert("dataRoot".into(), json!(self.root));
        out.insert("paths".into(), self.paths.describe());
        Ok(Value::Object(out))
    }
    fn status(&self) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let mut counts = serde_json::Map::new();
        for table in [
            "papers",
            "notes",
            "evidence",
            "tasks",
            "task_runs",
            "chunks",
        ] {
            let n: i64 = db
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .map_err(|e| err("SQLite", e))?;
            counts.insert(table.into(), json!(n));
        }
        Ok(json!({"database":"ok","schemaVersion":SCHEMA_VERSION,"schemaExtensions":["attachment-identity-0.1.4","continuous-reading"],"root":self.root,"counts":counts,"developmentTask":development_default_root().map(|_|"research-workbench-development")}))
    }
    fn doctor(&self) -> CoreResult<Value> {
        let zotero = self.zotero_health();
        let (dirs, mineru_roots) = self.mineru_root_report();
        let integrity: String = self
            .db
            .lock()
            .map_err(|_| "SQLite 锁失效".to_string())?
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(|e| err("SQLite", e))?;
        Ok(
            json!({"database":integrity,"root":self.root,"zotero":zotero,"mineru":{"roots":dirs,"rootsFound":!dirs.is_empty(),"report":mineru_roots,"note":"目录存在不代表缓存可用；以 mineru.inspect 与 mineru.validate 的实际读取结果为准。"},"worker":"按需执行","taskScheduler":"尚未注册；请显式运行注册脚本","api": "公开检索源在实际检索时逐项检测"}),
        )
    }

    pub(crate) fn paper(&self, paper_id: &str) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let result = db
            .query_row(
                "SELECT metadata,triage,cached_at FROM papers WHERE id=?1 OR zotero_key=?1",
                [paper_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .map_err(|e| err("论文记录", e))?;
        let mut p: Value = serde_json::from_str(&result.0).map_err(|e| err("论文JSON", e))?;
        p["status"] = json!(result.1);
        p["cachedAt"] = json!(result.2);
        Ok(p)
    }
    pub(crate) fn save_paper(&self, mut p: Value) -> CoreResult<Value> {
        let mut doi = normalized_doi(text(&p, "doi"));
        let title = text(&p, "title").to_string();
        let norm = normalized_title(&title);
        let mut key = text(&p, "key").to_string();
        if title.trim().is_empty() {
            return Err("论文元数据缺少标题，不能建立稳定记录".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| err("论文事务", e))?;
        // Local-library ownership is source-bound; legacy DOI/title matching must skip it.
        let existing:Option<(String,String,String,String)>=tx.query_row("SELECT id,metadata,zotero_key,doi FROM papers WHERE NOT EXISTS(SELECT 1 FROM library_records lr WHERE lr.paper_id=papers.id) AND ((doi!='' AND doi=?1) OR (zotero_key!='' AND zotero_key=?2) OR (normalized_title!='' AND normalized_title=?3 AND (doi='' OR ?1='') AND id NOT LIKE 'local-pdf-%')) ORDER BY CASE WHEN zotero_key!='' AND zotero_key=?2 THEN 0 WHEN doi!='' AND doi=?1 THEN 1 ELSE 2 END LIMIT 1",params![doi,key,norm],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().map_err(|e|err("论文身份查询",e))?;
        if let Some((_, stored, sql_key, sql_doi)) = &existing {
            let old = serde_json::from_str::<Value>(stored).map_err(|e| err("已有论文JSON", e))?;
            metadata::merge_metadata(&mut p, &old, sql_key, sql_doi);
        }
        key = text(&p, "key").into();
        doi = normalized_doi(text(&p, "doi"));
        let paper_id = existing.map(|x| x.0).unwrap_or_else(|| {
            if !key.is_empty() {
                format!("zotero-{key}")
            } else if !doi.is_empty() {
                format!("doi-{}", hash(doi.as_bytes()))
            } else {
                format!("paper-{}", hash(norm.as_bytes()))
            }
        });
        p["id"] = json!(paper_id);
        p["doi"] = json!(doi);
        p["cachedAt"] = json!(now());
        let title = text(&p, "title").to_string();
        let norm = normalized_title(&title);
        tx.execute("INSERT INTO papers(id,zotero_key,doi,title,normalized_title,metadata,triage,cached_at) VALUES(?1,?2,?3,?4,?5,?6,'Inbox',?7) ON CONFLICT(id) DO UPDATE SET zotero_key=CASE WHEN excluded.zotero_key='' THEN papers.zotero_key ELSE excluded.zotero_key END,doi=CASE WHEN excluded.doi='' THEN papers.doi ELSE excluded.doi END,title=excluded.title,normalized_title=excluded.normalized_title,metadata=excluded.metadata,cached_at=excluded.cached_at",params![paper_id,key,doi,title,norm,p.to_string(),now()]).map_err(|e|err("论文保存",e))?;
        if !key.is_empty() {
            tx.execute("INSERT INTO identifiers(kind,value,paper_id) VALUES('zotero',?1,?2) ON CONFLICT(kind,value) DO UPDATE SET paper_id=excluded.paper_id",params![key,paper_id]).map_err(|e|err("标识保存",e))?;
        }
        if !doi.is_empty() {
            tx.execute("INSERT INTO identifiers(kind,value,paper_id) VALUES('doi',?1,?2) ON CONFLICT(kind,value) DO UPDATE SET paper_id=excluded.paper_id",params![doi,paper_id]).map_err(|e|err("标识保存",e))?;
        }
        tx.commit().map_err(|e| err("论文事务", e))?;
        drop(db);
        self.paper(&paper_id)
    }
    fn save_local_pdf(&self,path:&Path,sha256:&str) -> CoreResult<Value> {
        let paper_id=format!("local-pdf-{sha256}");
        let mut db=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("本地PDF身份事务",e))?;
        let existing:Option<String>=tx.query_row("SELECT metadata FROM papers WHERE id=?1",[&paper_id],|r|r.get(0)).optional().map_err(|e|err("本地PDF身份",e))?;
        let mut paper=match existing {Some(value)=>serde_json::from_str(&value).map_err(|e|err("本地PDF元数据",e))?,None=>json!({"id":paper_id,"title":path.file_stem().unwrap_or_default().to_string_lossy(),"source":"local-pdf","doi":"","key":"","collections":[]})};
        paper["pdfPath"]=json!(path);paper["pdfSha256"]=json!(sha256);paper["identityMethod"]=json!("pdf-content-sha256");paper["cachedAt"]=json!(now());
        tx.execute("INSERT INTO papers(id,zotero_key,doi,title,normalized_title,metadata,triage,cached_at) VALUES(?1,'','',?2,?3,?4,'Inbox',?5) ON CONFLICT(id) DO UPDATE SET metadata=excluded.metadata,cached_at=excluded.cached_at",params![paper_id,text(&paper,"title"),normalized_title(text(&paper,"title")),paper.to_string(),now()]).map_err(|e|err("本地PDF保存",e))?;
        tx.execute("INSERT INTO identifiers(kind,value,paper_id) VALUES('pdf-sha256',?1,?2) ON CONFLICT(kind,value) DO UPDATE SET paper_id=excluded.paper_id",params![sha256,paper_id]).map_err(|e|err("PDF内容标识",e))?;
        tx.commit().map_err(|e|err("本地PDF提交",e))?;drop(db);
        self.paper(&paper_id)
    }
    pub(crate) fn cached_papers(&self, args: &Value) -> CoreResult<Value> {
        let query = text(args, "query").to_lowercase();
        let collection = text(args, "collectionKey");
        let filter_status = text(args, "status");
        let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let collection_keys = if !collection.is_empty() && args["includeSubcollections"] == true {
            let mut collections = db.prepare("SELECT data FROM collections").map_err(|e|err("缓存分类读取",e))?;
            let data = collections.query_map([], |row|row.get::<_,String>(0)).map_err(|e|err("缓存分类读取",e))?;
            let values = data.map(|value| {
                let raw = value.map_err(|e|err("缓存分类读取",e))?;
                serde_json::from_str::<Value>(&raw).map_err(|e|err("缓存分类解析",e))
            }).collect::<CoreResult<Vec<_>>>()?;
            zotero::descendant_collection_keys(&values, collection)
        } else { vec![collection.to_string()] };
        let mut stmt = db
            .prepare("SELECT metadata,triage,cached_at FROM papers ORDER BY cached_at DESC")
            .map_err(|e| err("论文缓存", e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| err("论文缓存", e))?;
        let mut items = Vec::new();
        for row in rows {
            let (m, s, at) = row.map_err(|e| err("论文缓存", e))?;
            let mut p: Value = serde_json::from_str(&m).map_err(|e| err("论文JSON", e))?;
            if text(&p, "zoteroStatus") == "deleted" {
                continue;
            }
            p["status"] = json!(s);
            p["cachedAt"] = json!(at);
            if args["zoteroOnly"] == true && text(&p, "key").is_empty() {
                continue;
            }
            if !query.is_empty()
                && !format!(
                    "{} {} {} {}",
                    text(&p, "title"),
                    text(&p, "abstract"),
                    text(&p, "doi"),
                    library_order::authors(&p)
                )
                .to_lowercase()
                .contains(&query)
            {
                continue;
            }
            if !collection.is_empty()
                && !p["collections"]
                    .as_array()
                    .map(|v| v.iter().any(|x| x.as_str().is_some_and(|key|collection_keys.iter().any(|value|value == key))))
                    .unwrap_or(false)
            {
                continue;
            }
            if !filter_status.is_empty() && text(&p, "status") != filter_status {
                continue;
            }
            items.push(p);
        }
        library_order::sort_papers(&mut items, args, "cachedAt")?;
        let cached_at = items
            .iter()
            .filter_map(|p| p["cachedAt"].as_str())
            .max()
            .map(str::to_string);
        let total = items.len();
        let offset = args["offset"].as_u64().unwrap_or(0) as usize;
        let items: Vec<_> = items.into_iter().skip(offset).take(limit(args)).collect();
        Ok(
            json!({"items":items,"total":total,"source":"cache","cachedAt":cached_at,"warning":"当前显示工作站缓存；Zotero库存可能变化"}),
        )
    }
    fn triage(&self, args: &Value) -> CoreResult<Value> {
        let status = text(args, "status");
        if ![
            "Inbox",
            "To Read",
            "Reading",
            "Important",
            "Reviewed",
            "Rubbish",
        ]
        .contains(&status)
        {
            return Err("阅读状态无效".into());
        }
        let p = self.paper(text(args, "paperId"))?;
        self.db
            .lock()
            .map_err(|_| "SQLite 锁失效".to_string())?
            .execute(
                "UPDATE papers SET triage=?1 WHERE id=?2",
                params![status, text(&p, "id")],
            )
            .map_err(|e| err("阅读状态", e))?;
        Ok(json!({"paperId":text(&p,"id"),"status":status,"zoteroModified":false}))
    }
    fn load_pdf(&self, args: &Value) -> CoreResult<Value> {
        let mut paper_id = text(args, "paperId").to_string();
        let mut attachment_key = text(args, "attachmentKey").to_string();
        let mut attachment = Value::Null;
        let mut chosen_by = json!("path");
        let requested_path = text(args, "path");
        if !paper_id.is_empty() && !requested_path.is_empty() && self.local_capture_owns_paper(&paper_id)? { return Err("本地库附件必须通过精确附件身份读取，不能用路径重绑".into()); }
        let zotero_paper = !paper_id.is_empty() && (paper_id.starts_with("zotero-") || !text(&self.paper(&paper_id)?, "key").is_empty());
        if zotero_paper && !requested_path.is_empty() && attachment_key.is_empty() {
            return Err("PDF读取：Zotero 文献的文件必须同时指定附件身份，请从文献详情中选择附件。".into());
        }
        let path = if !requested_path.is_empty() && !zotero_paper {
            PathBuf::from(text(args, "path"))
        } else {
            paper_id = text(&self.paper(&paper_id)?, "id").to_string();
            // The requested attachment is opened or nothing is: no fallback to another PDF.
            let choice = self.resolve_attachment(&paper_id, &attachment_key)?;
            if choice["status"] != "resolved" {
                return Err(format!("附件选择：{}", text(&choice, "message")));
            }
            attachment = choice["attachment"].clone();
            chosen_by = choice["by"].clone();
            attachment_key = text(&attachment, "key").into();
            let resolved = PathBuf::from(text(&attachment, "path"));
            if !requested_path.is_empty() {
                let requested = Path::new(requested_path).canonicalize().map_err(|e| err("所选PDF路径", e))?;
                let actual = resolved.canonicalize().map_err(|e| err("附件PDF路径", e))?;
                if requested != actual {
                    return Err("PDF读取：给定路径与所选 Zotero 附件不一致，请按附件身份重新打开。".into());
                }
            }
            resolved
        };
        if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.eq_ignore_ascii_case("pdf"))
            != Some(true)
        {
            return Err("PDF读取：只允许PDF文件".into());
        }
        let path = path.canonicalize().map_err(|e| err("PDF路径", e))?;
        let meta = fs::metadata(&path).map_err(|e| err("PDF读取", e))?;
        if !meta.is_file() || meta.len() > 100 * 1024 * 1024 {
            return Err("PDF读取：文件不是普通文件或超过100MB限制".into());
        }
        let bytes = fs::read(&path).map_err(|e| err("PDF读取", e))?;
        if !bytes.starts_with(b"%PDF-") {
            return Err("PDF读取：文件头不是有效PDF".into());
        }
        let sha256=hash(&bytes);
        if attachment_key.starts_with("rwb-local-") && text(&attachment,"sha256") != sha256 { return Err("受管附件内容已变化，旧版本不会重绑".into()); }
        let expected = if !text(args, "expectedSha256").is_empty() { text(args, "expectedSha256") } else { text(&args["sourceSnapshot"], "contentSha256") };
        if !expected.is_empty() {
            if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err("PDF读取：来源内容版本必须是完整 SHA-256。".into());
            }
            if !expected.eq_ignore_ascii_case(&sha256) {
                return Err("PDF读取：来源内容版本在打开前已变化，历史页码未应用。请重新核对当前附件。".into());
            }
        }
        if !paper_id.is_empty()&&paper_id.starts_with("local-pdf-") {
            let recorded=self.paper(&paper_id)?;
            if text(&recorded,"pdfSha256")!=sha256 {
                return Err("此本地PDF的内容已变化，历史笔记与批注属于旧版本。请通过打开PDF建立新内容记录，旧条目不会自动重绑。".into());
            }
        }
        if paper_id.is_empty() {
            let p=self.save_local_pdf(&path,&sha256)?;
            paper_id = text(&p, "id").into();
        }
        if attachment_key.is_empty() {
            attachment_key = "local".into();
        }
        // Record what was read. A different content hash for the same attachment key means
        // the file was replaced: positions, annotations and parser pages belong to the old file.
        let previous = self.attachment_state(&paper_id, &attachment_key)?;
        let mut facts = json!({"sha256":sha256,"lastReadAt":now()});
        zotero::file_facts(&path, &mut facts);
        let mut version_change = Value::Null;
        let old_sha = text(&previous, "sha256").to_string();
        if !old_sha.is_empty() && old_sha != sha256 {
            let mut history = previous["versionHistory"].as_array().cloned().unwrap_or_default();
            history.push(json!({"sha256":old_sha,"bytes":previous["bytes"],"lastReadAt":previous["lastReadAt"],"replacedAt":now()}));
            let keep = history.len().saturating_sub(10);
            facts["versionHistory"] = json!(history[keep..]);
            facts["contentChangedAt"] = json!(now());
            facts["pageCount"] = Value::Null;
            facts["pageCountSource"] = Value::Null;
            // Rebuilding an index from the same cache does not make it a parse of the new
            // PDF. Keep the invalidated cache identity outside the replaceable index row.
            let parser_index = self.mineru_index_state(&paper_id, &attachment_key);
            let fingerprint = text(&parser_index, "fingerprint");
            let mut invalidated = previous["invalidatedMineruFingerprints"].as_array().cloned().unwrap_or_default();
            if !fingerprint.is_empty() && !invalidated.iter().any(|value| value.as_str() == Some(fingerprint)) {
                invalidated.push(json!(fingerprint));
            }
            facts["invalidatedMineruFingerprints"] = json!(invalidated);
            version_change = json!({"previousSha256":old_sha,"currentSha256":sha256,"previousReadAt":previous["lastReadAt"],"message":"此附件的文件内容与上次阅读时不同。原有阅读位置、批注和证据来自旧版本，请重新核对；解析缓存与文本索引需要重新验证。"});
        }
        self.merge_attachment_state(&paper_id, &attachment_key, &facts)?;
        let source_snapshot = self.record_source_read(&paper_id, &attachment_key, &path, &sha256, &facts)?;
        // Whether the text layer of exactly this file is already indexed, so that the reader
        // does not have to read the whole detail of the paper to find out.
        let text_index = self.text_index_state(&paper_id, &attachment_key);
        Ok(
            json!({"base64":STANDARD.encode(&bytes),"path":path,"sha256":sha256,"bytes":bytes.len(),"paperId":paper_id,"attachmentKey":attachment_key,"attachment":{"key":attachment_key,"title":attachment["title"],"filename":attachment["filename"],"version":attachment["version"]},"chosenBy":chosen_by,"versionChange":version_change,"textIndex":text_index,"source":"local-pdf","sourceSnapshot":source_snapshot}),
        )
    }

    fn notes(&self, paper_id: &str) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let mut stmt=db.prepare("SELECT id,paper_id,title,content,updated_at FROM notes WHERE (?1='' OR paper_id=?1) AND NOT EXISTS(SELECT 1 FROM local_trash WHERE kind='note' AND object_id=notes.id AND restored_at IS NULL) ORDER BY updated_at DESC").map_err(|e|err("笔记",e))?;
        let items=stmt.query_map([paper_id],|r|Ok(json!({"id":r.get::<_,String>(0)?,"paperId":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"content":r.get::<_,String>(3)?,"updatedAt":r.get::<_,String>(4)?}))).map_err(|e|err("笔记",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("笔记",e))?;
        Ok(json!({"items":items}))
    }
    fn note_save(&self, args: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| err("笔记事务", e))?;
        let (note, session) = self.note_save_in_transaction(&tx, args)?;
        tx.commit().map_err(|e| err("笔记事务", e))?;
        drop(db);
        let projection = self.project_note(text(&note, "id")).unwrap_or_else(|message| json!({"status":"failed","message":message,"localSaved":true}));
        let mut result = json!({"note":note,"localSaved":true,"projection":projection});
        if session.is_object() { result["session"] = session; }
        Ok(result)
    }
    pub(crate) fn note_save_in_transaction(&self, tx: &Connection, args: &Value) -> CoreResult<(Value, Value)> {
        let note_id = if text(args, "id").is_empty() {
            id("note")
        } else {
            text(args, "id").into()
        };
        if !note_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err("笔记标识无效".into());
        }
        let content = text(args, "content");
        if content.len() > 5 * 1024 * 1024 {
            return Err("笔记超过5MB".into());
        }
        let updated = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
        local_lifecycle::assert_note_writable(tx,&note_id,text(args,"expectedUpdatedAt"))?;
        if !text(args, "expectedUpdatedAt").is_empty() {
            let old: Option<String> = tx
                .query_row(
                    "SELECT updated_at FROM notes WHERE id=?1",
                    [&note_id],
                    |r| r.get(0),
                )
                .ok();
            if old.as_deref() != Some(text(args, "expectedUpdatedAt")) {
                return Err("笔记已被其他窗口修改，请重新加载后保存".into());
            }
        }
        let previous: Option<String> = tx.query_row("SELECT content FROM notes WHERE id=?1", [&note_id], |r| r.get(0)).optional().map_err(|e| err("笔记版本", e))?;
        if args["createOnly"] == true && previous.is_some() {
            return Err("笔记已由其他操作创建，请重新读取后核对；未覆盖已有内容。".into());
        }
        tx.execute("INSERT INTO notes(id,paper_id,title,content,updated_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE SET paper_id=excluded.paper_id,title=excluded.title,content=excluded.content,updated_at=excluded.updated_at",params![note_id,text(args,"paperId"),text(args,"title"),content,updated]).map_err(|e|err("笔记保存",e))?;
        let managed = if previous.as_deref().is_some_and(|previous| previous != content) { self.preserve_independent_note_edit(&tx,&note_id)? } else { Value::Null };
        note_projection::queue(&tx, &note_id, previous.as_deref(), content)?;
        let path = self.paths.notes().join(format!("{note_id}.md"));
        let mut note = if managed["note"].is_object() { managed["note"].clone() } else { json!({"id":note_id,"paperId":text(args,"paperId"),"title":text(args,"title"),"content":content,"updatedAt":updated}) };
        note["path"] = json!(path);
        Ok((note, managed["session"].clone()))
    }
    fn annotation_save(&self, args: &Value) -> CoreResult<Value> {
        self.annotation_save_current(args)
    }
    /// Without `attachmentKey` every annotation of the paper is listed (previous behaviour).
    /// With it, only that attachment's annotations are returned; annotations saved before
    /// attachments were tracked are returned separately unless the paper has a single PDF.
    fn annotation_list(&self, args: &Value) -> CoreResult<Value> {
        let paper_id = text(args, "paperId");
        let key = text(args, "attachmentKey");
        let all = self.json_records("SELECT data FROM annotations WHERE paper_id=?1", paper_id)?;
        if key.is_empty() {
            return Ok(annotation_api::safe_list(all));
        }
        let all = all["items"].as_array().cloned().unwrap_or_default();
        let single = paper_id.starts_with("local-pdf-") || key == "local" || {
            let cached = self.json_records("SELECT data FROM attachments WHERE paper_id=?1", paper_id)?;
            cached["items"].as_array().into_iter().flatten().filter(|a| text(a, "itemType") == "attachment" && attachments::is_pdf(a)).count() == 1
        };
        let current_sha = text(&self.attachment_state(paper_id, key)?, "sha256").to_string();
        let mut items = Vec::new();
        let mut unassigned = Vec::new();
        for mut annotation in all {
            let owner = text(&annotation, "attachmentKey").to_string();
            if owner == key {
                let drawn_on = text(&annotation, "attachmentSha256");
                if !drawn_on.is_empty() && !current_sha.is_empty() && drawn_on != current_sha {
                    annotation["attachmentStatus"] = json!("attachment-content-changed");
                }
                items.push(annotation);
            } else if owner.is_empty() {
                if single {
                    annotation["attachmentStatus"] = json!("legacy-single-attachment");
                    items.push(annotation);
                } else {
                    annotation["attachmentStatus"] = json!("unconfirmed");
                    unassigned.push(annotation);
                }
            }
        }
        Ok(annotation_api::safe_list(json!({"items":items,"unassigned":unassigned,"attachmentKey":key,"notice":if unassigned.is_empty(){Value::Null}else{json!("有旧批注未记录所属附件；确认后才会显示在某个附件上。")}})))
    }
    /// Explicitly attributes annotations saved before attachment tracking to one attachment.
    fn annotation_assign(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("批注归属需要人工确认 confirmed:true".into());
        }
        let paper_id = text(args, "paperId");
        let key = text(args, "attachmentKey");
        if paper_id.is_empty() || key.is_empty() {
            return Err("批注归属需要论文与附件".into());
        }
        let wanted: Option<Vec<&str>> = args["ids"].as_array().map(|ids| ids.iter().filter_map(Value::as_str).collect());
        let all = self.json_records("SELECT data FROM annotations WHERE paper_id=?1", paper_id)?;
        let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let mut assigned = 0;
        for mut annotation in all["items"].as_array().cloned().unwrap_or_default() {
            if !text(&annotation, "attachmentKey").is_empty() {
                continue;
            }
            if wanted.as_ref().is_some_and(|ids| !ids.contains(&text(&annotation, "id"))) {
                continue;
            }
            annotation["attachmentKey"] = json!(key);
            annotation["attachmentAssignedAt"] = json!(now());
            annotation["attachmentAssignment"] = json!("user-confirmed");
            db.execute("UPDATE annotations SET data=?1 WHERE id=?2", params![annotation.to_string(), text(&annotation, "id")]).map_err(|e| err("批注归属", e))?;
            assigned += 1;
        }
        Ok(json!({"paperId":paper_id,"attachmentKey":key,"assigned":assigned}))
    }
    pub(crate) fn json_records(&self, sql: &str, arg: &str) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let mut stmt = db.prepare(sql).map_err(|e| err("数据库查询", e))?;
        let rows = stmt
            .query_map([arg], |r| r.get::<_, String>(0))
            .map_err(|e| err("数据库查询", e))?;
        let mut items = Vec::new();
        for row in rows {
            items.push(
                serde_json::from_str::<Value>(&row.map_err(|e| err("数据库查询", e))?)
                    .map_err(|e| err("数据库JSON", e))?,
            );
        }
        Ok(json!({"items":items}))
    }

    fn backup(&self) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        self.backup_locked(&db)
    }
    fn backup_locked(&self, db: &Connection) -> CoreResult<Value> {
        context_analysis::validate_records(db)?;
        self.model_pending_guard()?;
        self.journal_activity_guard(db)?;
        let dir = self.paths.backups_dir.join(id("backup"));
        fs::create_dir_all(dir.join("notes")).map_err(|e| err("备份", e))?;
        let path = dir.join("workbench.sqlite");
        let filename = sqlite_snapshot_target::target(&path).map_err(|e| err("数据库备份", e))?;
        db.execute("VACUUM INTO ?1", [filename.as_str()])
            .map_err(|e| err("数据库备份", e))?;
        let backup_db = Connection::open_with_flags(&filename, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI).map_err(|e| err("备份核验", e))?;
        let integrity: String = backup_db
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(|e| err("备份核验", e))?;
        if integrity != "ok" {
            return Err(format!("备份核验失败：{integrity}"));
        }
        note_projection::backup_files(&self.paths.notes(), &backup_db, &dir)?;
        let managed = managed_files::backup_trees(&self.paths.vault_dir, &dir, &retained_managed_trees(&backup_db)?)?;
        fs::write(dir.join("manifest.json"),json!({"version":1,"schemaVersion":SCHEMA_VERSION,"workspaceId":workspace_id(&self.root),"createdAt":now(),"integrity":integrity,"pdfCopied":crate::managed_files::includes_library_pdf(&managed),"contents":["workbench.sqlite","notes","original-markdown","managed"],"managedFiles":managed,"notesAuthority":"sqlite-snapshot"}).to_string()).map_err(|e|err("备份清单",e))?;
        Ok(json!({"path":dir,"integrity":integrity,"pdfCopied":crate::managed_files::includes_library_pdf(&managed),"managedFiles":managed}))
    }
    fn backup_list(&self) -> CoreResult<Value> {
        let mut items = Vec::new();
        for e in fs::read_dir(&self.paths.backups_dir).map_err(|e| err("备份", e))? {
            let e = e.map_err(|e| err("备份", e))?;
            if e.path().join("manifest.json").is_file() {
                items.push(json!({"path":e.path(),"name":e.file_name().to_string_lossy()}));
            }
        }
        Ok(json!({"items":items}))
    }
}
