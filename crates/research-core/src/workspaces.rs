use crate::{err, hash, text, CoreResult};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, io::Write, path::{Path, PathBuf}};

const MANIFEST: &str = ".research-workbench.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorePaths {
    pub root: PathBuf,
    pub database_dir: PathBuf,
    pub vault_dir: PathBuf,
    pub reports_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub logs_dir: PathBuf,
}

impl CorePaths {
    pub fn defaults(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref().to_path_buf();
        Self {database_dir:root.clone(),vault_dir:root.join("vault"),reports_dir:root.join("exports"),cache_dir:root.join("cache"),backups_dir:root.join("backups"),logs_dir:root.join("logs"),root}
    }
    pub fn database(&self) -> PathBuf { self.database_dir.join("workbench.sqlite") }
    pub fn notes(&self) -> PathBuf { self.vault_dir.join("notes") }
    pub fn describe(&self) -> Value {
        let mut result = serde_json::to_value(self).unwrap_or(json!({}));
        result["databasePath"] = json!(self.database());
        result["notesDir"] = json!(self.notes());
        result
    }
    pub fn load(root: impl AsRef<Path>) -> CoreResult<Self> {
        let root = root.as_ref();
        reject_research_source(root)?;
        let file = root.join(MANIFEST);
        if !file.is_file() { return Ok(Self::defaults(root)); }
        let value = read_json(&file)?;
        if value["schemaVersion"] != 1 { return Err("工作区清单版本不兼容，请使用匹配版本打开".into()); }
        if value.get("id").is_some_and(|id| !id.as_str().is_some_and(valid_workspace_id)) {
            return Err("工作区清单中的标识无效，未改变现有工作区身份".into());
        }
        let mut paths: Self = serde_json::from_value(value["paths"].clone()).map_err(|e|err("工作区目录清单",e))?;
        paths.root = root.to_path_buf();
        for directory in [&paths.database_dir,&paths.vault_dir,&paths.reports_dir,&paths.cache_dir,&paths.backups_dir,&paths.logs_dir] {
            if !directory.is_absolute(){return Err("工作区清单中的目录必须为绝对路径，未使用相对路径写入数据".into());}
            reject_research_source(directory)?;
        }
        Ok(paths)
    }
    pub(crate) fn configured(root: &Path, args:&Value) -> CoreResult<Self> {
        let mut paths = Self::defaults(root);
        for (key, destination) in [("databaseDir",&mut paths.database_dir),("vaultDir",&mut paths.vault_dir),("reportsDir",&mut paths.reports_dir),("cacheDir",&mut paths.cache_dir),("backupsDir",&mut paths.backups_dir),("logsDir",&mut paths.logs_dir)] {
            if let Some(value) = args[key].as_str().filter(|s|!s.trim().is_empty()) {
                let chosen = PathBuf::from(value);
                *destination = if chosen.is_absolute() {chosen} else {root.join(chosen)};
            }
            reject_research_source(destination)?;
        }
        Ok(paths)
    }
    pub(crate) fn prepare(&self) -> CoreResult<()> {
        for directory in [&self.root,&self.database_dir,&self.vault_dir,&self.notes(),&self.reports_dir,&self.cache_dir,&self.backups_dir,&self.logs_dir] {
            reject_research_source(directory)?;
            fs::create_dir_all(directory).map_err(|e|err("工作区目录",e))?;
        }
        Ok(())
    }
}

