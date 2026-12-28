//! Sources and shared registrations stay separate from immutable Workbench packages.
use super::*;
use std::io::{Cursor, Read};

const STATE_KEY: &str = "skillLifecycle";
const ARCHIVE_LIMIT: u64 = 256 * 1024 * 1024;

pub(super) struct PreparedSource {
    pub root: PathBuf,
    pub descriptor: Value,
}

fn state(db: &Connection) -> CoreResult<Value> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [STATE_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| err("Skill 生命周期读取", e))?;
    let value = raw
        .map(|raw| serde_json::from_str::<Value>(&raw).map_err(|e| err("Skill 生命周期格式", e)))
        .transpose()?
        .unwrap_or_else(|| json!({"version":1,"shared":{},"removed":{},"adapters":{}}));
    if value["version"] != 1
        || !value["shared"].is_object()
        || !value["removed"].is_object()
        || !value["adapters"].is_object()
    {
        return Err("Skill 生命周期格式不支持，原记录已保留。".into());
    }
    Ok(value)
}
fn save_state(db: &Connection, value: &Value) -> CoreResult<()> {
    db.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",params![STATE_KEY,value.to_string(),now()]).map_err(|e|err("Skill 生命周期保存",e))?;
    Ok(())
}
pub(super) fn shared_ids(db: &Connection) -> CoreResult<Vec<String>> {
    Ok(state(db)?["shared"]
        .as_object()
        .ok_or("共享登记无效。")?
        .keys()
        .cloned()
        .collect())
}
pub(super) fn is_removed(db: &Connection, skill_id: &str) -> CoreResult<bool> {
    Ok(!state(db)?["removed"][skill_id].is_null())
}
pub(super) fn execution_snapshot(db: &Connection, vault: &Path, args: &Value) -> CoreResult<Snapshot> {
    let skill_id = required_id(args, "id")?;
    let raw: Option<String> = db.query_row("SELECT value FROM settings WHERE key='skillDisabled'", [], |row| row.get(0))
        .optional().map_err(|e| err("Skill 启用状态读取", e))?;
    let disabled = raw.map(|raw| serde_json::from_str::<Value>(&raw).map_err(|e| err("Skill 启用状态格式", e)))
        .transpose()?.unwrap_or(Value::Null);
    if disabled[skill_id] == true { return Err("此 Skill 已停用，请先启用后运行。".into()); }
    if is_removed(db, skill_id)? { return Err("此 Skill 已移除登记。".into()); }
    let active = current(db, skill_id, None)?;
    if active.item["enabled"] == false { return Err("此 Skill 目录项已关闭，请先启用后运行。".into()); }
    if args.get("expectedRevision").is_some() || args.get("expectedTreeHash").is_some() { check_guard(&active, args)?; }
    active.verify(vault)?;
    Ok(active)
}
pub(super) fn shared_versions(db: &Connection, active: &Snapshot) -> CoreResult<Value> {
    let record = state(db)?["shared"][text(&active.item, "id")].clone();
    let mut items=record["history"].as_array().into_iter().flatten().map(|entry|json!({"revision":entry["item"]["revision"],"treeHash":entry["item"]["treeHash"],"createdAt":entry["item"]["createdAt"],"action":entry["item"]["action"],"current":false,"recoverable":false,"sourceReference":true})).collect::<Vec<_>>();
    items.push(json!({"revision":active.item["revision"],"treeHash":active.item["treeHash"],"createdAt":active.item["createdAt"],"action":active.item["action"],"current":true,"recoverable":false,"sourceReference":true}));
    Ok(json!({"items":items,"externalHistoryFilesRetained":false}))
}
pub(super) fn shared_snapshot(
    db: &Connection,
    skill_id: &str,
    revision: Option<i64>,
) -> CoreResult<Option<Snapshot>> {
    let record = state(db)?["shared"][skill_id].clone();
    if record.is_null() {
        return Ok(None);
    }
    let item = record["item"].clone();
    let manifest: TreeManifest = serde_json::from_value(record["manifest"].clone())
        .map_err(|e| err("共享 Skill 清单", e))?;
    manifest.validate()?;
    let root = PathBuf::from(text(&record, "sourceDir"));
    if !root.is_absolute()
        || item["version"] != 1
        || item["id"] != skill_id
        || item["origin"] != "shared"
        || item["treeHash"] != manifest.tree_hash
        || item["revision"]
            .as_i64()
            .filter(|value| *value > 0)
            .is_none()
    {
        return Err("共享 Skill 身份或路径不一致。".into());
    }
    if revision.is_some_and(|value| item["revision"] != value) {
        return Err(
            "共享来源的历史登记只保留清单，未保存外部历史文件；请选择当前登记或私有副本。".into(),
        );
    }
    Ok(Some(Snapshot {
        item,
        manifest,
        relative_root: None,
        files: BTreeMap::new(),
        external_root: Some(root),
    }))
}
pub(super) fn decorate(item: &mut Value) {
    if item.get("provenance").is_none() {
        item["provenance"] = json!({"sourceKind":item["origin"],"author":null,"license":null,"upstreamCommit":null,"upstreamRef":null,"importedAt":null,"contentHash":item["treeHash"],"localModified":null,"historicalMetadata":"unknown"});
    }
    if item.get("upstream").is_none() {
        item["upstream"] = Value::Null;
    }
    if item.get("adapter").is_none() {
        item["adapter"] = Value::Null;
    }
    item["storage"] = json!(if item["origin"] == "shared" {
        "external-reference"
    } else if item["origin"] == "builtin" {
        "builtin"
    } else {
        "workbench-private"
    });
}
pub(super) fn apply_adapter(db: &Connection, item: &mut Value) -> CoreResult<()> {
    let relation = state(db)?["adapters"][text(item, "id")].clone();
    if !relation.is_null() {
        item["adapter"] = relation;
    }
    Ok(())
}
pub(super) fn inherit_metadata(item: &mut Value, from: &Value, modified: bool) {
    for key in ["provenance", "upstream", "adapter"] {
        item[key] = from.get(key).cloned().unwrap_or(Value::Null);
    }
    if item["provenance"].is_object() {
        item["provenance"]["localModified"] =
            json!(modified || from["provenance"]["localModified"] == true);
    }
}

