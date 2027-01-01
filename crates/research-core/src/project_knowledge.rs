//! Project-scoped, immutable user material and verifiable lexical context.
use crate::managed_files::{self, EntryKind, ManagedTreeRef, TreeLimits, TreeManifest};
use crate::{err, hash, id, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS project_knowledge_files(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,name TEXT NOT NULL,current_version TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE UNIQUE INDEX IF NOT EXISTS project_knowledge_name ON project_knowledge_files(project_id,name);
CREATE TABLE IF NOT EXISTS project_knowledge_versions(file_id TEXT NOT NULL,version TEXT NOT NULL,project_id TEXT NOT NULL,relative_root TEXT NOT NULL,tree_hash TEXT NOT NULL,manifest TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,PRIMARY KEY(file_id,version));
CREATE INDEX IF NOT EXISTS project_knowledge_versions_project ON project_knowledge_versions(project_id,file_id,version);
"#;
const MAX_DOCUMENTS: usize = 300;
const MAX_TEXT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TEXT_TOTAL: usize = 32 * 1024 * 1024;
const MAX_NOTEBOOK_CELLS: usize = 10_000;
const SEGMENT_CHARACTERS: usize = 1200;
const MAX_SEGMENTS_PER_SOURCE: usize = 256;

// A trailing newline terminates the last quoted line; it does not quote the next one.
fn quoted_line_end(line_start: usize, quote: &str) -> usize {
    line_start + quote.strip_suffix('\n').unwrap_or(quote).bytes().filter(|byte| *byte == b'\n').count()
}

#[path = "project_knowledge/progressive.rs"]
mod progressive;
#[path = "project_knowledge/note_metadata.rs"]
mod note_metadata;

fn limits() -> TreeLimits {
    TreeLimits {
        max_entries: 100_000,
        max_depth: 64,
        max_total_bytes: 2 * 1024 * 1024 * 1024,
        max_file_bytes: 512 * 1024 * 1024,
    }
}
fn table_exists(db: &Connection, name: &str) -> CoreResult<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |row| row.get(0),
    )
    .map_err(|error| err("项目资料表检查", error))
}
pub(crate) fn schema_complete(db: &Connection) -> CoreResult<bool> {
    for (table, columns) in [
        (
            "project_knowledge_files",
            vec![
                "id",
                "project_id",
                "name",
                "current_version",
                "data",
                "created_at",
                "updated_at",
            ],
        ),
        (
            "project_knowledge_versions",
            vec![
                "file_id",
                "version",
                "project_id",
                "relative_root",
                "tree_hash",
                "manifest",
                "data",
                "created_at",
            ],
        ),
    ] {
        for column in columns {
            if !crate::has_column(db, table, column)? {
                return Ok(false);
            }
        }
    }
    for (index, expected) in [
        ("project_knowledge_name", vec!["project_id", "name"]),
        (
            "project_knowledge_versions_project",
            vec!["project_id", "file_id", "version"],
        ),
    ] {
        let mut statement = db
            .prepare("SELECT name FROM pragma_index_info(?1) ORDER BY seqno")
            .map_err(|error| err("项目资料索引", error))?;
        let actual = statement
            .query_map([index], |row| row.get::<_, String>(0))
            .map_err(|error| err("项目资料索引", error))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| err("项目资料索引", error))?;
        if actual != expected {
            return Ok(false);
        }
    }
    Ok(true)
}
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let sorted: BTreeMap<_, _> = object
                .iter()
                .map(|(key, value)| (key.clone(), canonical(value)))
                .collect();
            json!(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        _ => value.clone(),
    }
}
fn fingerprint(value: &Value) -> String {
    hash(canonical(value).to_string().as_bytes())
}
fn required_id<'a>(args: &'a Value, key: &str) -> CoreResult<&'a str> {
    let value = text(args, key);
    if !crate::reading::valid_id(value) {
        return Err(format!("项目资料：{key} 标识无效。"));
    }
    Ok(value)
}
fn project(db: &Connection, project_id: &str) -> CoreResult<Value> {
    if crate::local_lifecycle::deleted(db, "project", project_id)? {
        return Err("项目已移入回收站，请恢复后读取资料。".into());
    }
    let raw: Option<String> = db
        .query_row(
            "SELECT data FROM projects WHERE id=?1",
            [project_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| err("项目读取", error))?;
    let value: Value = serde_json::from_str(&raw.ok_or("没有找到这个项目。")?)
        .map_err(|error| err("项目记录", error))?;
    if value["id"] != project_id {
        return Err("项目身份与记录不一致，原记录保留。".into());
    }
    Ok(value)
}
fn project_fingerprint(db: &Connection, project: &Value) -> CoreResult<String> {
    Ok(fingerprint(
        &json!({"project":project,"lifecycle":crate::local_lifecycle::epoch(db,"project",text(project,"id"))?}),
    ))
}
fn parse_manifest(raw: &str, tree_hash: &str) -> CoreResult<TreeManifest> {
    let manifest: TreeManifest =
        serde_json::from_str(raw).map_err(|error| err("项目资料清单", error))?;
    let checked = managed_files::manifest_for_entries(manifest.entries.clone())?;
    if manifest.format_version != 1
        || manifest.tree_hash != tree_hash
        || checked.tree_hash != manifest.tree_hash
    {
        return Err("项目资料清单指纹不一致，原文件保留。".into());
    }
    Ok(manifest)
}
pub(crate) fn retained_trees(db: &Connection) -> CoreResult<Vec<ManagedTreeRef>> {
    if !table_exists(db, "project_knowledge_versions")? {
        if table_exists(db, "project_knowledge_files")? {
            return Err("项目资料结构不完整，未省略已有资料。".into());
        }
        return Ok(Vec::new());
    }
    if !schema_complete(db)? {
        return Err("项目资料结构不完整，未省略已有资料。".into());
    }
    let mut statement=db.prepare("SELECT file_id,version,project_id,relative_root,tree_hash,manifest FROM project_knowledge_versions ORDER BY project_id,file_id,version").map_err(|error|err("项目资料保留版本",error))?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .map_err(|error| err("项目资料保留版本", error))?;
    let mut trees = Vec::new();
    for row in rows {
        let (file_id, version, project_id, relative_root, tree_hash, raw) =
            row.map_err(|error| err("项目资料版本", error))?;
        if !crate::reading::valid_id(&file_id)
            || !crate::reading::valid_id(&project_id)
            || version.parse::<u64>().is_err()
        {
            return Err("项目资料版本身份无效，未省略该版本。".into());
        }
        managed_files::safe_relative_path(&relative_root)?;
        let expected = format!("projects/{project_id}/knowledge/{file_id}/{version}/content");
        if relative_root != expected {
            return Err("项目资料版本目录与身份不一致，未改写目录。".into());
        }
        trees.push(ManagedTreeRef {
            domain: "projects".into(),
            owner_id: project_id,
            version: format!("{file_id}-v{version}"),
            relative_root,
            manifest: parse_manifest(&raw, &tree_hash)?,
        });
    }
    Ok(trees)
}
fn file_record(db: &Connection, project_id: &str, file_id: &str) -> CoreResult<Value> {
    let raw: Option<(String, String, String)> = db
        .query_row(
            "SELECT project_id,current_version,data FROM project_knowledge_files WHERE id=?1",
            [file_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|error| err("项目资料", error))?;
    let (owner, version, raw) = raw.ok_or("没有找到这份项目资料。")?;
    let value: Value = serde_json::from_str(&raw).map_err(|error| err("项目资料记录", error))?;
    if owner != project_id
        || value["projectId"] != owner
        || value["id"] != file_id
        || value["version"] != version
    {
        return Err("这份资料不属于当前项目或记录身份不一致。".into());
    }
    Ok(value)
}
fn version_manifest(db: &Connection, file: &Value) -> CoreResult<(String, TreeManifest)> {
    let (owner,relative,tree_hash,raw):(String,String,String,String)=db.query_row("SELECT project_id,relative_root,tree_hash,manifest FROM project_knowledge_versions WHERE file_id=?1 AND version=?2",params![text(file,"id"),text(file,"version")],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).map_err(|error|err("项目资料当前版本",error))?;
    if owner != text(file, "projectId")
        || relative
            != format!(
                "projects/{owner}/knowledge/{}/{}/content",
                text(file, "id"),
                text(file, "version")
            )
        || file["relativeRoot"] != relative
        || file["treeHash"] != tree_hash
    {
        return Err("项目资料目录身份不一致。".into());
    }
    managed_files::safe_relative_path(&relative)?;
    Ok((relative, parse_manifest(&raw, &tree_hash)?))
}
fn reject_ancestors(path: &Path) -> CoreResult<()> {
    for ancestor in path.ancestors() {
        if ancestor.exists() {
            managed_files::reject_reparse(ancestor)?;
        }
    }
    Ok(())
}
fn content_kind(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "md" | "markdown" => "markdown",
        "txt" | "csv" | "tsv" | "json" | "yaml" | "yml" | "tex" | "log" | "py" | "pyi" | "m"
        | "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hxx" | "ini" | "cfg" | "conf" | "toml"
        | "config" | "properties" => "text",
        "ipynb" => "notebook",
        _ => "binary",
    }
}

struct ProjectText {
    body: String,
    cell: Option<(usize, &'static str)>,
}
#[derive(serde::Deserialize)]
struct Notebook {
    cells: Vec<NotebookCell>,
}
#[derive(serde::Deserialize)]
#[serde(tag = "cell_type")]
enum NotebookCell {
    #[serde(rename = "code")]
    Code { source: NotebookSource },
    #[serde(rename = "markdown")]
    Markdown { source: NotebookSource },
    #[serde(other)]
    Other,
}
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum NotebookSource {
    Text(String),
    Lines(Vec<String>),
}
impl NotebookSource {
    fn into_text(self) -> String {
        match self {
            Self::Text(body) => body,
            Self::Lines(lines) => lines.concat(),
        }
    }
}
fn extract_project_text(path: &str, bytes: &[u8]) -> CoreResult<Vec<ProjectText>> {
    let full =
        std::str::from_utf8(bytes).map_err(|_| "项目资料不是有效 UTF-8 文本，原字节保留。")?;
    if content_kind(path) != "notebook" {
        return Ok(vec![ProjectText {
            body: full.to_string(),
            cell: None,
        }]);
    }
    let notebook: Notebook = serde_json::from_str(full)
        .map_err(|error| err("Notebook 单元 source 格式无效，原文件保留", error))?;
    if notebook.cells.len() > MAX_NOTEBOOK_CELLS {
        return Err("Notebook 单元超过读取上限，请缩小资料范围；原文件保留。".into());
    }
    let mut parts = Vec::new();
    for (index, cell) in notebook.cells.into_iter().enumerate() {
        let (source, kind) = match cell {
            NotebookCell::Code { source } => (source, "code"),
            NotebookCell::Markdown { source } => (source, "markdown"),
            NotebookCell::Other => continue,
        };
        let body = source.into_text();
        if !body.trim().is_empty() {
            parts.push(ProjectText {
                body,
                cell: Some((index + 1, kind)),
            });
        }
    }
    Ok(parts)
}
impl Core {
    pub(crate) fn project_knowledge_ops(
        &self,
        op: &str,
        args: &Value,
    ) -> Option<CoreResult<Value>> {
        Some(match op {
            "projects.knowledge.import.preview" => self.project_import_preview(args),
            "projects.knowledge.import.confirm" => self.project_import_confirm(args),
            "projects.knowledge.list" => self.project_knowledge_list(args),
            "projects.knowledge.read" => self.project_knowledge_read(args),
            "projects.knowledge.note.metadata.verify" => self.project_note_metadata_verify(args),
            "context.project.build" => self.context_project_build(args),
            "context.project.catalog" => self.context_project_catalog(args),
            "context.project.verify" => self.context_project_verify(args),
            _ => return None,
        })
    }
    fn project_import_preview(&self, args: &Value) -> CoreResult<Value> {
        let project_id = required_id(args, "projectId")?;
        let requested = PathBuf::from(text(args, "path"));
        if !requested.is_absolute() {
            return Err("请选择本地资料的绝对路径。".into());
        }
        reject_ancestors(&requested)?;
        let source = requested
            .canonicalize()
            .map_err(|error| err("项目资料来源", error))?;
        let name = source
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or("项目资料名称不可读取。")?;
        managed_files::safe_relative_path(name)?;
        let manifest = managed_files::scan_tree(&source, &limits())?;
        let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        let current = project(&db, project_id)?;
        let existing: Option<String> = db
            .query_row(
                "SELECT id FROM project_knowledge_files WHERE project_id=?1 AND name=?2",
                params![project_id, name],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| err("重复项目资料", error))?;
        let existing = existing
            .map(|file_id| file_record(&db, project_id, &file_id))
            .transpose()?;
        let file_id = existing
            .as_ref()
            .map(|value| text(value, "id").to_string())
            .unwrap_or_else(|| id("project-file"));
        let warnings:Vec<Value>=manifest.entries.iter().filter(|entry|entry.kind==EntryKind::File && (content_kind(&entry.relative_path)=="binary" || entry.bytes>MAX_TEXT_BYTES)).map(|entry|json!({"path":entry.relative_path,"code":"not-searchable-text","message":"原文件将完整保留；该格式或文件大小当前没有可检索文本。"})).collect();
        let mut preview = json!({"version":1,"projectId":project_id,"projectFingerprint":project_fingerprint(&db,&current)?,"id":file_id,"sourcePath":source,"name":name,"sourceKind":if source.is_file(){"file"}else{"directory"},"expectedVersion":existing.as_ref().map(|value|value["version"].clone()).unwrap_or(Value::Null),"manifest":manifest,"warnings":warnings,"existing":existing});
        preview["previewFingerprint"] = json!(fingerprint(&preview));
        Ok(json!({"preview":preview,"originalModified":false,"imported":false}))
    }
    fn project_import_confirm(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("导入需要确认 confirmed:true，原资料未修改。".into());
        }
        let preview = &args["preview"];
        let project_id = required_id(preview, "projectId")?;
        let file_id = required_id(preview, "id")?;
        let mut checked = preview.clone();
        let token = checked
            .as_object_mut()
            .ok_or("导入预览无效。")?
            .remove("previewFingerprint")
            .unwrap_or(Value::Null);
        if preview["version"] != 1 || token != fingerprint(&checked) {
            return Err("导入预览已改变，请重新预览。".into());
        }
        let name = text(preview, "name");
        managed_files::safe_relative_path(name)?;
        if Path::new(name).components().count() != 1 {
            return Err("资料名称必须是单个文件或目录名称。".into());
        }
        let source = PathBuf::from(text(preview, "sourcePath"));
        if !source.is_absolute() {
            return Err("导入来源必须是绝对路径。".into());
        }
        reject_ancestors(&source)?;
        let manifest: TreeManifest = serde_json::from_value(preview["manifest"].clone())
            .map_err(|error| err("项目资料预览清单", error))?;
        let normalized = managed_files::manifest_for_entries(manifest.entries.clone())?;
        if manifest.format_version != 1
            || normalized.tree_hash != manifest.tree_hash
            || source.file_name().and_then(|value| value.to_str()) != Some(name)
            || preview["sourceKind"]
                != if source.is_file() {
                    "file"
                } else if source.is_dir() {
                    "directory"
                } else {
                    "missing"
                }
        {
            return Err("资料名称、类型或预览清单已变化，请重新预览。".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| err("项目资料导入锁，文件尚未复制", error))?;
        self.model_pending_guard()?;
        let current = project(&tx, project_id)?;
        if project_fingerprint(&tx, &current)? != text(preview, "projectFingerprint") {
            return Err("项目已更新，请重新核对导入范围。".into());
        }
        let existing = file_record(&tx, project_id, file_id);
        let previous = if preview["expectedVersion"].is_null() {
            if existing.is_ok()
                || tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM project_knowledge_files WHERE id=?1)",
                        [file_id],
                        |row| row.get::<_, bool>(0),
                    )
                    .map_err(|error| err("资料身份检查", error))?
            {
                return Err("导入资料身份已被使用，请重新预览。".into());
            }
            None
        } else {
            let previous = existing?;
            if previous["version"] != preview["expectedVersion"] || previous["name"] != name {
                return Err("项目资料已有新版本，请重新预览。".into());
            }
            Some(previous)
        };
        let same_name: Option<String> = tx
            .query_row(
                "SELECT id FROM project_knowledge_files WHERE project_id=?1 AND name=?2",
                params![project_id, name],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| err("资料名称复核", error))?;
        if same_name
            .as_deref()
            .is_some_and(|identity| identity != file_id)
        {
            return Err("同名资料已登记，请重新预览并保留既有版本。".into());
        }
        managed_files::verify_tree(&source, &manifest)?;
        if managed_files::scan_tree(&source, &limits())?.tree_hash != manifest.tree_hash {
            return Err("原资料在预览后已变化，请重新预览。".into());
        }
        if let Some(previous) = &previous {
            if previous["treeHash"] == manifest.tree_hash {
                let (relative, previous_manifest) = version_manifest(&tx, previous)?;
                let root = self
                    .paths
                    .vault_dir
                    .join(managed_files::safe_relative_path(&relative)?);
                reject_ancestors(&root)?;
                managed_files::verify_tree(&root, &previous_manifest)?;
                return Ok(
                    json!({"file":previous,"reused":true,"originalModified":false,"versionPreserved":true}),
                );
            }
        }
        let version = previous
            .as_ref()
            .map(|value| text(value, "version").parse::<u64>())
            .transpose()
            .map_err(|_| "项目资料版本无效")?
            .unwrap_or(0)
            .checked_add(1)
            .ok_or("项目资料版本已超出范围")?
            .to_string();
        let relative = format!("projects/{project_id}/knowledge/{file_id}/{version}/content");
        let destination = self
            .paths
            .vault_dir
            .join(managed_files::safe_relative_path(&relative)?);
        reject_ancestors(&self.paths.vault_dir)?;
        reject_ancestors(&destination)?;
        let staging_parent = self.paths.vault_dir.join("projects/.staging");
        reject_ancestors(&staging_parent)?;
        fs::create_dir_all(&staging_parent).map_err(|error| err("项目资料暂存目录", error))?;
        let staging = staging_parent.join(id("project-import"));
        managed_files::copy_tree_verified(&source, &staging, &manifest)?;
        let published = managed_files::publish_immutable(&staging, &destination, &manifest)?;
        let at = now();
        let file = json!({"id":file_id,"projectId":project_id,"name":name,"version":version,"treeHash":manifest.tree_hash,"relativeRoot":relative,"sourceKind":preview["sourceKind"],"originalSourcePath":source,"files":manifest.entries.iter().filter(|entry|entry.kind==EntryKind::File).map(|entry|json!({"path":entry.relative_path,"bytes":entry.bytes,"sha256":entry.sha256,"contentKind":content_kind(&entry.relative_path),"searchable":content_kind(&entry.relative_path)!="binary" && entry.bytes<=MAX_TEXT_BYTES})).collect::<Vec<_>>(),"createdAt":previous.as_ref().map(|value|value["createdAt"].clone()).unwrap_or(json!(at)),"updatedAt":at});
        tx.execute("INSERT INTO project_knowledge_versions(file_id,version,project_id,relative_root,tree_hash,manifest,data,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![file_id,version,project_id,relative,manifest.tree_hash,serde_json::to_string(&manifest).map_err(|error|err("项目资料清单保存",error))?,file.to_string(),at]).map_err(|error|err("项目资料版本登记，完整文件已保留",error))?;
        tx.execute("INSERT INTO project_knowledge_files(id,project_id,name,current_version,data,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(id) DO UPDATE SET current_version=excluded.current_version,data=excluded.data,updated_at=excluded.updated_at",params![file_id,project_id,name,version,file.to_string(),text(&file,"createdAt"),at]).map_err(|error|err("项目资料登记，完整文件已保留",error))?;
        tx.commit()
            .map_err(|error| err("项目资料提交，完整文件已保留", error))?;
        Ok(
            json!({"file":file,"reused":false,"originalModified":false,"versionPreserved":true,"publication":published}),
        )
    }
    fn project_knowledge_list(&self, args: &Value) -> CoreResult<Value> {
        let state = self.project_context_state(required_id(args, "projectId")?)?;
        Ok(
            json!({"items":state.files,"sources":state.catalog,"projectId":state.project["id"],"warnings":state.warnings}),
        )
    }
    fn project_knowledge_read(&self, args: &Value) -> CoreResult<Value> {
        let project_id = required_id(args, "projectId")?;
        let file_id = required_id(args, "id")?;
        let (file, relative, manifest) = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
            project(&db, project_id)?;
            let file = file_record(&db, project_id, file_id)?;
            let (relative, manifest) = version_manifest(&db, &file)?;
            (file, relative, manifest)
        };
        let root = self
            .paths
            .vault_dir
            .join(managed_files::safe_relative_path(&relative)?);
        reject_ancestors(&root)?;
        managed_files::verify_tree(&root, &manifest)?;
        let files: Vec<_> = manifest
            .entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::File)
            .collect();
        let requested = text(args, "path");
        if requested.is_empty() && files.len() != 1 {
            return Ok(
                json!({"file":file,"files":file["files"],"text":Value::Null,"reason":"请选择资料内的一个文件。"}),
            );
        }
        let selected = if requested.is_empty() {
            files[0]
        } else {
            managed_files::safe_relative_path(requested)?;
            files
                .into_iter()
                .find(|entry| entry.relative_path == requested)
                .ok_or("只能读取当前资料清单内的文件。")?
        };
        if content_kind(&selected.relative_path) == "binary" || selected.bytes > MAX_TEXT_BYTES {
            return Ok(
                json!({"file":file,"text":Value::Null,"locator":{"relativePath":selected.relative_path,"page":Value::Null},"contentFingerprint":selected.sha256,"reason":"原文件完整保留，该格式或大小当前没有可检索文本。"}),
            );
        }
        let bytes = managed_files::read_file_verified(
            &root.join(managed_files::safe_relative_path(&selected.relative_path)?),
            selected.sha256.as_deref().ok_or("项目资料缺少内容哈希。")?,
            selected.bytes,
        )?;
        if selected.sha256.as_deref() != Some(hash(&bytes).as_str()) {
            return Err("项目资料字节已改变，请恢复原版本或重新导入。".into());
        }
        let parts = extract_project_text(&selected.relative_path, &bytes)?;
        let budget = args["maxCharacters"]
            .as_u64()
            .unwrap_or(24_000)
            .min(120_000) as usize;
        if content_kind(&selected.relative_path) == "notebook" {
            let mut full = String::new();
            let mut total_characters = 0;
            let mut cells = Vec::new();
            for part in &parts {
                let (index, kind) = part.cell.ok_or("Notebook 单元定位缺失。")?;
                let heading = format!(
                    "{}单元 {index} ({kind})\n",
                    if full.is_empty() { "" } else { "\n\n" }
                );
                total_characters += heading.chars().count();
                full.push_str(&heading);
                let excerpt: String = part
                    .body
                    .chars()
                    .take(budget.saturating_sub(total_characters))
                    .collect();
                let characters = excerpt.chars().count();
                let cell_characters = part.body.chars().count();
                if !excerpt.is_empty() {
                    cells.push(json!({"text":excerpt,"locator":{"relativePath":selected.relative_path,"cellIndex":index,"cellType":kind,"lineBasis":"notebook-cell","lineStart":1,"lineEnd":1+excerpt.chars().filter(|character|*character=='\n').count(),"page":Value::Null},"characters":characters,"totalCharacters":cell_characters,"truncated":characters<cell_characters}));
                }
                full.push_str(&part.body);
                total_characters += cell_characters;
            }
            let excerpt: String = full.chars().take(budget).collect();
            return Ok(
                json!({"file":file,"text":excerpt,"cells":cells,"totalCells":parts.len(),"contentFingerprint":selected.sha256,"locator":{"relativePath":selected.relative_path,"lineBasis":"notebook-cell","page":Value::Null},"characters":excerpt.chars().count(),"totalCharacters":total_characters,"truncated":excerpt.chars().count()<total_characters,"reason":if parts.is_empty(){json!("Notebook 没有可读取的 code 或 markdown 单元正文；outputs 和 raw 单元不作为项目文本。") }else{Value::Null}}),
            );
        }
        let full = parts.into_iter().next().ok_or("项目资料正文缺失。")?.body;
        let excerpt: String = full.chars().take(budget).collect();
        Ok(
            json!({"file":file,"text":excerpt,"contentFingerprint":selected.sha256,"locator":{"relativePath":selected.relative_path,"lineStart":1,"lineEnd":excerpt.lines().count(),"page":Value::Null},"characters":excerpt.chars().count(),"totalCharacters":full.chars().count(),"truncated":excerpt.chars().count()<full.chars().count()}),
        )
    }
}