pub(crate) fn reject_research_source(path:&Path) -> CoreResult<()> {
    let requested=if path.is_absolute(){path.to_path_buf()}else{std::env::current_dir().map_err(|e|err("工作区当前目录",e))?.join(path)};
    if crate::development_default_root().is_some() {
        if let Some(formal) = dirs::data_local_dir().map(|directory| directory.join("ResearchWorkbench")) {
            let requested_path = normalized_path(&requested)?;
            let formal_path = normalized_path(&formal)?;
            if requested_path == formal_path || requested_path.starts_with(&(formal_path + "/")) {
                return Err("开发构建：本轮仅使用隔离工作区，未打开或迁移正式应用数据。请选择独立的开发工作区。".into());
            }
        }
    }
    let protected=|candidate:&Path|candidate.ancestors().any(|ancestor|ancestor.join("data/runtime/literature_registry.sqlite").is_file()||ancestor.join("zotero.sqlite").is_file());
    let message="此目录属于原科研/Zotero数据源，只能在旧工作区连接中只读访问。请选择独立的Research Workbench目录。";
    if protected(&requested){return Err(message.into());}
    // Resolve the nearest existing ancestor before creating a missing leaf through a junction.
    for ancestor in requested.ancestors() {
        match ancestor.canonicalize() {
            Ok(resolved)=>{
                if protected(&resolved){return Err(message.into());}
                return Ok(());
            },
            Err(error) if error.kind()==std::io::ErrorKind::NotFound=>{},
            Err(error)=>return Err(err("工作区真实目录检查",error)),
        }
    }
    Ok(())
}
pub(crate) fn normalized_path(path:&Path) -> CoreResult<String> {
    let requested = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().map_err(|e|err("工作区当前目录",e))?.join(path) };
    let mut resolved = requested.clone();
    for ancestor in requested.ancestors() {
        match ancestor.canonicalize() {
            Ok(existing) => { resolved = existing.join(requested.strip_prefix(ancestor).map_err(|e|err("工作区目录范围",e))?); break; },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(error) => return Err(err("工作区真实目录检查",error)),
        }
    }
    let mut clean = PathBuf::new();
    for component in resolved.components() {
        match component {
            std::path::Component::CurDir => {},
            std::path::Component::ParentDir => {
                if !matches!(clean.components().next_back(),Some(std::path::Component::Normal(_))) { return Err("工作区路径超出了绝对目录范围".into()); }
                clean.pop();
            },
            value => clean.push(value.as_os_str()),
        }
    }
    Ok(clean.to_string_lossy().trim_start_matches("\\\\?\\").replace('\\',"/").trim_end_matches('/').to_lowercase())
}
pub fn same_path(first:&Path,second:&Path) -> bool {
    normalized_path(first).ok().zip(normalized_path(second).ok()).is_some_and(|(first,second)|first == second)
}
fn read_json(path:&Path) -> CoreResult<Value> {
    let bytes = fs::read(path).map_err(|e|err("工作区清单",e))?;
    if bytes.len() > 1024*1024 { return Err("工作区清单超过1MB限制".into()); }
    serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes)).map_err(|e|err("工作区清单",e))
}
pub fn workspace_id(root:&Path) -> String {
    if let Ok(value) = read_json(&root.join(MANIFEST)) {
        if let Some(id) = value["id"].as_str().filter(|id| valid_workspace_id(id)) { return id.to_string(); }
    }
    let resolved=root.canonicalize().unwrap_or_else(|_|root.to_path_buf());
    let value = resolved.to_string_lossy().trim_start_matches("\\\\?\\").replace('\\',"/").to_lowercase();
    format!("workspace-{}",&hash(value.as_bytes())[..16])
}
pub(crate) fn valid_workspace_id(value:&str) -> bool {
    value.strip_prefix("workspace-").is_some_and(|suffix| !suffix.is_empty() && suffix.len() <= 128 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'))
}
pub fn workspace_descriptor(paths:&CorePaths) -> Value {
    let manifest=read_json(&paths.root.join(MANIFEST)).ok();
    let name=manifest.as_ref().and_then(|v|v["name"].as_str()).map(str::to_string).unwrap_or_else(||paths.root.file_name().unwrap_or_default().to_string_lossy().into_owned());
    json!({"id":workspace_id(&paths.root),"path":paths.root,"name":name,"paths":paths.describe(),"defaultResearchTopic":manifest.as_ref().and_then(|v|v.get("defaultResearchTopic")).cloned().unwrap_or(Value::Null)})
}
pub fn inspect_workspace(path:&Path) -> CoreResult<Value> {
    let root = path.canonicalize().map_err(|e|err("工作区路径",e))?;
    if !root.is_dir() { return Err("请选择工作区文件夹".into()); }
    if reject_research_source(&root).is_err() {
        return Ok(json!({"path":root,"kind":"legacy-research-source","openAllowed":false,"readOnlyConnectionRequired":true}));
    }
    let paths = CorePaths::load(&root)?;
    let database = paths.database();
    if !database.is_file() { return Ok(json!({"path":root,"kind":"uninitialized","openAllowed":false,"empty":fs::read_dir(&root).map_err(|e|err("工作区目录",e))?.next().is_none()})); }
    let db = Connection::open_with_flags(&database,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e|err("只读工作区检查",e))?;
    let version:i64 = db.query_row("PRAGMA user_version",[],|r|r.get(0)).map_err(|e|err("工作区版本",e))?;
    let owns:bool = db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('papers') WHERE name='metadata') AND EXISTS(SELECT 1 FROM pragma_table_info('notes') WHERE name='content') AND EXISTS(SELECT 1 FROM sqlite_master WHERE name='settings')",[],|r|r.get(0)).map_err(|e|err("工作区格式",e))?;
    let integrity:String = db.query_row("PRAGMA quick_check",[],|r|r.get(0)).map_err(|e|err("工作区完整性",e))?;
    let name = if root.join(MANIFEST).is_file(){read_json(&root.join(MANIFEST))?["name"].as_str().map(str::to_string)}else{None}.unwrap_or_else(||root.file_name().unwrap_or_default().to_string_lossy().into());
    let identity=if !root.join(MANIFEST).exists() && owns && (1..=crate::SCHEMA_VERSION).contains(&version) && integrity=="ok" {archived_workspace_id(&db)?.unwrap_or_else(||workspace_id(&root))} else {workspace_id(&root)};
    Ok(json!({"id":identity,"path":root,"name":name,"kind":if owns{"research-workbench"}else{"unknown-database"},"openAllowed":owns && (1..=crate::SCHEMA_VERSION).contains(&version) && integrity=="ok","schemaVersion":version,"integrity":integrity,"paths":paths.describe()}))
}
pub fn create_workspace(args:&Value) -> CoreResult<Value> {
    let chosen = PathBuf::from(text(args,"path"));
    if chosen.as_os_str().is_empty() || !chosen.is_absolute() { return Err("新工作区需要绝对目录路径".into()); }
    reject_research_source(&chosen)?;
    if chosen.exists() && fs::read_dir(&chosen).map_err(|e|err("新工作区目录",e))?.next().is_some() {
        return Err("新工作区目录必须为空；已有工作区请使用打开，原科研目录请使用只读连接".into());
    }
    let paths = CorePaths::configured(&chosen,&args["paths"])?;
    if paths.database().exists() { return Err("数据库目录已有workbench.sqlite，请打开对应工作区而不要覆盖".into()); }
    paths.prepare()?;
    let root = chosen.canonicalize().map_err(|e|err("新工作区目录",e))?;
    let paths = CorePaths::configured(&root,&args["paths"])?;
    let name = if text(args,"name").trim().is_empty(){root.file_name().unwrap_or_default().to_string_lossy().into_owned()}else{text(args,"name").trim().to_string()};
    let descriptor = json!({"schemaVersion":1,"id":workspace_id(&root),"name":name,"path":root,"paths":paths.describe(),"defaultResearchTopic":text(args,"defaultResearchTopic"),"systemScheduleRegistered":false});
    atomic_json(&root.join(MANIFEST),&descriptor)?;
    Ok(descriptor)
}
pub fn atomic_json(path:&Path,value:&Value) -> CoreResult<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e|err("工作区保存",e))?;
    atomic_bytes(path,&bytes)
}
fn atomic_bytes(path:&Path,bytes:&[u8]) -> CoreResult<()> {
    let temporary = path.with_extension(format!("json.tmp-{}-{}",std::process::id(),crate::id("write")));
    let mut file=fs::OpenOptions::new().write(true).create_new(true).open(&temporary).map_err(|e|err("工作区临时保存",e))?;
    file.write_all(&bytes).map_err(|e|err("工作区保存",e))?;
    file.sync_all().map_err(|e|err("工作区保存同步",e))?;
    drop(file);
    fs::rename(&temporary,path).map_err(|e|err("工作区保存提交",e))
}