fn bounded_bytes(path: &Path, max: u64) -> CoreResult<Vec<u8>> {
    managed_files::reject_reparse(path)?;
    let metadata = fs::metadata(path).map_err(|e| err("Skill 来源文件", e))?;
    if !metadata.is_file() || metadata.len() > max {
        return Err("Skill 来源不是普通文件或超过大小限制。".into());
    }
    let mut out = Vec::new();
    fs::File::open(path)
        .map_err(|e| err("读取 Skill 来源", e))?
        .take(max + 1)
        .read_to_end(&mut out)
        .map_err(|e| err("读取 Skill 来源", e))?;
    if out.len() as u64 > max {
        return Err("Skill 来源读取超过限制。".into());
    }
    Ok(out)
}
fn extract_archive(bytes: &[u8], target: &Path) -> CoreResult<()> {
    managed_files::reject_reparse(target)?;
    fs::create_dir_all(target).map_err(|e| err("创建 Skill 来源预览", e))?;
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| "ZIP 格式无效或已损坏。")?;
    if zip.len() > limits().max_entries {
        return Err("ZIP 文件条目超过完整包限制。".into());
    }
    let mut paths = BTreeSet::new();
    let mut total = 0u64;
    for index in 0..zip.len() {
        let entry = zip
            .by_index(index)
            .map_err(|_| "ZIP 条目无法读取，未安装此包。")?;
        let name = entry.name().map_err(|_| "ZIP 文件名编码无效。")?;
        let raw = name.trim_end_matches('/');
        let relative = managed_files::safe_relative_path(raw)?;
        if raw == "." || !paths.insert(raw.to_lowercase()) {
            return Err("ZIP 包包含重复或大小写冲突路径。".into());
        }
        if raw.split('/').count() > limits().max_depth {
            return Err("ZIP 包目录层级超过限制。".into());
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000 | 0o040000))
        {
            return Err("ZIP 包包含符号链接或特殊文件，未解压。".into());
        }
        if entry.size() > limits().max_file_bytes {
            return Err("ZIP 单文件超过大小限制。".into());
        }
        total = total.checked_add(entry.size()).ok_or("ZIP 包大小溢出。")?;
        if total > limits().max_total_bytes {
            return Err("ZIP 解压总大小超过限制。".into());
        }
        let destination = target.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(destination).map_err(|e| err("创建 ZIP 目录", e))?;
            continue;
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|e| err("创建 ZIP 父目录", e))?;
        }
        let expected = entry.size();
        let mut data = Vec::new();
        entry
            .take(limits().max_file_bytes + 1)
            .read_to_end(&mut data)
            .map_err(|_| "ZIP 文件校验或解压失败。")?;
        if data.len() as u64 != expected {
            return Err("ZIP 实际文件大小与声明不同。".into());
        }
        fs::write(destination, data).map_err(|e| err("保存 ZIP 预览文件", e))?;
    }
    managed_files::scan_tree(target, &limits())?;
    Ok(())
}
fn package_root(root: &Path, subdirectory: &str) -> CoreResult<PathBuf> {
    let base = if root.join("SKILL.md").is_file() {
        root.to_path_buf()
    } else {
        let children = fs::read_dir(root)
            .map_err(|e| err("定位完整 Skill 包", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| err("定位完整 Skill 包", e))?;
        if children.len() == 1 && children[0].path().is_dir() {
            children[0].path()
        } else {
            root.to_path_buf()
        }
    };
    let target = if subdirectory.is_empty() {
        base
    } else {
        base.join(managed_files::safe_relative_path(subdirectory)?)
    };
    managed_files::reject_reparse(&target)?;
    if !target.is_dir() || !target.join("SKILL.md").is_file() {
        return Err("所选完整包或仓库子目录没有 SKILL.md；请选择具体 Skill 目录。".into());
    }
    Ok(target)
}
fn repository(value: &str) -> CoreResult<(&str, &str)> {
    let parts = value.trim().split('/').collect::<Vec<_>>();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || part.len() > 100
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
                || *part == "."
                || *part == ".."
        })
    {
        return Err("GitHub 来源需为 owner/repository，不包含凭据或任意下载地址。".into());
    }
    Ok((parts[0], parts[1]))
}
pub(super) fn prepare_source(core: &Core, args: &Value) -> CoreResult<Option<PreparedSource>> {
    if args["source"].is_null() {
        return Ok(None);
    }
    let source = &args["source"];
    let kind = text(source, "kind");
    let mode = source["mode"].as_str().unwrap_or("managed");
    if !matches!(mode, "managed" | "shared") {
        return Err("Skill 来源存储方式无效。".into());
    }
    if mode == "shared" && !matches!(kind, "directory" | "codex") {
        return Err("共享登记只接受显式选择的本地来源目录。".into());
    }
    if matches!(kind, "directory" | "codex") {
        let path = PathBuf::from(text(source, "path"));
        if !path.is_absolute() || !path.is_dir() {
            return Err("Skill 来源需为显式选择的完整绝对目录。".into());
        }
        managed_files::reject_reparse(&path)?;
        let root = fs::canonicalize(path).map_err(|e| err("确认共享来源", e))?;
        let mut descriptor = source.clone();
        descriptor["path"] = json!(root.to_string_lossy());
        descriptor["mode"] = json!(mode);
        return Ok(Some(PreparedSource { root, descriptor }));
    }
    let staging = core
        .paths
        .vault_dir
        .join(".skill-source-staging")
        .join(id("source"));
    let subdirectory = source["subdirectory"]
        .as_str()
        .or(source["skillPath"].as_str())
        .unwrap_or("");
    if !subdirectory.is_empty() {
        managed_files::safe_relative_path(subdirectory)?;
    }
    let mut descriptor = source.clone();
    descriptor["mode"] = json!("managed");
    descriptor["subdirectory"] = json!(subdirectory);
    let bytes = match kind {
        "zip" => {
            let path = PathBuf::from(text(source, "path"));
            if !path.is_absolute() {
                return Err("ZIP 来源需为绝对文件路径。".into());
            }
            let bytes = bounded_bytes(&path, ARCHIVE_LIMIT)?;
            descriptor["archiveHash"] = json!(hash(&bytes));
            bytes
        }
        "github" => {
            let (owner, repo) = repository(text(source, "repository"))?;
            let revision = source["revision"]
                .as_str()
                .filter(|value| !value.is_empty())
                .unwrap_or("HEAD");
            if revision.len() > 200 || revision.chars().any(|value| value.is_control()) {
                return Err("GitHub revision 无效。".into());
            }
            let mut commit_url = url::Url::parse(&format!(
                "https://api.github.com/repos/{owner}/{repo}/commits/"
            ))
            .map_err(|_| "GitHub URL 无效。")?;
            commit_url
                .path_segments_mut()
                .map_err(|_| "GitHub revision 无效。")?
                .pop_if_empty()
                .push(revision);
            let response = core
                .http
                .get(commit_url)
                .header("User-Agent", "Research-Workbench/0.4.5")
                .timeout(std::time::Duration::from_secs(30))
                .send()
                .map_err(|_| "GitHub 来源连接失败；当前 Skill 未变化。")?;
            if !response.status().is_success() {
                return Err(format!(
                    "GitHub Commit 检查失败（HTTP {}）；未安装候选。",
                    response.status().as_u16()
                ));
            }
            let mut raw = Vec::new();
            response
                .take(2 * 1024 * 1024 + 1)
                .read_to_end(&mut raw)
                .map_err(|_| "GitHub Commit 响应读取失败。")?;
            if raw.len() > 2 * 1024 * 1024 {
                return Err("GitHub Commit 响应超过限制。".into());
            }
            let commit: Value =
                serde_json::from_slice(&raw).map_err(|_| "GitHub Commit 响应无效。")?;
            let sha = text(&commit, "sha");
            if sha.len() != 40 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err("GitHub 未返回可绑定的完整 Commit。".into());
            }
            descriptor["resolvedCommit"] = json!(sha);
            descriptor["revision"] = json!(revision);
            let response = core
                .http
                .get(format!(
                    "https://codeload.github.com/{owner}/{repo}/zip/{sha}"
                ))
                .header("User-Agent", "Research-Workbench/0.4.5")
                .timeout(std::time::Duration::from_secs(60))
                .send()
                .map_err(|_| "GitHub 完整包下载失败；当前版本已保留。")?;
            if !response.status().is_success() {
                return Err(format!(
                    "GitHub 完整包下载失败（HTTP {}）。",
                    response.status().as_u16()
                ));
            }
            let mut bytes = Vec::new();
            response
                .take(ARCHIVE_LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "GitHub 完整包读取失败。")?;
            if bytes.len() as u64 > ARCHIVE_LIMIT {
                return Err("GitHub 完整包超过下载限制。".into());
            }
            descriptor["archiveHash"] = json!(hash(&bytes));
            bytes
        }
        _ => return Err("Skill 导入来源类型不支持。".into()),
    };
    extract_archive(&bytes, &staging)?;
    Ok(Some(PreparedSource {
        root: package_root(&staging, subdirectory)?,
        descriptor,
    }))
}
pub(super) fn validate_prepared_source(preview: &ImportPreview) -> CoreResult<()> {
    if preview.source["kind"] == "zip" {
        let bytes = bounded_bytes(&PathBuf::from(text(&preview.source, "path")), ARCHIVE_LIMIT)?;
        if preview.source["archiveHash"] != hash(&bytes) {
            return Err("原 ZIP 在预览后已变化，请重新导入预览。".into());
        }
    }
    if preview.source["kind"] == "github" {
        repository(text(&preview.source, "repository"))?;
        if text(&preview.source, "resolvedCommit").len() != 40 {
            return Err("GitHub 预览缺少已解析 Commit。".into());
        }
    }
    Ok(())
}
pub(super) fn provenance(
    prepared: Option<&PreparedSource>,
    source: &Path,
    meta: &Value,
    tree: &TreeManifest,
) -> CoreResult<Value> {
    let descriptor = prepared
        .map(|source| source.descriptor.clone())
        .unwrap_or_else(|| json!({"kind":"directory","path":source.to_string_lossy()}));
    let mut licenses = Vec::new();
    for entry in &tree.entries {
        if entry.kind == EntryKind::File
            && matches!(
                entry.relative_path.to_ascii_lowercase().as_str(),
                "license" | "license.md" | "license.txt" | "copying"
            )
        {
            licenses.push(json!({"path":entry.relative_path,"sha256":entry.sha256}));
        }
    }
    Ok(
        json!({"sourceKind":descriptor["kind"],"sourceUri":descriptor["repository"],"sourcePath":descriptor["path"],"subdirectory":descriptor["subdirectory"],"author":meta.get("author").or(meta.get("metadata").and_then(|value|value.get("author"))).cloned().unwrap_or(Value::Null),"license":meta["license"],"licenseFiles":licenses,"licenseStatus":if meta["license"].is_string(){"declared"}else if !licenses.is_empty(){"file-present"}else{"unknown"},"upstreamRef":descriptor["revision"],"upstreamCommit":descriptor["resolvedCommit"],"importedAt":now(),"contentHash":tree.tree_hash,"localModified":false,"adaptedFrom":null}),
    )
}
pub(super) const DEPENDENCY_FILES: [&str; 4] = ["package.json", "requirements.txt", "pyproject.toml", "Cargo.toml"];
pub(super) fn dependency_summary(manifests: Vec<Value>) -> Value {
    json!({"status":if manifests.is_empty(){"unknown"}else{"declared-files"},"manifests":manifests,"installed":false})
}
pub(super) fn dependencies(root: &Path) -> CoreResult<Value> {
    let mut manifests = Vec::new();
    for path in DEPENDENCY_FILES {
        if root.join(path).is_file() {
            let bytes = bounded_bytes(&root.join(path), TEXT_LIMIT as u64)?;
            manifests.push(json!({"path":path,"sha256":hash(&bytes),"content":String::from_utf8(bytes).ok(),"status":"not-installed"}));
        }
    }
    Ok(dependency_summary(manifests))
}
pub(super) fn permissions(tree: &TreeManifest, metadata: &Value) -> Value {
    json!({"scriptFiles":tree.entries.iter().filter(|entry|entry.kind==EntryKind::File&&(entry.relative_path.starts_with("scripts/")||[".ps1",".sh",".py",".js",".mjs",".cmd",".bat"].iter().any(|suffix|entry.relative_path.ends_with(suffix)))).map(|entry|entry.relative_path.clone()).collect::<Vec<_>>(),"declaredTools":metadata["allowed-tools"],"scriptsExecuted":false,"externalSourceWritable":false})
}