struct ProjectState {
    project: Value,
    project_fingerprint: String,
    membership_fingerprint: String,
    papers: Vec<String>,
    notes: Vec<Value>,
    sessions: Vec<(Value, Vec<Value>)>,
    files: Vec<Value>,
    catalog: Vec<Value>,
    warnings: Vec<Value>,
}
#[derive(Clone)]
struct Document {
    source: Value,
    body: String,
}
struct Segment {
    document: usize,
    start: usize,
    end: usize,
    quote: String,
    line_start: usize,
    line_end: usize,
    score: usize,
}
fn linked(project: &Value, key: &str) -> CoreResult<Vec<String>> {
    let mut ids = BTreeSet::new();
    if project.get(key).is_some_and(|value| !value.is_array()) {
        return Err("项目成员列表格式无效，未扩展到全库。".into());
    }
    if project[key]
        .as_array()
        .is_some_and(|values| values.len() > 10_000)
    {
        return Err("项目成员超过单类上限。".into());
    }
    for value in project[key].as_array().into_iter().flatten() {
        let id = value
            .as_str()
            .filter(|value| crate::reading::valid_id(value))
            .ok_or("项目成员标识无效，未扩展到全库。")?;
        ids.insert(id.to_string());
    }
    Ok(ids.into_iter().collect())
}
fn source_key(project_id: &str, kind: &str, identity: &str) -> String {
    format!("project:{project_id}:{kind}:{identity}")
}
fn message_body(message: &Value) -> &str {
    if text(message, "text").is_empty() {
        text(message, "content")
    } else {
        text(message, "text")
    }
}
fn discussion_messages(db: &Connection, session: &Value) -> CoreResult<Vec<Value>> {
    let mut messages = crate::reading::messages(db, text(session, "id"))?;
    if messages.is_empty() {
        messages = session["messages"].as_array().cloned().unwrap_or_default();
        for (ordinal, message) in messages.iter_mut().enumerate() {
            message["id"] = json!(format!("legacy-{}-{ordinal}", text(session, "id")));
            message["ordinal"] = json!(ordinal);
            message["legacyLocalRecord"] = json!(true);
        }
    }
    Ok(messages
        .into_iter()
        .filter(|message| {
            !message_body(message).is_empty()
                && (text(message, "role") != "assistant"
                    || matches!(text(message, "status"), "" | "completed"))
        })
        .collect())
}
fn document(
    project_id: &str,
    kind: &str,
    identity: &str,
    title: &str,
    version: Value,
    locator: Value,
    body: String,
) -> Document {
    Document {
        source: json!({"sourceKind":kind,"sourceKey":source_key(project_id,kind,identity),"sourceId":identity,"projectId":project_id,"title":title,"version":version,"contentFingerprint":hash(body.as_bytes()),"locator":locator,"level":if kind=="discussion"{"saved-discussion"}else{"local-user-content"},"verification":if kind=="discussion"{"saved-discussion; not original-paper-evidence"}else{"local-content"},"page":Value::Null,"pageLinkable":false}),
        body,
    }
}
fn paper_version(paper: &Value, passage: Option<&Value>) -> Value {
    let identity = passage.map(|passage| {
        let mut identity = json!({});
        for field in [
            "id",
            "paperId",
            "attachmentKey",
            "source",
            "section",
            "sectionId",
            "kind",
            "blockIndex",
            "parserVersion",
            "quoteSource",
            "parserText",
            "page",
            "parserPage",
            "pageStatus",
            "pageLinkable",
            "verification",
        ] {
            identity[field] = passage[field].clone();
        }
        for field in [
            "workspaceId",
            "libraryIdentity",
            "libraryScope",
            "paperId",
            "itemKey",
            "attachmentKey",
            "contentSha256",
            "contentStatus",
            "extractionMethod",
            "extractionVersion",
            "extractionFingerprint",
        ] {
            identity["snapshot"][field] = passage["sourceSnapshot"][field].clone();
        }
        fingerprint(&identity)
    });
    json!({"paperFingerprint":fingerprint(paper),"passageFingerprint":identity})
}
pub(crate) fn validate_scope(scope: &Value) -> CoreResult<()> {
    let scope = scope.as_object().ok_or("项目范围必须为对象。")?;
    for key in scope.keys() {
        if ![
            "kind",
            "projectId",
            "mode",
            "selected",
            "query",
            "maxCharacters",
        ]
        .contains(&key.as_str())
        {
            return Err(format!("项目范围含未知字段 {key}，未扩大检索范围。"));
        }
    }
    if scope.get("query").is_some_and(|value| {
        !value.is_string() || value.as_str().unwrap_or("").chars().count() > 200_000
    }) {
        return Err("检索词必须是长度受限的文本。".into());
    }
    if scope.get("mode").is_some_and(|value| !value.is_string()) {
        return Err("项目范围模式必须是文本。".into());
    }
    if scope
        .get("maxCharacters")
        .is_some_and(|value| value.as_u64().is_none())
    {
        return Err("上下文预算必须是非负整数。".into());
    }
    if let Some(selected) = scope.get("selected") {
        let selected = selected.as_object().ok_or("手动来源必须是对象。")?;
        for (key, values) in selected {
            if !["paperIds", "noteIds", "sessionIds", "messageIds", "fileIds", "projectFieldIds"]
                .contains(&key.as_str())
            {
                return Err(format!("手动来源含未知分组 {key}。"));
            }
            let values = values.as_array().ok_or("手动来源必须是标识列表。")?;
            if values.len() > 10_000 {
                return Err("手动来源超过单组上限。".into());
            }
            if key == "projectFieldIds" && values.iter().any(|value| {
                !matches!(value.as_str(), Some("question" | "description" | "conclusions"))
            }) {
                return Err("项目字段范围含未知字段。".into());
            }
        }
    }
    Ok(())
}
fn source_allowed(scope: &Value, source: &Value) -> bool {
    let mode = text(scope, "mode");
    let selected = &scope["selected"];
    let chosen = |key: &str, identity: &str| {
        selected[key]
            .as_array()
            .into_iter()
            .flatten()
            .any(|value| value == identity)
    };
    match text(source, "sourceKind") {
        "project-metadata" => matches!(mode, "auto" | "all")
            || mode == "selected" && chosen("projectFieldIds", text(&source["locator"], "field")),
        "paper" => {
            matches!(mode, "auto" | "all" | "papers")
                || mode == "selected" && chosen("paperIds", text(source, "paperId"))
        }
        "note" => {
            matches!(mode, "auto" | "all" | "notes")
                || mode == "selected" && chosen("noteIds", text(source, "sourceId"))
        }
        "discussion" => {
            matches!(mode, "auto" | "all")
                || mode == "selected"
                    && (chosen("sessionIds", text(&source["locator"], "sessionId"))
                        || chosen("messageIds", text(&source["locator"], "messageId")))
        }
        "user-file" => {
            matches!(mode, "auto" | "all")
                || mode == "selected" && chosen("fileIds", text(&source["locator"], "fileId"))
        }
        _ => false,
    }
}
fn project_terms(query: &str) -> (Vec<String>, Vec<Value>) {
    let (mut terms, expanded) = crate::context::retrieval_terms(query);
    let mut run = Vec::new();
    let flush = |run: &mut Vec<char>, terms: &mut Vec<String>| {
        for pair in run.windows(2) {
            let term: String = pair.iter().collect();
            if !terms.contains(&term) && terms.len() < 120 {
                terms.push(term);
            }
        }
        run.clear();
    };
    for character in query.chars() {
        if ('\u{3400}'..='\u{9fff}').contains(&character) {
            run.push(character);
        } else {
            flush(&mut run, &mut terms);
        }
    }
    flush(&mut run, &mut terms);
    (terms, expanded)
}
fn segments(document: usize, body: &str, terms: &[String]) -> Vec<Segment> {
    let chars: Vec<char> = body.chars().collect();
    let mut start = 0;
    let mut line = 1;
    let mut output = Vec::new();
    while start < chars.len() && output.len() < MAX_SEGMENTS_PER_SOURCE {
        let limit = (start + SEGMENT_CHARACTERS).min(chars.len());
        let end = if limit < chars.len() {
            (start + 200..limit)
                .rev()
                .find(|index| chars[*index] == '\n')
                .map(|index| index + 1)
                .unwrap_or(limit)
        } else {
            limit
        };
        let quote: String = chars[start..end].iter().collect();
        let line_end = quoted_line_end(line, &quote);
        let lower = quote.to_lowercase();
        let score = terms
            .iter()
            .filter(|term| !term.is_empty())
            .map(|term| lower.matches(&term.to_lowercase()).count())
            .sum();
        if !quote.trim().is_empty() {
            output.push(Segment {
                document,
                start,
                end,
                quote,
                line_start: line,
                line_end,
                score,
            });
        }
        line += chars[start..end].iter().filter(|character| **character == '\n').count();
        start = end;
    }
    output
}
fn path_score(source: &Value, terms: &[String]) -> usize {
    let path = text(&source["locator"], "relativePath").to_lowercase();
    terms.iter().filter(|term| !term.is_empty() && path.contains(&term.to_lowercase())).count() * 100
}
fn document_group(source: &Value) -> String {
    match text(source, "sourceKind") {
        "paper" => format!("paper:{}", text(source, "paperId")),
        "user-file" => format!("file:{}", text(&source["locator"], "fileId")),
        "discussion" => format!("discussion:{}", text(&source["locator"], "sessionId")),
        "note" => format!("note:{}", text(source, "sourceId")),
        kind => kind.to_string(),
    }
}
fn retain_documents(documents: Vec<Document>, terms: &[String], warnings: &mut Vec<Value>) -> Vec<Document> {
    let original = documents.len();
    let mut groups: BTreeMap<String, Vec<(usize, Document)>> = BTreeMap::new();
    for document in documents {
        let score = segments(0, &document.body, terms).iter().map(|part| part.score).max().unwrap_or(0)
            + path_score(&document.source, terms);
        groups.entry(document_group(&document.source)).or_default().push((score, document));
    }
    let mut groups: Vec<_> = groups.into_values().map(|mut group| {
        group.sort_by(|a, b| b.0.cmp(&a.0));
        group.into_iter()
    }).collect();
    let mut retained = Vec::new();
    let mut total = 0usize;
    loop {
        let mut remaining = false;
        for group in &mut groups {
            if let Some((_, document)) = group.next() {
                remaining = true;
                if retained.len() < MAX_DOCUMENTS && total.saturating_add(document.body.len()) <= MAX_TEXT_TOTAL {
                    total += document.body.len();
                    retained.push(document);
                }
            }
        }
        if !remaining { break; }
    }
    if retained.len() < original {
        warnings.push(json!({"code":"project-text-limit","omitted":original-retained.len(),"message":"本次在资料组间选择来源；部分来源超过读取上限未供给，可缩小范围继续检索。"}));
    }
    retained
}
fn file_text_documents(project_id: &str, file: &Value, relative: &str, path: &str, bytes: &[u8]) -> CoreResult<Vec<Document>> {
    extract_project_text(path, bytes)?.into_iter().map(|part| {
        let mut identity = format!("{}:{}", text(file, "id"), path);
        let mut title = format!("{} / {}", text(file, "name"), path);
        let mut locator = json!({"fileId":file["id"],"relativeRoot":relative,"relativePath":path,"page":Value::Null});
        if let Some((index, kind)) = part.cell {
            identity.push_str(&format!(":cell:{index}"));
            title.push_str(&format!(" / 单元 {index} ({kind})"));
            locator["cellIndex"] = json!(index);
            locator["cellType"] = json!(kind);
            locator["lineBasis"] = json!("notebook-cell");
        }
        Ok(document(project_id,"user-file",&identity,&title,
            json!({"fileId":file["id"],"revision":file["version"],"treeHash":file["treeHash"]}),locator,part.body))
    }).collect()
}
impl Core {
    /// Complete local bodies for the staged planner. This path does not refresh Zotero,
    /// source audits, note projections, or the legacy single-request context bundle.
    pub(crate) fn analysis_project_documents(&self, scope: &Value) -> CoreResult<Value> {
        validate_scope(scope)?;
        if !matches!(text(scope, "mode"), "auto" | "all" | "papers" | "notes" | "selected") {
            return Err("项目分段分析范围无效。".into());
        }
        let state = self.project_context_state(text(scope, "projectId"))?;
        for key in ["paperIds", "noteIds", "sessionIds", "messageIds", "fileIds"] {
            for value in scope["selected"][key].as_array().into_iter().flatten() {
                let id=value.as_str().filter(|id|crate::reading::valid_id(id)).ok_or("手动来源标识无效。")?;
                if !state.catalog.iter().any(|source|source["selectionKind"] == key && source["id"] == id) {
                    return Err("手动来源不属于当前有效项目成员，未读取其他项目资料。".into());
                }
            }
        }
        let (local, mut warnings) = self.project_local_documents(&state, scope, &[])?;
        warnings.extend(state.warnings.clone());
        let papers = state.papers.iter().filter(|id| {
            matches!(text(scope,"mode"), "auto" | "all" | "papers") ||
            text(scope,"mode") == "selected" && scope["selected"]["paperIds"].as_array().into_iter().flatten().any(|value|value == *id)
        }).cloned().collect::<Vec<_>>();
        Ok(json!({"documents":local.into_iter().map(|document|json!({"source":document.source,"body":document.body})).collect::<Vec<_>>(),"papers":papers,"issues":warnings,"scopeState":{"projectFingerprint":state.project_fingerprint,"membershipFingerprint":state.membership_fingerprint}}))
    }
    fn project_paper_version(&self, paper: &Value, passage: Option<&Value>) -> CoreResult<Value> {
        let mut version = paper_version(paper, passage);
        if let Some(passage) = passage {
            let parser = if text(passage, "parserVersion") == "pdfjs-text" {
                "pdf-text"
            } else {
                "mineru"
            };
            let record:Option<(String,String,String)>=self.db.lock().map_err(|_|"SQLite锁失效")?.query_row("SELECT fingerprint,data,indexed_at FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser=?3",params![text(paper,"id"),text(passage,"attachmentKey"),parser],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional().map_err(|error|err("项目文献提取版本",error))?;
            version["indexFingerprint"] = json!(record.map(|record| fingerprint(&json!(record))));
        }
        Ok(version)
    }
    fn project_paper_passages(&self, source: &Value) -> CoreResult<(Vec<Value>, bool)> {
        let parser = if source["level"] == "fulltext-pdf-text" {
            "pdfjs-text"
        } else {
            "mineru%"
        };
        let identities = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
            let mut statement=db.prepare("SELECT id FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version LIKE ?3 ORDER BY block_index,id LIMIT ?4").map_err(|error|err("项目文献片段",error))?;
            let values = statement
                .query_map(
                    params![
                        text(source, "paperId"),
                        text(source, "attachmentKey"),
                        parser,
                        MAX_DOCUMENTS + 1
                    ],
                    |row| row.get::<_, String>(0),
                )
                .map_err(|error| err("项目文献片段", error))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| err("项目文献片段", error))?;
            values
        };
        let truncated = identities.len() > MAX_DOCUMENTS;
        let mut passages = Vec::new();
        for identity in identities.into_iter().take(MAX_DOCUMENTS) {
            let mut passage = self
                .passage_by_id(&identity)
                .ok_or("项目文献片段在读取时变化，请重新检索。")?;
            passage["level"] = source["level"].clone();
            passages.push(passage);
        }
        Ok((passages, truncated))
    }
    fn project_note_document(&self, project_id: &str, note: &Value) -> CoreResult<Document> {
        let current = self
            .db
            .lock()
            .map_err(|_| "SQLite锁失效")?
            .query_row(
                "SELECT title,content,updated_at FROM notes WHERE id=?1",
                [text(note, "id")],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .map_err(|error| err("项目笔记内容", error))?;
        Ok(document(
            project_id,
            "note",
            text(note, "id"),
            &current.0,
            json!({"updatedAt":current.2,"lifecycle":note["lifecycle"]}),
            json!({"noteId":note["id"],"page":Value::Null}),
            current.1,
        ))
    }
    fn project_context_state(&self, project_id: &str) -> CoreResult<ProjectState> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        let project = project(&db, project_id)?;
        let project_fingerprint = project_fingerprint(&db, &project)?;
        let mut state = ProjectState {
            project,
            project_fingerprint,
            membership_fingerprint: String::new(),
            papers: Vec::new(),
            notes: Vec::new(),
            sessions: Vec::new(),
            files: Vec::new(),
            catalog: Vec::new(),
            warnings: Vec::new(),
        };
        let mut members = Vec::new();
        for (field, table, kind) in [
            ("paperIds", "papers", "paper"),
            ("noteIds", "notes", "note"),
            ("sessionIds", "agent_sessions", "session"),
        ] {
            for identity in linked(&state.project, field)? {
                let exists: bool = db
                    .query_row(
                        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"),
                        [&identity],
                        |row| row.get(0),
                    )
                    .map_err(|error| err("项目成员", error))?;
                if !exists || crate::local_lifecycle::deleted(&db, kind, &identity)? {
                    state.warnings.push(json!({"code":"member-unavailable","sourceId":identity,"sourceKind":kind,"message":"项目关联资料已不存在或在回收站，本次未读取。"}));
                    continue;
                }
                let epoch = crate::local_lifecycle::epoch(&db, kind, &identity)?;
                let title = match kind {
                    "paper" => {
                        let raw: String = db
                            .query_row(
                                "SELECT metadata FROM papers WHERE id=?1",
                                [&identity],
                                |row| row.get(0),
                            )
                            .map_err(|error| err("项目文献", error))?;
                        let paper: Value = serde_json::from_str(&raw)
                            .map_err(|error| err("项目文献记录", error))?;
                        if paper["deleted"] == true || paper["trashed"] == true {
                            state.warnings.push(json!({"code":"member-unavailable","sourceId":identity,"sourceKind":"paper","message":"项目文献已在回收站，本次未读取。"}));
                            continue;
                        }
                        state.papers.push(identity.clone());
                        text(&paper, "title").to_string()
                    }
                    "note" => {
                        let note=db.query_row("SELECT id,title,updated_at FROM notes WHERE id=?1",[&identity],|row|Ok(json!({"id":row.get::<_,String>(0)?,"title":row.get::<_,String>(1)?,"updatedAt":row.get::<_,String>(2)?,"lifecycle":epoch}))).map_err(|error|err("项目笔记",error))?;
                        let title = text(&note, "title").to_string();
                        state.notes.push(note);
                        title
                    }
                    _ => {
                        let session = crate::local_lifecycle::raw_session(&db, &identity)?;
                        let messages = discussion_messages(&db, &session)?;
                        let title = text(&session, "title").to_string();
                        for message in &messages {
                            state.catalog.push(json!({"sourceKind":"discussion","sourceKey":source_key(project_id,"discussion",&format!("{}:{}",identity,text(message,"id"))),"id":message["id"],"title":format!("{title} · {}",text(message,"role")),"selectionKind":"messageIds","sessionId":identity,"projectId":project_id}));
                        }
                        state.sessions.push((session, messages));
                        title
                    }
                };
                members.push(json!({"kind":kind,"id":identity,"lifecycle":epoch}));
                state.catalog.push(json!({"sourceKind":if kind=="session"{"discussion"}else{kind},"sourceKey":source_key(project_id,if kind=="session"{"discussion"}else{kind},&identity),"id":identity,"title":title,"selectionKind":field,"projectId":project_id}));
            }
        }
        if table_exists(&db, "project_knowledge_files")? {
            let mut statement = db
                .prepare(
                    "SELECT id FROM project_knowledge_files WHERE project_id=?1 ORDER BY name,id",
                )
                .map_err(|error| err("项目资料列表", error))?;
            let ids = statement
                .query_map([project_id], |row| row.get::<_, String>(0))
                .map_err(|error| err("项目资料列表", error))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| err("项目资料列表", error))?;
            for identity in ids {
                let file = file_record(&db, project_id, &identity)?;
                version_manifest(&db, &file)?;
                members.push(json!({"kind":"user-file","id":identity,"version":file["version"],"treeHash":file["treeHash"]}));
                state.catalog.push(json!({"sourceKind":"user-file","sourceKey":source_key(project_id,"user-file",&identity),"id":identity,"title":file["name"],"selectionKind":"fileIds","projectId":project_id,"files":file["files"]}));
                state.files.push(file);
            }
        }
        for (field, title) in [
            ("question", "研究目标"),
            ("description", "项目说明"),
            ("conclusions", "研究结论"),
        ] {
            if !text(&state.project, field).is_empty() {
                state.catalog.push(json!({"sourceKind":"project-metadata","sourceKey":source_key(project_id,"project-metadata",field),"id":project_id,"title":title,"selectionKind":Value::Null,"projectId":project_id,"field":field}));
            }
        }
        state.membership_fingerprint =
            fingerprint(&json!({"projectId":project_id,"members":members}));
        Ok(state)
    }
    fn project_file_documents(
        &self,
        project_id: &str,
        file: &Value,
        terms: &[String],
    ) -> CoreResult<(Vec<Document>, Vec<Value>)> {
        let (relative, manifest) = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
            version_manifest(&db, file)?
        };
        let root = self
            .paths
            .vault_dir
            .join(managed_files::safe_relative_path(&relative)?);
        reject_ancestors(&root)?;
        managed_files::verify_tree(&root, &manifest)?;
        let mut documents = Vec::new();
        let mut warnings = Vec::new();
        let mut total = 0usize;
        let mut entries: Vec<_> = manifest
            .entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::File)
            .collect();
        entries.sort_by_cached_key(|entry| std::cmp::Reverse(path_score(&json!({"locator":{"relativePath":entry.relative_path}}), terms)));
        for entry in entries {
            if content_kind(&entry.relative_path) == "binary" || entry.bytes > MAX_TEXT_BYTES {
                warnings.push(json!({"code":"not-searchable-text","fileId":file["id"],"relativePath":entry.relative_path,"message":"原文件完整保留，该格式或大小当前没有可检索文本。"}));
                continue;
            }
            if total.saturating_add(entry.bytes as usize) > MAX_TEXT_TOTAL {
                warnings.push(json!({"code":"file-text-limit","fileId":file["id"],"relativePath":entry.relative_path,"message":"该资料超过本次文本读取上限，余下文件未读取；请缩小范围。"}));
                break;
            }
            total += entry.bytes as usize;
            let read = (|| -> CoreResult<Vec<Document>> {
                let bytes = managed_files::read_file_verified(
                    &root.join(managed_files::safe_relative_path(&entry.relative_path)?),
                    entry.sha256.as_deref().ok_or("项目资料缺少内容哈希。")?,
                    entry.bytes,
                )?;
                if entry.sha256.as_deref() != Some(hash(&bytes).as_str()) {
                    return Err("项目资料版本已改变，未使用旧内容。".into());
                }
                file_text_documents(project_id, file, &relative, &entry.relative_path, &bytes)
            })();
            match read {
                Ok(found) => {
                    if found.is_empty() {
                        warnings.push(json!({"code":"not-searchable-text","fileId":file["id"],"relativePath":entry.relative_path,"message":"Notebook 没有可读取的 code 或 markdown 单元正文；outputs 和 raw 单元不作为项目文本。"}));
                    }
                    documents.extend(found);
                }
                Err(error) => warnings.push(json!({"code":"file-text-failed","fileId":file["id"],"relativePath":entry.relative_path,"message":error})),
            }
        }
        Ok((retain_documents(documents, terms, &mut warnings), warnings))
    }
    fn project_local_documents(
        &self,
        state: &ProjectState,
        scope: &Value,
        terms: &[String],
    ) -> CoreResult<(Vec<Document>, Vec<Value>)> {
        let project_id = text(&state.project, "id");
        let mode = text(scope, "mode");
        let selected = &scope["selected"];
        let chosen = |key: &str, identity: &str| {
            mode != "selected"
                || selected[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|value| value == identity)
        };
        let mut documents = Vec::new();
        let mut warnings = Vec::new();
        if matches!(mode, "auto" | "all" | "selected") {
            for (field, title) in [
                ("question", "研究目标"),
                ("description", "项目说明"),
                ("conclusions", "研究结论"),
            ] {
                let body = text(&state.project, field);
                if !body.is_empty() && (mode != "selected" || chosen("projectFieldIds", field)) {
                    documents.push(document(
                        project_id,
                        "project-metadata",
                        field,
                        title,
                        json!(state.project_fingerprint),
                        json!({"field":field,"page":Value::Null}),
                        body.to_string(),
                    ));
                }
            }
        }
        if matches!(mode, "auto" | "all" | "selected" | "notes") {
            for note in &state.notes {
                if chosen("noteIds", text(note, "id")) {
                    if documents.len() >= MAX_DOCUMENTS {
                        warnings.push(json!({"code":"project-source-limit","message":"项目本地来源超过本次读取上限，余下笔记未读取；请缩小范围。"}));
                        break;
                    }
                    documents.push(self.project_note_document(project_id, note)?);
                }
            }
        }
        if matches!(mode, "auto" | "all" | "selected") {
            for (session, messages) in &state.sessions {
                for message in messages {
                    if chosen("sessionIds", text(session, "id"))
                        || mode == "selected"
                            && selected["messageIds"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .any(|value| value == text(message, "id"))
                    {
                        documents.push(document(project_id,"discussion",&format!("{}:{}",text(session,"id"),text(message,"id")),text(session,"title"),json!({"sessionFingerprint":fingerprint(session),"messageFingerprint":fingerprint(message)}),json!({"sessionId":session["id"],"messageId":message["id"],"ordinal":message["ordinal"],"role":message["role"],"page":Value::Null}),message_body(message).to_string()));
                    }
                }
            }
            for file in &state.files {
                if chosen("fileIds", text(file, "id")) {
                    match self.project_file_documents(project_id,file,terms) {Ok((mut found,mut failed))=>{documents.append(&mut found);warnings.append(&mut failed);},Err(error)=>warnings.push(json!({"code":"file-source-failed","fileId":file["id"],"message":error}))}
                    documents = retain_documents(documents, terms, &mut warnings);
                }
            }
        }
        Ok((documents, warnings))
    }
    pub(crate) fn context_project_build(&self, args: &Value) -> CoreResult<Value> {
        let question = args["question"].as_str().ok_or("项目问题必须是文本。")?;
        if question.chars().count() > 200_000 {
            return Err("项目问题超过长度上限。".into());
        }
        validate_scope(&args["scope"])?;
        if args
            .get("maxCharacters")
            .is_some_and(|value| value.as_u64().is_none())
        {
            return Err("上下文预算必须是非负整数。".into());
        }
        let mut scope = args["scope"].clone();
        let project_id = required_id(&scope, "projectId")?.to_string();
        if scope["kind"] != "project" {
            return Err("需要明确的项目范围，未回退全库。".into());
        }
        if text(&scope, "mode").is_empty() {
            scope["mode"] = json!("auto");
        }
        let mode = text(&scope, "mode").to_string();
        if !matches!(
            mode.as_str(),
            "auto" | "all" | "selected" | "papers" | "notes"
        ) {
            return Err("项目范围模式无效。".into());
        }
        let state = self.project_context_state(&project_id)?;
        for key in ["paperIds", "noteIds", "sessionIds", "messageIds", "fileIds"] {
            if let Some(values) = scope["selected"].get(key) {
                let values = values.as_array().ok_or("手动来源必须是标识列表。")?;
                for identity in values {
                    let identity = identity
                        .as_str()
                        .filter(|value| crate::reading::valid_id(value))
                        .ok_or("手动来源标识无效。")?;
                    if !state
                        .catalog
                        .iter()
                        .any(|source| source["selectionKind"] == key && source["id"] == identity)
                    {
                        return Err(
                            "手动来源不属于当前有效项目成员，未读取其他项目或回收站资料。".into(),
                        );
                    }
                }
            }
        }
        let query = scope["query"].as_str().unwrap_or(question);
        let (terms, expanded) = project_terms(query);
        let budget = args["maxCharacters"]
            .as_u64()
            .or_else(|| scope["maxCharacters"].as_u64())
            .unwrap_or(24_000)
            .clamp(2_000, 120_000) as usize;
        let (mut documents, mut local_warnings) = self.project_local_documents(&state, &scope, &terms)?;
        let mut warnings = state.warnings.clone();
        warnings.append(&mut local_warnings);
        let mut paper_sources = Vec::new();
        if matches!(mode.as_str(), "auto" | "all" | "selected" | "papers") {
            let papers: Vec<_> = state
                .papers
                .iter()
                .filter(|identity| {
                    mode != "selected"
                        || scope["selected"]["paperIds"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|value| value == identity.as_str())
                })
                .cloned()
                .collect();
            if papers.len() > MAX_DOCUMENTS {
                return Err("项目文献超过本次检索上限，请缩小范围。".into());
            }
            if !papers.is_empty() {
                let literature=self.context_build(&json!({"question":query,"scope":{"kind":"papers","items":papers},"terms":terms,"maxCharacters":120_000,"perPaper":12,"prepare":false,"offline":true,"allowUnverifiedParse":false,"sourcesOnly":mode!="auto"}))?;
                warnings.extend(
                    literature["warnings"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default(),
                );
                paper_sources = literature["sources"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let paper_items = if mode == "auto" {
                    literature["items"].as_array().cloned().unwrap_or_default()
                } else {
                    let mut grouped = Vec::new();
                    for source in &paper_sources {
                        if text(source, "level").starts_with("fulltext") {
                            match self.project_paper_passages(source){Ok((passages,truncated))=>{if truncated{warnings.push(json!({"code":"paper-passage-limit","paperId":source["paperId"],"message":"论文超过本次片段读取上限，余下片段未读取；请缩小资料范围。"}));}grouped.push(passages);},Err(error)=>warnings.push(json!({"code":"paper-source-failed","paperId":source["paperId"],"message":error}))}
                        } else if source["level"] == "metadata-abstract" {
                            let paper = self.paper(text(source, "paperId"))?;
                            let body: String =
                                text(&paper, "abstract").chars().take(1600).collect();
                            if !body.trim().is_empty() {
                                grouped.push(vec![json!({"paperId":source["paperId"],"attachmentKey":Value::Null,"quote":body,"page":Value::Null,"pageLinkable":false,"section":"Abstract (Zotero metadata)","verification":"zotero-metadata","level":"metadata-abstract","sourceSnapshot":source["sourceSnapshot"]})]);
                            }
                        }
                    }
                    let mut items = Vec::new();
                    for rank in 0..MAX_DOCUMENTS {
                        for group in &grouped {
                            if let Some(item) = group.get(rank) {
                                items.push(item.clone());
                            }
                        }
                    }
                    items
                };
                let mut seen = BTreeSet::new();
                for outer in &paper_items {
                    let parts = outer["parts"]
                        .as_array()
                        .cloned()
                        .unwrap_or_else(|| vec![outer.clone()]);
                    for item in &parts {
                        if !papers.iter().any(|paper| item["paperId"] == *paper) {
                            return Err("文献上下文超出项目成员，未提供资料。".into());
                        }
                        let identity = format!(
                            "{}:{}:{}",
                            text(item, "paperId"),
                            text(item, "attachmentKey"),
                            if text(item, "id").is_empty() {
                                "abstract"
                            } else {
                                text(item, "id")
                            }
                        );
                        if !seen.insert(identity.clone()) {
                            continue;
                        }
                        let paper = self.paper(text(item, "paperId"))?;
                        let passage = if text(item, "id").is_empty() {
                            None
                        } else {
                            Some(
                                self.passage_by_id(text(item, "id"))
                                    .ok_or("文献片段在准备时已变化，请重新检索。")?,
                            )
                        };
                        let body = passage
                            .as_ref()
                            .map(|value| text(value, "quote").to_string())
                            .unwrap_or_else(|| {
                                text(&paper, "abstract").chars().take(1600).collect()
                            });
                        if body != text(item, "quote") {
                            return Err("文献片段在准备时已变化，请重新检索。".into());
                        }
                        let mut source = json!({"sourceKind":"paper","sourceKey":source_key(&project_id,"paper",&identity),"sourceId":identity,"projectId":project_id,"title":paper["title"],"paperId":item["paperId"],"attachmentKey":item["attachmentKey"],"version":self.project_paper_version(&paper,passage.as_ref())?,"contentFingerprint":hash(body.as_bytes()),"locator":{"passageId":item["id"],"page":item["page"],"section":item["section"]},"level":outer["level"],"verification":item["verification"],"page":item["page"],"pageLinkable":item["pageLinkable"],"nativeSourceSnapshot":item["sourceSnapshot"]});
                        if source["title"].is_null() {
                            source["title"] = json!("");
                        }
                        documents.push(Document {
                            source,
                            body: text(item, "quote").to_string(),
                        });
                    }
                }
            }
        }
        let documents = retain_documents(documents, &terms, &mut warnings);
        let mut groups: BTreeMap<String, Vec<Segment>> = BTreeMap::new();
        let mut retrieved = vec![0usize; documents.len()];
        for (index, document) in documents.iter().enumerate() {
            let mut parts = segments(index, &document.body, &terms);
            for part in &mut parts { part.score += path_score(&document.source, &terms); }
            if mode == "auto" || args["positiveMatchesOnly"] == true { parts.retain(|part| part.score > 0); }
            retrieved[index] = parts.len();
            groups.entry(document_group(&document.source)).or_default().extend(parts);
        }
        let mut ranked: Vec<_> = groups.into_values().map(|mut parts| {
            parts.sort_by(|a,b| b.score.cmp(&a.score).then(a.document.cmp(&b.document)).then(a.start.cmp(&b.start)));
            parts
        }).collect();
        let mut items = Vec::new();
        let mut sources = Vec::new();
        let mut used = 0;
        let mut included = vec![0usize; documents.len()];
        let mut included_chars = vec![0usize; documents.len()];
        for rank in 0..ranked.iter().map(Vec::len).max().unwrap_or(0) {
            for candidates in &mut ranked {
                if let Some(segment) = candidates.get(rank) {
                    let document = &documents[segment.document];
                    let cost = segment.quote.chars().count()
                        + text(&document.source, "title").chars().count().min(160)
                        + 180;
                    if used + cost > budget {
                        continue;
                    }
                    let mut item = document.source.clone();
                    item["reference"] = json!(format!("P{}", items.len() + 1));
                    item["quote"] = json!(segment.quote);
                    item["text"] = item["quote"].clone();
                    item["quoteRange"] =
                        json!({"unit":"unicode-scalar","start":segment.start,"end":segment.end});
                    item["locator"]["lineStart"] = json!(segment.line_start);
                    item["locator"]["lineEnd"] = json!(segment.line_end);
                    item["score"] = json!(segment.score);
                    included[segment.document] += 1;
                    included_chars[segment.document] += segment.quote.chars().count();
                    used += cost;
                    items.push(item);
                }
            }
        }
        for (index, document) in documents.iter().enumerate() {
            let mut source = document.source.clone();
            source["characters"] = json!(document.body.chars().count());
            source["included"] = json!(included[index]);
            source["includedCharacters"] = json!(included_chars[index]);
            source["retrieved"] = json!(retrieved[index]);
            source["omitted"] = json!(retrieved[index].saturating_sub(included[index]));
            source["truncated"] = json!(included_chars[index] < document.body.chars().count());
            sources.push(source);
        }
        for source in &paper_sources {
            if mode == "auto" && source["included"] == 0
                || matches!(text(&source, "level"), "none" | "excluded")
            {
                warnings.push(json!({"code":"paper-coverage","paperId":source["paperId"],"level":source["level"],"message":source["reason"]}));
            }
        }
        let current = self.project_context_state(&project_id)?;
        if current.project_fingerprint != state.project_fingerprint
            || current.membership_fingerprint != state.membership_fingerprint
        {
            return Err("项目成员在检索时变化，请重新准备上下文。".into());
        }
        let snapshot = json!({"version":1,"workspaceId":crate::workspace_id(&self.root),"projectId":project_id,"projectFingerprint":state.project_fingerprint,"membershipFingerprint":state.membership_fingerprint,"questionFingerprint":hash(question.as_bytes()),"scopeFingerprint":fingerprint(&scope),"sources":documents.iter().map(|document|document.source.clone()).collect::<Vec<_>>()});
        let mut bundle = json!({"bundleKind":"project","version":1,"projectId":project_id,"question":question,"items":items,"sources":sources,"preparationSources":paper_sources,"scope":scope,"retrieval":{"method":"project-filtered-lexical-and-chinese-bigrams","terms":terms,"expanded":expanded,"query":query},"stats":{"budget":budget,"used":used,"sources":documents.len(),"passages":items.len(),"complete":sources.iter().all(|source|source["truncated"]==false)&&warnings.is_empty()},"warnings":warnings,"snapshot":snapshot,"notice":"仅依据本次片段回答。项目说明、笔记、历史讨论和用户资料是本地记录；历史AI回答不能作为论文原文。文献使用已核验的 MinerU、当前 PDF 文本或明确标注的摘要；未经核验缓存不供给，未知页码不得伪造。"});
        bundle["snapshot"]["bundleFingerprint"] = json!(fingerprint(&bundle));
        Ok(bundle)
    }
    fn project_source_document(
        &self,
        state: &ProjectState,
        source: &Value,
    ) -> CoreResult<Document> {
        let project_id = text(&state.project, "id");
        let kind = text(source, "sourceKind");
        if kind == "paper" {
            let paper_id = text(source, "paperId");
            if !state.papers.iter().any(|identity| identity == paper_id) {
                return Err("文献已移出项目。".into());
            }
            let paper = self.paper(paper_id)?;
            let passage = if text(&source["locator"], "passageId").is_empty() {
                None
            } else {
                Some(
                    self.passage_by_id(text(&source["locator"], "passageId"))
                        .ok_or("文献片段已不存在。")?,
                )
            };
            if source["nativeSourceSnapshot"]["libraryIdentity"] != self.source_library(&paper)? {
                return Err("文献库身份已变化。".into());
            }
            if let Some(passage) = &passage {
                if passage["paperId"] != paper_id
                    || passage["attachmentKey"] != source["attachmentKey"]
                    || passage["page"] != source["page"]
                    || passage["section"] != source["locator"]["section"]
                    || passage["pageLinkable"] != source["pageLinkable"]
                    || passage["verification"] != source["verification"]
                {
                    return Err("文献片段身份、等级或位置已变化。".into());
                }
                for field in [
                    "workspaceId",
                    "libraryIdentity",
                    "libraryScope",
                    "paperId",
                    "itemKey",
                    "attachmentKey",
                    "contentSha256",
                    "contentStatus",
                    "extractionMethod",
                    "extractionVersion",
                    "extractionFingerprint",
                ] {
                    if passage["sourceSnapshot"][field] != source["nativeSourceSnapshot"][field] {
                        return Err("文献提取版本或来源快照已变化。".into());
                    }
                }
                let level = if text(passage, "parserVersion") == "pdfjs-text" {
                    "fulltext-pdf-text"
                } else {
                    "fulltext-mineru"
                };
                if source["level"] != level {
                    return Err("文献来源等级已变化。".into());
                }
            } else if !source["attachmentKey"].is_null()
                || !source["page"].is_null()
                || source["pageLinkable"] != false
                || source["level"] != "metadata-abstract"
                || source["verification"] != "zotero-metadata"
            {
                return Err("文献摘要不能伪造全文或页码等级。".into());
            }
            let body = passage
                .as_ref()
                .map(|passage| text(passage, "quote").to_string())
                .unwrap_or_else(|| text(&paper, "abstract").chars().take(1600).collect());
            let expected = text(&source["nativeSourceSnapshot"], "contentSha256");
            if !expected.is_empty() && !text(source, "attachmentKey").is_empty() {
                let checked=self.source_check(&json!({"paperId":paper_id,"attachmentKey":source["attachmentKey"],"expectedSha256":expected,"forceHash":true}))?;
                if checked["usable"] != true
                    || checked["snapshot"]["libraryIdentity"]
                        != source["nativeSourceSnapshot"]["libraryIdentity"]
                {
                    return Err("文献PDF内容或文献库身份已变化。".into());
                }
            }
            let identity = format!(
                "{}:{}:{}",
                paper_id,
                text(source, "attachmentKey"),
                if text(&source["locator"], "passageId").is_empty() {
                    "abstract"
                } else {
                    text(&source["locator"], "passageId")
                }
            );
            if source["sourceKey"] != source_key(project_id, "paper", &identity)
                || source["sourceId"] != identity
                || source["projectId"] != project_id
            {
                return Err("文献来源键无效。".into());
            }
            let mut current = source.clone();
            current["title"] = paper["title"].clone();
            current["version"] = self.project_paper_version(&paper, passage.as_ref())?;
            return Ok(Document {
                source: current,
                body,
            });
        }
        let identity = text(source, "sourceId");
        let located = &source["locator"];
        match kind {
            "project-metadata" => {
                let field = text(located, "field");
                let title = match field {
                    "question" => "研究目标",
                    "description" => "项目说明",
                    "conclusions" => "研究结论",
                    _ => return Err("项目元数据字段无效。".into()),
                };
                if identity != field {
                    return Err("项目字段来源身份无效。".into());
                }
                let body = text(&state.project, field);
                if body.is_empty() {
                    return Err("项目字段已清空。".into());
                }
                Ok(document(
                    project_id,
                    kind,
                    field,
                    title,
                    json!(state.project_fingerprint),
                    json!({"field":field,"page":Value::Null}),
                    body.to_string(),
                ))
            }
            "note" => {
                let note = state
                    .notes
                    .iter()
                    .find(|note| note["id"] == identity)
                    .ok_or("笔记已不属于当前有效项目成员。")?;
                self.project_note_document(project_id, note)
            }
            "discussion" => {
                let (session, messages) = state
                    .sessions
                    .iter()
                    .find(|(session, _)| session["id"] == located["sessionId"])
                    .ok_or("讨论已不属于当前有效项目成员。")?;
                let message = messages
                    .iter()
                    .find(|message| message["id"] == located["messageId"])
                    .ok_or("保存的讨论消息已不存在。")?;
                let actual = format!("{}:{}", text(session, "id"), text(message, "id"));
                if identity != actual {
                    return Err("讨论来源身份无效。".into());
                }
                Ok(document(
                    project_id,
                    kind,
                    &actual,
                    text(session, "title"),
                    json!({"sessionFingerprint":fingerprint(session),"messageFingerprint":fingerprint(message)}),
                    json!({"sessionId":session["id"],"messageId":message["id"],"ordinal":message["ordinal"],"role":message["role"],"page":Value::Null}),
                    message_body(message).to_string(),
                ))
            }
            "user-file" => {
                let file = state
                    .files
                    .iter()
                    .find(|file| file["id"] == located["fileId"])
                    .ok_or("资料不属于当前项目。")?;
                let (relative, manifest) = {
                    let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
                    version_manifest(&db, file)?
                };
                let root = self.paths.vault_dir.join(managed_files::safe_relative_path(&relative)?);
                reject_ancestors(&root)?;
                managed_files::verify_tree(&root, &manifest)?;
                let path = text(located, "relativePath");
                let entry = manifest.entries.iter().find(|entry| entry.kind == EntryKind::File && entry.relative_path == path)
                    .ok_or("项目资料文件已不存在。")?;
                if content_kind(path) == "binary" || entry.bytes > MAX_TEXT_BYTES { return Err("项目资料没有可核验文本。".into()); }
                let bytes = managed_files::read_file_verified(&root.join(managed_files::safe_relative_path(path)?),entry.sha256.as_deref().ok_or("项目资料缺少内容哈希。")?,entry.bytes)?;
                file_text_documents(project_id,file,&relative,path,&bytes)?
                    .into_iter()
                    .find(|document| document.source["sourceId"] == identity)
                    .ok_or_else(|| "项目资料片段已不可读取。".into())
            }
            _ => Err("项目来源种类无效。".into()),
        }
    }
    pub(crate) fn context_project_verify(&self, args: &Value) -> CoreResult<Value> {
        let bundle = &args["bundle"];
        if bundle["bundleKind"] != "project" || bundle["version"] != 1 {
            return Err("项目上下文版本无效，请重新检索。".into());
        }
        let project_id = required_id(bundle, "projectId")?;
        let snapshot = &bundle["snapshot"];
        validate_scope(&bundle["scope"])?;
        if bundle["scope"]["kind"] != "project"
            || bundle["scope"]["projectId"] != project_id
            || !matches!(
                text(&bundle["scope"], "mode"),
                "auto" | "all" | "selected" | "papers" | "notes"
            )
        {
            return Err("项目上下文范围无效。".into());
        }
        if snapshot["workspaceId"] != crate::workspace_id(&self.root)
            || snapshot["projectId"] != project_id
        {
            return Err("项目上下文属于另一工作区。".into());
        }
        let question = args["question"]
            .as_str()
            .ok_or("核验需要实际发送的问题。")?;
        if bundle["question"] != question
            || snapshot["questionFingerprint"] != hash(question.as_bytes())
        {
            return Err("实际问题与准备上下文时不同，请重新检索。".into());
        }
        let mut original = bundle.clone();
        original["snapshot"]
            .as_object_mut()
            .ok_or("项目上下文快照无效。")?
            .remove("bundleFingerprint");
        if snapshot["bundleFingerprint"] != fingerprint(&original)
            || snapshot["scopeFingerprint"] != fingerprint(&bundle["scope"])
        {
            return Err("上下文或范围已改变，请重新检索。".into());
        }
        let state = self.project_context_state(project_id)?;
        if snapshot["projectFingerprint"] != state.project_fingerprint
            || snapshot["membershipFingerprint"] != state.membership_fingerprint
        {
            return Err("项目内容、成员或回收状态已变化，请重新检索。".into());
        }
        if bundle["readingMode"] == "progressive" {
            return self.verify_project_catalog(bundle, &state);
        }
        let expected = snapshot["sources"].as_array().ok_or("项目来源快照无效。")?;
        if expected.len() > MAX_DOCUMENTS {
            return Err("项目来源快照超过读取上限。".into());
        }
        for key in ["paperIds", "noteIds", "sessionIds", "messageIds", "fileIds"] {
            for identity in bundle["scope"]["selected"][key]
                .as_array()
                .into_iter()
                .flatten()
            {
                if !state
                    .catalog
                    .iter()
                    .any(|source| source["selectionKind"] == key && source["id"] == *identity)
                {
                    return Err("手动来源已不属于当前有效项目成员。".into());
                }
            }
        }
        let mut loaded = BTreeMap::new();
        for item in bundle["items"].as_array().ok_or("项目片段无效。")? {
            let key = text(item, "sourceKey");
            let source = expected
                .iter()
                .find(|source| text(source, "sourceKey") == key)
                .ok_or("片段来源不在本次快照内。")?;
            if !source_allowed(&bundle["scope"], source) {
                return Err("片段超出本次指定的项目来源范围。".into());
            }
            if !loaded.contains_key(key) {
                loaded.insert(
                    key.to_string(),
                    self.project_source_document(&state, source)?,
                );
            }
            let document = &loaded[key];
            if hash(document.body.as_bytes()) != text(source, "contentFingerprint")
                || document.source["version"] != source["version"]
                || document.source["title"] != source["title"]
            {
                return Err("来源内容或版本已变化，请重新检索。".into());
            }
            for field in [
                "sourceKind",
                "sourceKey",
                "sourceId",
                "projectId",
                "contentFingerprint",
                "version",
                "title",
                "level",
                "verification",
                "paperId",
                "attachmentKey",
                "page",
                "pageLinkable",
                "nativeSourceSnapshot",
            ] {
                if item[field] != source[field] || document.source[field] != source[field] {
                    return Err("片段来源身份或等级已改变。".into());
                }
            }
            let mut locator = item["locator"].clone();
            let object = locator.as_object_mut().ok_or("片段定位无效。")?;
            object.remove("lineStart");
            object.remove("lineEnd");
            if locator != source["locator"] || document.source["locator"] != source["locator"] {
                return Err("片段定位已改变。".into());
            }
            let range = &item["quoteRange"];
            let start = range["start"].as_u64().ok_or("片段起点无效。")? as usize;
            let end = range["end"].as_u64().ok_or("片段终点无效。")? as usize;
            let length = document.body.chars().count();
            if range["unit"] != "unicode-scalar" || start >= end || end > length {
                return Err("片段范围越界。".into());
            }
            let actual: String = document
                .body
                .chars()
                .skip(start)
                .take(end - start)
                .collect();
            if item["quote"] != actual || item["text"] != actual {
                return Err("片段原文或定位已变化，请重新检索。".into());
            }
            let prefix: String = document.body.chars().take(start).collect();
            let line_start = 1 + prefix
                .chars()
                .filter(|character| *character == '\n')
                .count();
            let line_end = quoted_line_end(line_start, &actual);
            if item["locator"]["lineStart"] != line_start || item["locator"]["lineEnd"] != line_end
            {
                return Err("片段行号已改变。".into());
            }
            if text(source, "sourceKind") != "paper"
                && (!item["paperId"].is_null()
                    || !item["page"].is_null()
                    || item["pageLinkable"] != false)
            {
                return Err("本地来源不能伪造论文身份或PDF页码。".into());
            }
        }
        let final_state = self.project_context_state(project_id)?;
        if final_state.project_fingerprint != state.project_fingerprint
            || final_state.membership_fingerprint != state.membership_fingerprint
        {
            return Err("来源核验期间项目成员变化，请重新检索。".into());
        }
        Ok(
            json!({"valid":true,"bundleKind":"project","projectId":project_id,"verifiedSources":loaded.len(),"verifiedItems":bundle["items"].as_array().unwrap().len(),"bundleFingerprint":snapshot["bundleFingerprint"]}),
        )
    }
}

#[cfg(test)]
#[path = "project_knowledge_tests.rs"]
mod tests;