pub struct WorkspaceRegistry { root:PathBuf, value:Value }
/// Preserve the original execution identity when moving a complete archive.
pub(crate) fn archived_workspace_id(db:&Connection) -> CoreResult<Option<String>> {
    let mut identity=None;
    for table in ["model_runs","journal_club_runs"] {
        if !crate::has_column(db,table,"workspace_id")? || !crate::has_column(db,table,"data")? {continue;}
        let mut statement=db.prepare(&format!("SELECT workspace_id,data FROM {table}")).map_err(|e|err("历史工作区身份",e))?;
        let rows=statement.query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).map_err(|e|err("历史工作区身份",e))?;
        for row in rows {
            let (workspace,raw)=row.map_err(|e|err("历史工作区身份",e))?;
            let value:Value=serde_json::from_str(&raw).map_err(|e|err("历史工作区身份记录",e))?;
            if !valid_workspace_id(&workspace) || value["workspaceId"]!=workspace {return Err("历史工作区身份损坏，原数据和目录身份已保留。".into());}
            if identity.as_ref().is_some_and(|previous|previous!=&workspace) {return Err("历史记录包含多个工作区身份，不能确定完整恢复来源；原数据已保留。".into());}
            identity=Some(workspace);
        }
    }
    Ok(identity)
}