impl Core {
    pub(crate) fn skill_lifecycle_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "skills.import.confirm" if args["resolution"]["kind"] == "register-shared" => {
                self.skill_register_shared(args)
            }
            "skills.sources.codex.list" => self.skill_codex_sources(args),
            "skills.registration.remove.preview" => self.skill_remove_preview(args),
            "skills.registration.remove.confirm" => self.skill_remove_confirm(args),
            "skills.registration.restore" => self.skill_registration_restore(args),
            "skills.execution.check" => self.skill_execution_check(args),
            "skills.upstream.check" => self.skill_upstream_check(args),
            "skills.upstream.read" => self.skill_upstream_read(args),
            "skills.upstream.confirm" => self.skill_upstream_confirm(args),
            "skills.adapter.save" => self.skill_adapter_save(args),
            "skills.files.edit.preview" => self.skill_file_edit_preview(args),
            "skills.files.edit.confirm" => self.skill_file_edit_confirm(args),
            "skills.private.delete.preview" => self.skill_private_delete_preview(args),
            "skills.private.delete.confirm" => self.skill_private_delete_confirm(args),
            "skills.private.restore" => self.skill_private_restore(args),
            "skills.private.trash.list" => self.skill_private_trash_list(args),
            _ => return None,
        })
    }
    fn skill_register_shared(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        if args["confirmed"] != true {
            return Err("请审核共享包预览后确认登记。".into());
        }
        let preview: ImportPreview =
            serde_json::from_value(args["preview"].clone()).map_err(|e| err("共享包预览", e))?;
        if preview.workspace_id != workspace
            || preview.format_version != 1
            || args["previewFingerprint"] != fingerprint(&args["preview"])
            || preview.source["mode"] != "shared"
            || !matches!(text(&preview.source, "kind"), "directory" | "codex")
        {
            return Err("共享包预览身份、来源或指纹无效。".into());
        }
        let root = PathBuf::from(&preview.source_dir);
        if !root.is_absolute() {
            return Err("共享来源必须是绝对路径。".into());
        }
        managed_files::verify_tree(&root, &preview.manifest)?;
        let meta = metadata(&bounded_bytes(&root.join("SKILL.md"), TEXT_LIMIT as u64)?)?;
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("共享登记事务", e))?;
        if preview.target_guard
            != json!(duplicates(
                &tx,
                text(&meta, "name"),
                &preview.manifest.tree_hash
            )?)
        {
            return Err("共享包冲突对象已变化，请重新预览。".into());
        }
        let skill_id = id("shared-skill");
        let mut item = item_for(
            meta,
            &skill_id,
            "imported",
            None,
            1,
            &preview.manifest,
            "shared-register",
            None,
        )?;
        item["origin"] = json!("shared");
        item["provenance"] = preview.provenance;
        item["upstream"] = preview.source;
        item["adapter"] = Value::Null;
        decorate(&mut item);
        let mut value = state(&tx)?;
        value["shared"][&skill_id] = json!({"sourceDir":preview.source_dir,"manifest":preview.manifest,"item":item,"history":[]});
        save_state(&tx, &value)?;
        managed_files::verify_tree(&root, &preview.manifest)?;
        tx.commit().map_err(|e| err("共享登记提交", e))?;
        Ok(
            json!({"skill":item,"localSaved":true,"reused":false,"externalSourceModified":false,"filesCopied":false}),
        )
    }
    fn skill_codex_sources(&self, args: &Value) -> CoreResult<Value> {
        self.skill_workspace(args)?;
        let directories = args["sourceDirs"]
            .as_array()
            .ok_or("请选择需要检查的 Codex 来源目录。")?;
        if directories.len() > 20 {
            return Err("一次最多检查 20 个显式来源目录。".into());
        }
        let mut items = Vec::new();
        for directory in directories {
            let root = PathBuf::from(directory.as_str().ok_or("Codex 来源路径无效。")?);
            if !root.is_absolute() {
                return Err("Codex 来源需为绝对目录。".into());
            }
            managed_files::reject_reparse(&root)?;
            if root.join("SKILL.md").is_file() {
                let meta = metadata(&bounded_bytes(&root.join("SKILL.md"), TEXT_LIMIT as u64)?);
                items.push(json!({"path":root.to_string_lossy(),"sourceKind":"codex","selectable":meta.is_ok(),"status":if meta.is_ok(){"ready"}else{"invalid"},"metadata":meta.ok()}));
                continue;
            }
            if !root.is_dir() {
                items.push(json!({"path":root.to_string_lossy(),"selectable":false,"status":"source-missing"}));
                continue;
            }
            for entry in fs::read_dir(root).map_err(|e| err("检查 Codex 来源", e))? {
                let path = entry.map_err(|e| err("检查 Codex 来源", e))?.path();
                if path.join("SKILL.md").is_file() {
                    managed_files::reject_reparse(&path)?;
                    let meta = metadata(&bounded_bytes(&path.join("SKILL.md"), TEXT_LIMIT as u64)?);
                    items.push(json!({"path":path.to_string_lossy(),"sourceKind":"codex","selectable":meta.is_ok(),"status":if meta.is_ok(){"ready"}else{"invalid"},"metadata":meta.ok()}));
                }
            }
        }
        Ok(json!({"items":items,"copied":false,"externalSourceModified":false}))
    }
    fn skill_remove_preview(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let active = current(&db, required_id(args, "id")?, None)?;
        if args.get("expectedRevision").is_some() || args.get("expectedTreeHash").is_some() { check_guard(&active, args)?; }
        let preview = json!({"workspaceId":workspace,"id":active.item["id"],"expectedRevision":active.item["revision"],"expectedTreeHash":active.item["treeHash"],"action":"remove-registration","storage":if active.external_root.is_some(){"external-reference"}else{"workbench-private"},"filesDeleted":false,"externalSourceModified":false,"historyRetained":true});
        Ok(json!({"previewFingerprint":fingerprint(&preview),"preview":preview}))
    }
    fn skill_remove_confirm(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        let preview = &args["preview"];
        if args["confirmed"] != true
            || preview["workspaceId"] != workspace
            || preview["action"] != "remove-registration"
            || args["previewFingerprint"] != fingerprint(preview)
        {
            return Err("Skill 移除预览未审核或已变化。".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("Skill 移除事务", e))?;
        let skill_id = required_id(preview, "id")?;
        let active = current(&tx, skill_id, None)?;
        check_guard(&active, preview)?;
        let mut value = state(&tx)?;
        value["removed"][skill_id] = json!({"removedAt":now(),"revision":active.item["revision"],"treeHash":active.item["treeHash"]});
        save_state(&tx, &value)?;
        tx.commit().map_err(|e| err("Skill 移除提交", e))?;
        Ok(
            json!({"id":skill_id,"localSaved":true,"filesDeleted":false,"externalSourceModified":false,"historyRetained":true}),
        )
    }
    fn skill_registration_restore(&self, args: &Value) -> CoreResult<Value> {
        self.skill_workspace(args)?;
        if args["confirmed"] != true {
            return Err("请确认恢复 Skill 登记。".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("Skill 登记恢复事务", e))?;
        let skill_id = required_id(args, "id")?;
        let active = current(&tx, skill_id, None)?;
        active.verify(&self.paths.vault_dir)?;
        let mut value = state(&tx)?;
        value["removed"]
            .as_object_mut()
            .ok_or("Skill 移除记录无效。")?
            .remove(skill_id);
        save_state(&tx, &value)?;
        tx.commit().map_err(|e| err("Skill 登记恢复提交", e))?;
        Ok(json!({"skill":active.item,"localSaved":true}))
    }
    fn skill_execution_check(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        let skill_id = required_id(args, "id")?;
        let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let active = execution_snapshot(&db, &self.paths.vault_dir, args)?;
        Ok(
            json!({"workspaceId":workspace,"id":skill_id,"revision":active.item["revision"],"treeHash":active.manifest.tree_hash,"ready":true,"storage":if active.external_root.is_some(){"external-reference"}else{"workbench-private"}}),
        )
    }
    fn skill_adapter_save(&self, args: &Value) -> CoreResult<Value> {
        self.skill_workspace(args)?;
        if args["confirmed"] != true {
            return Err("请审核适配关系后保存。".into());
        }
        let skill_id = required_id(args, "id")?;
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("Skill 适配关系事务", e))?;
        let active = current(&tx, skill_id, None)?;
        check_guard(&active, args)?;
        let mut value = state(&tx)?;
        if args.get("expectedAdapter").is_some_and(|expected| expected != &value["adapters"][skill_id]) {
            return Err("Skill 适配关系已变化，请重新读取并审核。".into());
        }
        let adapter = &args["adapter"];
        let adapter_id = required_id(adapter, "skillId")?;
        if adapter_id == skill_id {
            return Err("适配层必须是独立 Skill，不能覆盖上游原件。".into());
        }
        let adapted = current(&tx, adapter_id, None)?;
        if adapter.get("expectedRevision").is_some_and(|expected| expected != &adapted.item["revision"])
            || adapter.get("expectedTreeHash").is_some_and(|expected| expected.as_str() != Some(adapted.manifest.tree_hash.as_str()))
        {
            return Err("适配候选版本或完整包已变化，请重新读取并审核。".into());
        }
        if adapted.external_root.is_some() || adapted.item["origin"] == "builtin" {
            return Err("适配层需为独立 Workbench 私有包。".into());
        }
        adapted.verify(&self.paths.vault_dir)?;
        let relation = json!({"skillId":adapter_id,"revision":adapted.item["revision"],"treeHash":adapted.manifest.tree_hash,"upstreamSkillId":skill_id,"upstreamRevision":active.item["revision"],"upstreamTreeHash":active.manifest.tree_hash,"note":adapter["note"],"savedAt":now()});
        value["adapters"][skill_id] = relation.clone();
        save_state(&tx, &value)?;
        tx.commit().map_err(|e| err("Skill 适配关系提交", e))?;
        Ok(json!({"adapter":relation,"localSaved":true,"upstreamFilesModified":false}))
    }
}

const TRASH_KEY: &str = "skillPrivateTrash";
fn trash(db: &Connection) -> CoreResult<Value> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [TRASH_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| err("私有 Skill 回收读取", e))?;
    let value = raw
        .map(|raw| serde_json::from_str::<Value>(&raw).map_err(|e| err("私有 Skill 回收格式", e)))
        .transpose()?
        .unwrap_or_else(|| json!({"version":1,"items":{}}));
    if value["version"] != 1 || !value["items"].is_object() {
        return Err("私有 Skill 回收格式不支持。".into());
    }
    Ok(value)
}
fn save_trash(db: &Connection, value: &Value) -> CoreResult<()> {
    db.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",params![TRASH_KEY,value.to_string(),now()]).map_err(|e|err("私有 Skill 回收保存",e))?;
    Ok(())
}
fn archive_record(db: &Connection, skill_id: &str, trash_id: &str) -> CoreResult<Value> {
    let package: (String, Option<String>, i64, String) = db
        .query_row(
            "SELECT origin,builtin_id,current_revision,data FROM skill_packages WHERE id=?1",
            [skill_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(|e| err("私有 Skill 登记归档", e))?;
    let mut statement=db.prepare("SELECT revision,tree_hash,relative_root,manifest,data,created_at,action,source_revision FROM skill_versions WHERE skill_id=?1 ORDER BY revision").map_err(|e|err("私有 Skill 版本归档",e))?;
    let versions=statement.query_map([skill_id],|row|Ok(json!({"revision":row.get::<_,i64>(0)?,"treeHash":row.get::<_,String>(1)?,"relativeRoot":row.get::<_,String>(2)?,"manifestRaw":row.get::<_,String>(3)?,"dataRaw":row.get::<_,String>(4)?,"createdAt":row.get::<_,String>(5)?,"action":row.get::<_,String>(6)?,"sourceRevision":row.get::<_,Option<i64>>(7)?}))).map_err(|e|err("私有 Skill 版本归档",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("私有 Skill 版本归档",e))?;
    Ok(
        json!({"trashId":trash_id,"skillId":skill_id,"archiveRoot":format!("skills/.trash/{trash_id}/{skill_id}"),"deletedAt":now(),"package":{"origin":package.0,"builtinId":package.1,"currentRevision":package.2,"dataRaw":package.3},"versions":versions}),
    )
}
fn owned_tree(vault: &Path, skill_id: &str, trees: &[ManagedTreeRef]) -> CoreResult<TreeManifest> {
    let mut allowed = BTreeSet::from([".".to_string(), "versions".to_string()]);
    for tree in trees {
        let relative = tree
            .relative_root
            .strip_prefix(&format!("skills/{skill_id}/"))
            .ok_or("私有 Skill 树超出所有权范围。")?;
        let mut directory = Some(relative);
        while let Some(path) = directory {
            allowed.insert(path.to_string());
            directory = path.rsplit_once('/').map(|(parent, _)| parent);
        }
        for entry in &tree.manifest.entries {
            allowed.insert(if entry.relative_path == "." {
                relative.to_string()
            } else {
                format!("{relative}/{}", entry.relative_path)
            });
        }
    }
    let manifest = managed_files::scan_tree(
        &vault.join("skills").join(skill_id),
        &TreeLimits {
            max_entries: 100_000,
            max_depth: 40,
            max_total_bytes: 1024 * 1024 * 1024,
            max_file_bytes: 64 * 1024 * 1024,
        },
    )?;
    if manifest
        .entries
        .iter()
        .any(|entry| !allowed.contains(&entry.relative_path))
    {
        return Err("私有 Skill 目录存在未登记文件，未移动或删除它们。".into());
    }
    Ok(manifest)
}
pub(super) fn trash_trees(db: &Connection) -> CoreResult<Vec<ManagedTreeRef>> {
    let mut trees = Vec::new();
    for (trash_id, record) in trash(db)?["items"]
        .as_object()
        .ok_or("私有 Skill 回收记录无效。")?
    {
        let skill_id = text(record, "skillId");
        managed_files::safe_relative_path(trash_id)?;
        managed_files::safe_relative_path(skill_id)?;
        if record["trashId"] != trash_id.as_str()
            || record["archiveRoot"] != format!("skills/.trash/{trash_id}/{skill_id}")
        {
            return Err("私有 Skill 回收目录身份不一致。".into());
        }
        let package = &record["package"];
        let registry: Value = serde_json::from_str(text(package, "dataRaw"))
            .map_err(|e| err("私有 Skill 回收登记", e))?;
        if registry["version"] != 1
            || registry["id"] != skill_id
            || registry["origin"] != package["origin"]
            || registry["builtinId"] != package["builtinId"]
            || registry["currentRevision"] != package["currentRevision"]
            || !matches!(text(package, "origin"), "imported" | "created")
        {
            return Err("私有 Skill 回收登记身份不一致。".into());
        }
        let owned: TreeManifest = serde_json::from_value(record["ownedTree"].clone())
            .map_err(|e| err("私有 Skill 回收完整清单", e))?;
        owned.validate()?;
        let mut revisions = BTreeSet::new();
        for saved in record["versions"]
            .as_array()
            .ok_or("私有 Skill 回收版本无效。")?
        {
            let manifest: TreeManifest = serde_json::from_str(text(saved, "manifestRaw"))
                .map_err(|e| err("私有 Skill 回收清单", e))?;
            manifest.validate()?;
            let item: Value = serde_json::from_str(text(saved, "dataRaw"))
                .map_err(|e| err("私有 Skill 回收元数据", e))?;
            if item["version"] != 1
                || item["id"] != skill_id
                || item["treeHash"] != manifest.tree_hash
                || saved["treeHash"] != manifest.tree_hash
                || item["revision"] != saved["revision"]
                || item["createdAt"] != saved["createdAt"]
                || item["action"] != saved["action"]
                || item["sourceRevision"] != saved["sourceRevision"]
                || item["origin"] != package["origin"]
                || !matches!(text(&item, "origin"), "imported" | "created")
                || saved["relativeRoot"]
                    != root_path(skill_id, &manifest, text(&item, "packageName"))?
            {
                return Err("私有 Skill 回收版本身份不一致。".into());
            }
            let revision = saved["revision"]
                .as_i64()
                .filter(|revision| *revision > 0)
                .ok_or("私有 Skill 回收版本号无效。")?;
            if !revisions.insert(revision) {
                return Err("私有 Skill 回收版本号重复。".into());
            }
            trees.push(ManagedTreeRef {
                domain: "skills".into(),
                owner_id: skill_id.into(),
                version: format!("trash-{trash_id}-{}", saved["revision"]),
                relative_root: format!(
                    "{}/versions/{}/{}",
                    text(record, "archiveRoot"),
                    manifest.tree_hash,
                    text(&item, "packageName")
                ),
                manifest,
            });
        }
        if !revisions.contains(
            &package["currentRevision"]
                .as_i64()
                .ok_or("私有 Skill 回收激活版本无效。")?,
        ) {
            return Err("私有 Skill 回收激活版本不存在。".into());
        }
    }
    Ok(trees)
}
impl Core {
    fn skill_private_trash_list(&self, args: &Value) -> CoreResult<Value> {
        self.skill_workspace(args)?;
        let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let value = trash(&db)?;
        trash_trees(&db)?;
        let mut items = Vec::new();
        for record in value["items"]
            .as_object()
            .ok_or("私有 Skill 回收记录无效。")?
            .values()
        {
            let saved = record["versions"]
                .as_array()
                .ok_or("私有 Skill 回收版本无效。")?
                .iter()
                .find(|saved| saved["revision"] == record["package"]["currentRevision"])
                .ok_or("私有 Skill 回收激活版本不存在。")?;
            let metadata: Value = serde_json::from_str(text(saved, "dataRaw"))
                .map_err(|e| err("回收 Skill 名称", e))?;
            let owned: TreeManifest = serde_json::from_value(record["ownedTree"].clone())
                .map_err(|e| err("回收 Skill 完整清单", e))?;
            let root = self
                .paths
                .vault_dir
                .join(managed_files::safe_relative_path(text(
                    record,
                    "archiveRoot",
                ))?);
            let checked = managed_files::verify_tree(&root, &owned);
            items.push(json!({"trashId":record["trashId"],"skillId":record["skillId"],"name":metadata["name"],"packageName":metadata["packageName"],"deletedAt":record["deletedAt"],"versions":record["versions"].as_array().map(Vec::len),"recoverable":checked.is_ok(),"status":if checked.is_ok(){"ready"}else if !root.is_dir(){"source-missing"}else{"invalid"},"error":checked.err()}));
        }
        Ok(json!({"items":items}))
    }
    fn skill_private_delete_preview(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let skill_id = required_id(args, "id")?;
        let active = current(&db, skill_id, None)?;
        check_guard(&active, args)?;
        active.verify(&self.paths.vault_dir)?;
        if !matches!(text(&active.item, "origin"), "imported" | "created")
            || active.external_root.is_some()
        {
            return Err("仅可删除 Workbench 私有包；共享源与内置基线不可删除。".into());
        }
        let trees = super::retained_trees(&db)?
            .into_iter()
            .filter(|tree| {
                tree.owner_id == skill_id
                    && tree
                        .relative_root
                        .starts_with(&format!("skills/{skill_id}/"))
            })
            .collect::<Vec<_>>();
        for tree in &trees {
            managed_files::verify_tree(
                &self.paths.vault_dir.join(&tree.relative_root),
                &tree.manifest,
            )?;
        }
        let owned = owned_tree(&self.paths.vault_dir, skill_id, &trees)?;
        let preview = json!({"version":1,"workspaceId":workspace,"id":skill_id,"expectedRevision":active.item["revision"],"expectedTreeHash":active.manifest.tree_hash,"action":"private-delete-to-trash","ownedRoots":trees.iter().map(|tree|tree.relative_root.clone()).collect::<Vec<_>>(),"trees":trees,"ownedTree":owned,"externalSourceModified":false,"recoverable":true});
        Ok(
            json!({"previewFingerprint":fingerprint(&preview),"ownedRoots":preview["ownedRoots"],"files":preview["trees"],"preview":preview}),
        )
    }
    fn skill_private_delete_confirm(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        let preview = &args["preview"];
        if args["confirmed"] != true
            || preview["version"] != 1
            || preview["workspaceId"] != workspace
            || preview["action"] != "private-delete-to-trash"
            || args["previewFingerprint"] != fingerprint(preview)
        {
            return Err("私有 Skill 删除尚未审核或预览已变化。".into());
        }
        let actual = self.skill_private_delete_preview(preview)?;
        if actual["preview"] != *preview {
            return Err("私有 Skill 全历史文件在预览后已变化。".into());
        }
        let skill_id = required_id(preview, "id")?;
        let trash_id = id("skill-trash");
        let source = self.paths.vault_dir.join("skills").join(skill_id);
        let target = self
            .paths
            .vault_dir
            .join("skills")
            .join(".trash")
            .join(&trash_id)
            .join(skill_id);
        managed_files::reject_reparse(&source)?;
        managed_files::reject_reparse(&target)?;
        fs::create_dir_all(target.parent().ok_or("回收目录无父路径。")?)
            .map_err(|e| err("创建 Skill 回收目录", e))?;
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("私有 Skill 删除事务", e))?;
        let active = current(&tx, skill_id, None)?;
        check_guard(&active, preview)?;
        active.verify(&self.paths.vault_dir)?;
        let owned: TreeManifest = serde_json::from_value(preview["ownedTree"].clone())
            .map_err(|e| err("私有 Skill 删除完整树", e))?;
        managed_files::verify_tree(&source, &owned)?;
        let mut record = archive_record(&tx, skill_id, &trash_id)?;
        record["ownedTree"] = json!(owned);
        fs::rename(&source, &target).map_err(|e| err("移动私有 Skill 至回收目录", e))?;
        let saved = (|| -> CoreResult<()> {
            managed_files::verify_tree(&target, &owned)?;
            let mut value = trash(&tx)?;
            value["items"][&trash_id] = record.clone();
            save_trash(&tx, &value)?;
            tx.execute("DELETE FROM skill_versions WHERE skill_id=?1", [skill_id])
                .map_err(|e| err("删除私有 Skill 激活版本", e))?;
            tx.execute("DELETE FROM skill_packages WHERE id=?1", [skill_id])
                .map_err(|e| err("删除私有 Skill 登记", e))?;
            tx.commit().map_err(|e| err("私有 Skill 删除提交", e))?;
            Ok(())
        })();
        if let Err(error) = saved {
            if let Err(rollback) = fs::rename(&target, &source) {
                return Err(format!(
                    "{error}；私有目录回滚失败：{rollback}；已保留回收目录。"
                ));
            }
            return Err(error);
        }
        Ok(
            json!({"id":skill_id,"trashId":trash_id,"localSaved":true,"privateFilesRemoved":true,"recoverable":true,"externalSourceModified":false}),
        )
    }
    fn skill_private_restore(&self, args: &Value) -> CoreResult<Value> {
        self.skill_workspace(args)?;
        if args["confirmed"] != true {
            return Err("请确认恢复回收的完整私有 Skill。".into());
        }
        let trash_id = required_id(args, "trashId")?;
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("私有 Skill 恢复事务", e))?;
        let mut value = trash(&tx)?;
        let record = value["items"][trash_id].clone();
        if record.is_null() {
            return Err("回收 Skill 不存在。".into());
        }
        let skill_id = required_id(&record, "skillId")?;
        let occupied: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM skill_packages WHERE id=?1)",
                [skill_id],
                |row| row.get(0),
            )
            .map_err(|e| err("私有 Skill 恢复身份", e))?;
        if occupied
            || shared_ids(&tx)?.iter().any(|id| id == skill_id)
            || builtin(skill_id)?.is_some()
        {
            return Err("恢复目标身份已被使用，未覆盖现有 Skill。".into());
        }
        for tree in trash_trees(&tx)?.into_iter().filter(|tree| {
            tree.relative_root
                .starts_with(&format!("skills/.trash/{trash_id}/"))
        }) {
            managed_files::verify_tree(
                &self.paths.vault_dir.join(&tree.relative_root),
                &tree.manifest,
            )?;
        }
        let source = self
            .paths
            .vault_dir
            .join(managed_files::safe_relative_path(text(
                &record,
                "archiveRoot",
            ))?);
        let target = self.paths.vault_dir.join("skills").join(skill_id);
        managed_files::reject_reparse(&source)?;
        managed_files::reject_reparse(&target)?;
        let owned: TreeManifest = serde_json::from_value(record["ownedTree"].clone())
            .map_err(|e| err("私有 Skill 回收完整树", e))?;
        managed_files::verify_tree(&source, &owned)?;
        if target.exists() {
            return Err("私有 Skill 恢复目录已存在，未覆盖文件。".into());
        }
        fs::create_dir_all(target.parent().ok_or("恢复目录无父路径。")?)
            .map_err(|e| err("创建 Skill 恢复目录", e))?;
        fs::rename(&source, &target).map_err(|e| err("恢复完整私有 Skill 目录", e))?;
        let saved = (|| -> CoreResult<Value> {
            let package = &record["package"];
            tx.execute("INSERT INTO skill_packages(id,origin,builtin_id,current_revision,data) VALUES(?1,?2,?3,?4,?5)",params![skill_id,text(package,"origin"),package["builtinId"].as_str(),package["currentRevision"].as_i64(),text(package,"dataRaw")]).map_err(|e|err("恢复私有 Skill 登记",e))?;
            for saved in record["versions"].as_array().ok_or("回收版本无效。")? {
                tx.execute("INSERT INTO skill_versions(skill_id,revision,tree_hash,relative_root,manifest,data,created_at,action,source_revision) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![skill_id,saved["revision"].as_i64(),text(saved,"treeHash"),text(saved,"relativeRoot"),text(saved,"manifestRaw"),text(saved,"dataRaw"),text(saved,"createdAt"),text(saved,"action"),saved["sourceRevision"].as_i64()]).map_err(|e|err("恢复私有 Skill 版本",e))?;
            }
            value["items"]
                .as_object_mut()
                .ok_or("私有 Skill 回收记录无效。")?
                .remove(trash_id);
            save_trash(&tx, &value)?;
            let active = current(&tx, skill_id, None)?;
            active.verify(&self.paths.vault_dir)?;
            tx.commit().map_err(|e| err("私有 Skill 恢复提交", e))?;
            Ok(active.item)
        })();
        match saved {
            Ok(item) => Ok(
                json!({"skill":item,"localSaved":true,"allVersionsRestored":true,"externalSourceModified":false}),
            ),
            Err(error) => {
                if let Err(rollback) = fs::rename(&target, &source) {
                    return Err(format!(
                        "{error}；恢复目录回滚失败：{rollback}；目录已保留。"
                    ));
                }
                Err(error)
            }
        }
    }
}