pub(crate) struct RestoreIdentity { path:PathBuf, rollback_path:Option<PathBuf>, committed:bool }
impl RestoreIdentity {
    pub(crate) fn prepare(paths:&CorePaths,workspace:&str) -> CoreResult<Self> {
        if !valid_workspace_id(workspace) {return Err("恢复工作区标识无效，当前数据未修改。".into());}
        let path=paths.root.join(MANIFEST);
        let previous=match fs::read(&path) {Ok(bytes)=>Some(bytes),Err(error) if error.kind()==std::io::ErrorKind::NotFound=>None,Err(error)=>return Err(err("恢复原工作区清单",error))};
        let mut descriptor=workspace_descriptor(paths);
        descriptor["schemaVersion"]=json!(1);descriptor["id"]=json!(workspace);
        if let Some(bytes)=&previous {
            descriptor=serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(bytes)).map_err(|e|err("恢复原工作区清单",e))?;
            if bytes.len()>1024*1024 || !descriptor.is_object() || descriptor["schemaVersion"]!=1 || descriptor.get("id").is_some_and(|id|!id.as_str().is_some_and(valid_workspace_id)) {return Err("当前工作区清单无效，未改变数据库或目录身份。".into());}
            let configured:CorePaths=serde_json::from_value(descriptor["paths"].clone()).map_err(|e|err("当前目录清单已变化，未恢复",e))?;
            for (before,current) in [(&configured.database_dir,&paths.database_dir),(&configured.vault_dir,&paths.vault_dir),(&configured.cache_dir,&paths.cache_dir),(&configured.backups_dir,&paths.backups_dir),(&configured.reports_dir,&paths.reports_dir),(&configured.logs_dir,&paths.logs_dir)] {
                if !before.is_absolute() || !same_path(before,current) {return Err("当前目录清单在打开后变化，请重新打开再恢复；数据库未替换。".into());}
            }
            descriptor["id"]=json!(workspace);
        }
        let rollback_path=if let Some(bytes)=previous {let rollback=path.with_extension(format!("json.restore-rollback-{}",crate::id("identity")));atomic_bytes(&rollback,&bytes)?;Some(rollback)} else {None};
        let guard=Self{path,rollback_path,committed:false};
        atomic_json(&guard.path,&descriptor)?;
        Ok(guard)
    }
    pub(crate) fn rollback(&mut self) -> CoreResult<()> {
        if self.committed {return Ok(());}
        if let Some(path)=&self.rollback_path {fs::rename(path,&self.path).map_err(|e|err("恢复原工作区清单回退",e))?;} else {
            match fs::remove_file(&self.path) {Ok(())=>{},Err(error) if error.kind()==std::io::ErrorKind::NotFound=>{},Err(error)=>return Err(err("恢复目录身份回退",error))}
        }
        self.committed=true;Ok(())
    }
    pub(crate) fn commit(mut self) {self.committed=true;if let Some(path)=&self.rollback_path {let _=fs::remove_file(path);}}
}
impl Drop for RestoreIdentity {
    fn drop(&mut self) {
        let _=self.rollback();
    }
}