fn entry_signature(entry: Option<&TreeEntry>) -> Value {
    entry
        .map(|entry| json!({"kind":entry.kind,"bytes":entry.bytes,"sha256":entry.sha256}))
        .unwrap_or(Value::Null)
}
fn tree_diff(
    local: &TreeManifest,
    candidate: &TreeManifest,
    base: Option<&TreeManifest>,
) -> (Vec<Value>, Vec<Value>) {
    let paths = local
        .entries
        .iter()
        .chain(candidate.entries.iter())
        .chain(base.into_iter().flat_map(|base| base.entries.iter()))
        .map(|entry| entry.relative_path.clone())
        .filter(|path| path != ".")
        .collect::<BTreeSet<_>>();
    let mut diff = Vec::new();
    let mut conflicts = Vec::new();
    for path in paths {
        let local = entry_signature(
            local
                .entries
                .iter()
                .find(|entry| entry.relative_path == path),
        );
        let upstream = entry_signature(
            candidate
                .entries
                .iter()
                .find(|entry| entry.relative_path == path),
        );
        let original = entry_signature(base.and_then(|base| {
            base.entries
                .iter()
                .find(|entry| entry.relative_path == path)
        }));
        if local == upstream {
            continue;
        }
        let local_modified = base.map(|_| local != original).unwrap_or(true);
        let upstream_modified = base.map(|_| upstream != original).unwrap_or(true);
        let conflict = local_modified && upstream_modified;
        let item = json!({"path":path,"operation":if upstream.is_null(){"delete"}else{"write"},"before":local,"after":upstream,"change":if local.is_null(){"added"}else if upstream.is_null(){"removed"}else{"changed"},"local":local,"upstream":upstream,"base":original,"localModified":local_modified,"upstreamModified":upstream_modified,"conflict":conflict,"textStatus":"unread"});
        if conflict {
            conflicts.push(item.clone());
        }
        diff.push(item);
    }
    (diff, conflicts)
}
fn source_snapshot(preview: &ImportPreview) -> CoreResult<Snapshot> {
    validate_prepared_source(preview)?;
    let root = PathBuf::from(&preview.source_dir);
    managed_files::verify_tree(&root, &preview.manifest)?;
    let meta = metadata(&bounded_bytes(&root.join("SKILL.md"), TEXT_LIMIT as u64)?)?;
    let mut item = json!({"metadata":meta,"packageName":meta["name"],"provenance":preview.provenance,"upstream":preview.source});
    decorate(&mut item);
    Ok(Snapshot {
        item,
        manifest: preview.manifest.clone(),
        relative_root: None,
        files: BTreeMap::new(),
        external_root: Some(root),
    })
}
fn upstream_base(db: &Connection, active: &Snapshot) -> CoreResult<Option<Snapshot>> {
    if active.external_root.is_some() {
        return Ok(None);
    }
    let skill_id = text(&active.item, "id");
    let mut statement=db.prepare("SELECT revision FROM skill_versions WHERE skill_id=?1 AND revision<=?2 ORDER BY revision DESC").map_err(|e|err("Skill 上游基线",e))?;
    let revisions = statement
        .query_map(params![skill_id, active.item["revision"].as_i64()], |row| {
            row.get::<_, i64>(0)
        })
        .map_err(|e| err("Skill 上游基线", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err("Skill 上游基线", e))?;
    for revision in revisions {
        let snapshot = current(db, skill_id, Some(revision))?;
        if snapshot.item["provenance"]["localModified"] == false {
            return Ok(Some(snapshot));
        }
    }
    Ok(None)
}
fn merged_snapshot(
    vault: &Path,
    local: &Snapshot,
    candidate: &Snapshot,
    base: Option<&Snapshot>,
    keep_local: bool,
) -> CoreResult<Snapshot> {
    let mut selected = BTreeMap::<String, (&Snapshot, &TreeEntry)>::new();
    for entry in &candidate.manifest.entries {
        selected.insert(entry.relative_path.clone(), (candidate, entry));
    }
    if keep_local {
        let paths = local
            .manifest
            .entries
            .iter()
            .chain(
                base.into_iter()
                    .flat_map(|base| base.manifest.entries.iter()),
            )
            .map(|entry| entry.relative_path.clone())
            .collect::<BTreeSet<_>>();
        for path in paths {
            let local_entry = local
                .manifest
                .entries
                .iter()
                .find(|entry| entry.relative_path == path);
            let base_entry = base.and_then(|base| {
                base.manifest
                    .entries
                    .iter()
                    .find(|entry| entry.relative_path == path)
            });
            if base.is_none() || entry_signature(local_entry) != entry_signature(base_entry) {
                if let Some(entry) = local_entry {
                    selected.insert(path, (local, entry));
                } else {
                    selected.remove(&path);
                }
            }
        }
    }
    let mut entries = selected
        .values()
        .map(|(_, entry)| (*entry).clone())
        .collect::<Vec<_>>();
    let file_paths = entries
        .iter()
        .filter(|entry| entry.kind == EntryKind::File)
        .map(|entry| entry.relative_path.clone())
        .collect::<Vec<_>>();
    entries.retain(|entry| {
        entry.kind == EntryKind::File
            || entry.relative_path == "."
            || file_paths
                .iter()
                .any(|path| path.starts_with(&format!("{}/", entry.relative_path)))
            || candidate
                .manifest
                .entries
                .iter()
                .any(|original| original == entry)
    });
    let manifest = managed_files::manifest_for_entries(entries)?;
    let mut files = BTreeMap::new();
    for entry in &manifest.entries {
        if entry.kind == EntryKind::File {
            let (snapshot, _) = selected
                .get(&entry.relative_path)
                .ok_or("Skill 合并来源缺失。")?;
            files.insert(
                entry.relative_path.clone(),
                snapshot.bytes(vault, &entry.relative_path)?,
            );
        }
    }
    let meta = metadata(files.get("SKILL.md").ok_or("更新后的包缺少 SKILL.md。")?)?;
    let item = json!({"metadata":meta,"packageName":meta["name"]});
    let snapshot = Snapshot {
        item,
        manifest,
        relative_root: None,
        files,
        external_root: None,
    };
    snapshot.verify(vault)?;
    Ok(snapshot)
}
impl Core {
    fn skill_upstream_read(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        let update = &args["updatePreview"];
        let path = text(args, "path");
        managed_files::safe_relative_path(path)?;
        if update["version"] != 1
            || update["workspaceId"] != workspace
            || args["updateFingerprint"] != fingerprint(update)
        {
            return Err("上游文件读取不属于已冻结预览。".into());
        }
        let preview: ImportPreview = serde_json::from_value(update["candidatePreview"].clone())
            .map_err(|e| err("上游文件候选预览", e))?;
        if update["candidateFingerprint"] != fingerprint(&update["candidatePreview"]) {
            return Err("上游候选指纹已变化。".into());
        }
        let candidate = source_snapshot(&preview)?;
        let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let mut active = current(&db, required_id(update, "id")?, None)?;
        apply_adapter(&db, &mut active.item)?;
        check_guard(&active, update)?;
        if update["adapter"] != active.item["adapter"] {
            return Err("Skill 适配关系已变化，请重新预览更新。".into());
        }
        let base = upstream_base(&db, &active)?;
        let (diff, conflicts) = tree_diff(
            &active.manifest,
            &candidate.manifest,
            base.as_ref().map(|base| &base.manifest),
        );
        if update["diff"] != json!(diff) || update["conflicts"] != json!(conflicts) {
            return Err("上游差异清单已变化。".into());
        }
        let view = |snapshot: &Snapshot| -> CoreResult<Value> {
            let Some(entry) = snapshot
                .manifest
                .entries
                .iter()
                .find(|entry| entry.relative_path == path)
            else {
                return Ok(Value::Null);
            };
            match file_view(snapshot, &self.paths.vault_dir, entry, true) {
                Ok(value) => Ok(value),
                Err(error) if snapshot.external_root.is_some() => Ok(
                    json!({"path":path,"bytes":entry.bytes,"sha256":entry.sha256,"textStatus":"source-changed","error":error}),
                ),
                Err(error) => Err(error),
            }
        };
        let before = view(&active)?;
        let after = view(&candidate)?;
        let original = base.as_ref().map(view).transpose()?.unwrap_or(Value::Null);
        candidate.verify(&self.paths.vault_dir)?;
        Ok(
            json!({"workspaceId":workspace,"path":path,"file":after,"comparison":{"before":before,"after":after,"base":original},"readIdentity":{"id":active.item["id"],"revision":active.item["revision"],"treeHash":active.manifest.tree_hash,"candidateTreeHash":candidate.manifest.tree_hash,"updateFingerprint":args["updateFingerprint"]}}),
        )
    }
    fn skill_upstream_check(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        let (active, base) = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let mut active = current(&db, required_id(args, "id")?, None)?;
            apply_adapter(&db, &mut active.item)?;
            check_guard(&active, args)?;
            let base = upstream_base(&db, &active)?;
            (active, base)
        };
        let source = if args["source"].is_object() {
            args["source"].clone()
        } else {
            active.item["upstream"].clone()
        };
        if !source.is_object() {
            return Err("历史包未登记可核验上游；请显式选择来源，未知信息仍保留未知。".into());
        }
        let candidate =
            self.skill_import_preview(&json!({"workspaceId":workspace,"source":source}))?;
        let preview: ImportPreview = serde_json::from_value(candidate["preview"].clone())
            .map_err(|e| err("上游候选预览", e))?;
        let incoming = source_snapshot(&preview)?;
        let (diff, conflicts) = tree_diff(
            &active.manifest,
            &incoming.manifest,
            base.as_ref().map(|base| &base.manifest),
        );
        let update_preview = json!({"version":1,"workspaceId":workspace,"id":active.item["id"],"expectedRevision":active.item["revision"],"expectedTreeHash":active.item["treeHash"],"baseRevision":base.as_ref().map(|base|base.item["revision"].clone()),"candidatePreview":candidate["preview"],"candidateFingerprint":candidate["previewFingerprint"],"diff":diff,"conflicts":conflicts,"adapter":active.item["adapter"]});
        Ok(
            json!({"updateFingerprint":fingerprint(&update_preview),"updatePreview":update_preview,"diff":diff,"conflicts":conflicts,"candidate":candidate,"changed":active.manifest.tree_hash!=incoming.manifest.tree_hash,"currentVersionPreserved":true,"installed":false,"sharedSourceRestorable":false}),
        )
    }
    fn skill_upstream_confirm(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        let update = &args["updatePreview"];
        let resolution = text(args, "resolution");
        if args["confirmed"] != true
            || update["version"] != 1
            || update["workspaceId"] != workspace
            || args["updateFingerprint"] != fingerprint(update)
            || !matches!(resolution, "replace" | "keep-local" | "create-copy")
        {
            return Err("上游更新预览、审核或解决方式无效。".into());
        }
        let preview: ImportPreview = serde_json::from_value(update["candidatePreview"].clone())
            .map_err(|e| err("上游完整包预览", e))?;
        if update["candidateFingerprint"] != fingerprint(&update["candidatePreview"]) {
            return Err("上游候选指纹已变化。".into());
        }
        let candidate = source_snapshot(&preview)?;
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("上游审核更新事务", e))?;
        let skill_id = required_id(update, "id")?;
        let mut active = current(&tx, skill_id, None)?;
        apply_adapter(&tx, &mut active.item)?;
        check_guard(&active, update)?;
        if update["adapter"] != active.item["adapter"] {
            return Err("Skill 适配关系已变化，请重新预览更新。".into());
        }
        let base = upstream_base(&tx, &active)?;
        let (diff, conflicts) = tree_diff(
            &active.manifest,
            &candidate.manifest,
            base.as_ref().map(|base| &base.manifest),
        );
        if update["diff"] != json!(diff)
            || update["conflicts"] != json!(conflicts)
            || update["baseRevision"]
                != json!(base.as_ref().map(|base| base.item["revision"].clone()))
        {
            return Err("本地文件、上游基线或冲突已变化，请重新预览。".into());
        }
        if active.external_root.is_some() && resolution != "create-copy" {
            if resolution == "keep-local" {
                return Err(
                    "共享来源不能由 Workbench 合并或写入；可重新登记现状或复制为私有包。".into(),
                );
            }
            let meta = candidate.item["metadata"].clone();
            let mut item = item_for(
                meta,
                skill_id,
                "imported",
                None,
                active.item["revision"].as_i64().ok_or("共享版本无效。")? + 1,
                &candidate.manifest,
                "shared-rebind",
                None,
            )?;
            item["origin"] = json!("shared");
            item["provenance"] = preview.provenance;
            item["upstream"] = preview.source;
            item["adapter"] = active.item["adapter"].clone();
            decorate(&mut item);
            let mut value = state(&tx)?;
            let old = value["shared"][skill_id].clone();
            let mut history = old["history"].as_array().cloned().unwrap_or_default();
            history.push(json!({"item":old["item"],"manifest":old["manifest"],"sourceDir":old["sourceDir"],"recoverable":false}));
            value["shared"][skill_id] = json!({"item":item,"manifest":candidate.manifest,"sourceDir":preview.source_dir,"history":history});
            save_state(&tx, &value)?;
            candidate.verify(&self.paths.vault_dir)?;
            tx.commit().map_err(|e| err("共享来源重新登记", e))?;
            return Ok(
                json!({"skill":item,"localSaved":true,"externalSourceModified":false,"filesCopied":false}),
            );
        }
        if active.external_root.is_none() {
            active.verify(&self.paths.vault_dir)?;
        }
        let merged = merged_snapshot(
            &self.paths.vault_dir,
            &active,
            &candidate,
            base.as_ref(),
            resolution == "keep-local",
        )?;
        let target_id = if resolution == "create-copy" {
            id("skill")
        } else {
            skill_id.to_string()
        };
        if active.item["origin"] == "builtin" && resolution != "create-copy" {
            preserve_builtin(&tx, &self.paths.vault_dir, skill_id)?;
        }
        let (origin, builtin_id, revision) = if resolution == "create-copy" {
            ("imported", None, 1)
        } else {
            (
                text(&active.item, "origin"),
                active.item["builtinId"].as_str(),
                active.item["revision"].as_i64().ok_or("Skill 版本无效。")? + 1,
            )
        };
        let mut item = item_for_with_retained(
            merged.item["metadata"].clone(),
            &target_id,
            origin,
            builtin_id,
            revision,
            &merged.manifest,
            "upstream-update",
            active.item["revision"].as_i64(),
            Some(&active.item),
        )?;
        item["provenance"] = preview.provenance;
        item["provenance"]["localModified"] =
            json!(merged.manifest.tree_hash != candidate.manifest.tree_hash);
        item["upstream"] = preview.source;
        item["adapter"] = active.item["adapter"].clone();
        publish_snapshot(&self.paths.vault_dir, &merged, &target_id)?;
        register(&tx, &item, &merged.manifest)?;
        candidate.verify(&self.paths.vault_dir)?;
        tx.commit().map_err(|e| err("上游审核更新提交", e))?;
        Ok(
            json!({"skill":item,"localSaved":true,"previousVersionRetained":true,"externalSourceModified":false,"conflicts":conflicts,"resolution":resolution}),
        )
    }
    fn skill_file_edit_preview(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let skill_id = required_id(args, "id")?;
        let active = current(&db, skill_id, None)?;
        check_guard(&active, args)?;
        active.verify(&self.paths.vault_dir)?;
        if active.external_root.is_some() {
            return Err("共享包需先复制为 Workbench 私有包后编辑。".into());
        }
        let path = text(args, "path");
        managed_files::safe_relative_path(path)?;
        let mut read_files = Vec::new();
        for requested in ["SKILL.md", path].into_iter().collect::<BTreeSet<_>>() {
            if let Some(entry) = active
                .manifest
                .entries
                .iter()
                .find(|entry| entry.relative_path == requested && entry.kind == EntryKind::File)
            {
                let view = file_view(&active, &self.paths.vault_dir, entry, true)?;
                if view["textStatus"] != "complete" {
                    return Err("只支持完整可读的 UTF-8 文本文件。".into());
                }
                read_files.push(json!({"path":requested,"sha256":view["sha256"],"bytes":view["bytes"],"textStatus":"complete","text":view["text"]}));
            }
        }
        let target=self.skill_target_before(&db,&json!({"kind":"skill","mode":"update","id":skill_id,"expectedRevision":active.item["revision"],"expectedTreeHash":active.manifest.tree_hash,"readFiles":read_files}),&json!({"objectId":skill_id}))?;
        let proposal = json!({"kind":"skill","mode":"update","explanation":"用户审核完整文本编辑","after":{"files":[{"path":path,"operation":"write","expectedFileHash":args["expectedFileHash"],"content":args["content"]}]}});
        let result = self.skill_proposal_preview_in_transaction(&db, &target, &proposal)?;
        let edit_preview =
            json!({"version":1,"workspaceId":workspace,"target":target,"proposal":proposal});
        Ok(
            json!({"editFingerprint":fingerprint(&edit_preview),"editPreview":edit_preview,"changes":result["changes"],"validation":result["validation"],"manifest":result["manifest"]}),
        )
    }
    fn skill_file_edit_confirm(&self, args: &Value) -> CoreResult<Value> {
        let workspace = self.skill_workspace(args)?;
        let preview = &args["editPreview"];
        if args["confirmed"] != true
            || preview["version"] != 1
            || preview["workspaceId"] != workspace
            || args["editFingerprint"] != fingerprint(preview)
        {
            return Err("完整文本编辑尚未审核或预览已变化。".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("文本编辑事务", e))?;
        let item = self.skill_proposal_apply_in_transaction(
            &tx,
            &preview["target"],
            &preview["proposal"],
        )?;
        tx.commit().map_err(|e| err("文本编辑提交", e))?;
        Ok(json!({"skill":item,"localSaved":true,"previousVersionRetained":true}))
    }
}