impl WorkspaceRegistry {
    pub fn open(bootstrap:PathBuf) -> CoreResult<Self> {
        let path = bootstrap.join("workspaces.json");
        let value = if path.is_file(){read_json(&path)?}else{json!({"schemaVersion":1,"selectedId":null,"items":[]})};
        if value["schemaVersion"] != 1 || !value["items"].is_array(){return Err("工作区注册表版本不兼容".into());}
        Ok(Self{root:bootstrap,value})
    }
    pub fn selected(&self) -> Option<PathBuf> {
        self.value["items"].as_array()?.iter().find(|v|v["id"]==self.value["selectedId"]).and_then(|v|v["path"].as_str()).map(PathBuf::from)
    }
    /// Validate saved data before Core::open can create directories or a new database.
    pub fn startup_root(&self, explicit_override: bool) -> CoreResult<PathBuf> {
        if explicit_override { return Ok(self.root.clone()); }
        if self.value["selectedId"].is_null() { return Ok(crate::default_workspace_root(&self.root)); }
        let path = self.selected().filter(|path| path.is_absolute()).ok_or(
            "保存的工作区索引缺少有效的选中目录，原注册表已保留；请修复记录或手动选择其他工作区。"
        )?;
        let checked = inspect_workspace(&path).map_err(|message| format!(
            "保存的工作区暂时无法打开：{}（{message}）。原选择已保留，请恢复该目录或手动选择其他工作区。", path.display()
        ))?;
        if checked["openAllowed"] != true {
            return Err(format!(
                "保存的工作区无法打开：{}（类型：{}，数据库版本：{}，完整性：{}）。原选择已保留，请使用匹配版本或手动选择其他工作区。",
                path.display(), checked["kind"], checked["schemaVersion"], checked["integrity"]
            ));
        }
        if checked["id"] != self.value["selectedId"] {
            return Err(format!("保存的工作区身份与目录不匹配：{}。原选择已保留，请核对原数据目录。", path.display()));
        }
        Ok(path)
    }
    pub fn list(&self) -> Value { self.value.clone() }
    pub fn select(&mut self, descriptor:Value) -> CoreResult<()> {
        let mut next = self.value.clone();
        let entries = next["items"].as_array_mut().ok_or("工作区注册表无效")?;
        entries.retain(|v|v["id"]!=descriptor["id"] && !v["path"].as_str().zip(descriptor["path"].as_str()).is_some_and(|(before,after)|same_path(Path::new(before),Path::new(after))));
        entries.insert(0,descriptor.clone());
        entries.truncate(20);
        next["selectedId"] = descriptor["id"].clone();
        fs::create_dir_all(&self.root).map_err(|e|err("工作区注册表",e))?;
        atomic_json(&self.root.join("workspaces.json"),&next)?;
        self.value = next;
        Ok(())
    }
}
