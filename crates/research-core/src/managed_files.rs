//! Complete immutable trees shared by user Skills and project source files.
use crate::{err, hash, id, CoreResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, fs, io::{Read, Write}, path::{Component, Path, PathBuf}};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EntryKind { File, Directory }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TreeEntry {
    pub relative_path: String,
    pub kind: EntryKind,
    pub bytes: u64,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TreeManifest {
    pub format_version: u32,
    pub tree_hash: String,
    pub entries: Vec<TreeEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ManagedTreeRef {
    pub domain: String,
    pub owner_id: String,
    pub version: String,
    pub relative_root: String,
    pub manifest: TreeManifest,
}

#[derive(Clone, Debug)]
pub(crate) struct TreeLimits {
    pub max_entries: usize,
    pub max_depth: usize,
    pub max_total_bytes: u64,
    pub max_file_bytes: u64,
}

pub(crate) fn safe_relative_path(value: &str) -> CoreResult<PathBuf> {
    if value == "." { return Ok(PathBuf::from(".")); }
    if value.is_empty() || value.contains('\\') || value.starts_with('/') || value.chars().any(char::is_control) {
        return Err("受管文件路径必须是包内相对路径。".into());
    }
    for part in value.split('/') {
        if part.is_empty() || matches!(part, "." | "..") || part.ends_with([' ', '.']) || part.contains([':', '<', '>', '"', '|', '?', '*']) {
            return Err(format!("文件路径含越界、流名称或不兼容字符：{value}"));
        }
        let stem = part.split('.').next().unwrap_or_default().to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit()) {
            return Err(format!("文件路径使用 Windows 保留名称：{value}"));
        }
    }
    Ok(PathBuf::from(value))
}

pub(crate) fn reject_reparse(path: &Path) -> CoreResult<()> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                #[cfg(windows)]
                let linked = {
                    use std::os::windows::fs::MetadataExt;
                    metadata.file_attributes() & 0x400 != 0
                };
                #[cfg(not(windows))]
                let linked = metadata.file_type().is_symlink();
                if linked { return Err(format!("受管目录包含链接或重解析点，原文件已保留：{}", ancestor.display())); }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(error) => return Err(err("受管路径检查", error)),
        }
    }
    Ok(())
}

pub(crate) fn file_hash(path: &Path) -> CoreResult<String> {
    let mut file = open_original_file(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = file.read(&mut buffer).map_err(|error| err("读取文件哈希", error))?;
        if count == 0 { break; }
        digest.update(&buffer[..count]);
    }
    reject_reparse(path)?;
    Ok(format!("{:x}", digest.finalize()))
}

fn resolved_path(path: &Path) -> CoreResult<PathBuf> {
    reject_reparse(path)?;
    let absolute = if path.is_absolute() { path.to_path_buf() } else {
        std::env::current_dir().map_err(|error| err("读取受管路径目录", error))?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {},
            Component::ParentDir => {
                if normalized.file_name().is_none() { return Err("受管路径超出根目录。".into()); }
                normalized.pop();
            },
            _ => normalized.push(component.as_os_str()),
        }
    }
    let mut existing = normalized;
    let mut missing = Vec::new();
    loop {
        match fs::canonicalize(&existing) {
            Ok(mut resolved) => {
                for part in missing.into_iter().rev() { resolved.push(part); }
                reject_reparse(&resolved)?;
                return Ok(resolved);
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(existing.file_name().ok_or("受管路径缺少可核验的根目录。")?.to_os_string());
                if !existing.pop() { return Err("受管路径缺少可核验的根目录。".into()); }
            },
            Err(error) => return Err(err("核验受管绝对路径", error)),
        }
    }
}

pub(crate) fn reject_overlapping_paths(source: &Path, target: &Path) -> CoreResult<()> {
    let source = resolved_path(source)?;
    let target = resolved_path(target)?;
    #[cfg(windows)]
    let components = |path: &Path| path.components().map(|part| part.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
    #[cfg(not(windows))]
    let components = |path: &Path| path.components().map(|part| part.as_os_str().to_os_string()).collect::<Vec<_>>();
    let source = components(&source);
    let target = components(&target);
    if source.starts_with(&target) || target.starts_with(&source) {
        return Err("来源目录与受管目标相同或相互包含，原文件未修改。".into());
    }
    Ok(())
}

fn open_original_file(path: &Path) -> CoreResult<fs::File> {
    reject_reparse(path)?;
    let mut options=fs::OpenOptions::new();options.read(true);
    #[cfg(windows)] {
        use std::os::windows::fs::OpenOptionsExt;
        // Open the final component itself so a late symlink cannot be followed.
        options.custom_flags(0x00200000);
    }
    let file=options.open(path).map_err(|error|err("打开原文件",error))?;
    let metadata=file.metadata().map_err(|error|err("核验原文件句柄",error))?;
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {return Err("原文件句柄指向重解析点，未复制或覆盖文件。".into());}
    }
    if !metadata.is_file(){return Err("原文件句柄不是普通文件。".into());}
    reject_reparse(path)?;
    Ok(file)
}

pub(crate) fn read_file_verified(path:&Path,expected_hash:&str,expected_bytes:u64)->CoreResult<Vec<u8>> {
    let mut file=open_original_file(path)?;
    if file.metadata().map_err(|error|err("核验读取文件大小",error))?.len()!=expected_bytes{return Err("文件大小在读取前已变化。".into());}
    let mut bytes=Vec::new();
    Read::by_ref(&mut file).take(expected_bytes.saturating_add(1)).read_to_end(&mut bytes).map_err(|error|err("读取完整原文件",error))?;
    reject_reparse(path)?;
    if bytes.len() as u64!=expected_bytes||hash(&bytes)!=expected_hash{return Err("完整原文件在读取时变化，未使用不一致内容。".into());}
    Ok(bytes)
}

fn relative_name(path: &Path) -> CoreResult<String> {
    let value = path.file_name().and_then(|name| name.to_str()).ok_or("文件名无法转换为 UTF-8。")?;
    safe_relative_path(value)?;
    Ok(value.into())
}

pub(crate) fn manifest_for_entries(mut entries: Vec<TreeEntry>) -> CoreResult<TreeManifest> {
    entries.sort_by(|first, second| first.relative_path.cmp(&second.relative_path));
    let mut names = BTreeSet::new();
    let mut directories = BTreeSet::new();
    for entry in &entries {
        safe_relative_path(&entry.relative_path)?;
        if !names.insert(entry.relative_path.to_lowercase()) { return Err("包内路径在 Windows 上重复，未覆盖任何文件。".into()); }
        match entry.kind {
            EntryKind::Directory => {
                if entry.bytes != 0 || entry.sha256.is_some() { return Err("目录清单含文件数据。".into()); }
                directories.insert(entry.relative_path.clone());
            }
            EntryKind::File => {
                if entry.relative_path == "." || !entry.sha256.as_ref().is_some_and(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())) {
                    return Err("文件清单的路径或 SHA256 无效。".into());
                }
            }
        }
    }
    if !directories.contains(".") { return Err("完整包清单缺少根目录。".into()); }
    for entry in &entries {
        if entry.relative_path == "." { continue; }
        let parent = entry.relative_path.rsplit_once('/').map(|(parent, _)| parent).unwrap_or(".");
        if !directories.contains(parent) { return Err(format!("完整包清单缺少父目录：{}", entry.relative_path)); }
    }
    let encoded = serde_json::to_vec(&entries).map_err(|error| err("完整包清单", error))?;
    Ok(TreeManifest { format_version: 1, tree_hash: hash(&encoded), entries })
}

impl TreeManifest {
    pub(crate) fn validate(&self) -> CoreResult<()> {
        if self.format_version != 1 { return Err("文件包格式较新或损坏，当前版本已保留。".into()); }
        let canonical = manifest_for_entries(self.entries.clone())?;
        if canonical != *self { return Err("完整包清单或目录哈希不一致，当前版本已保留。".into()); }
        Ok(())
    }

    fn limits(&self) -> CoreResult<TreeLimits> {
        self.validate()?;
        let total = self.entries.iter().try_fold(0u64, |total, entry| total.checked_add(entry.bytes).ok_or("文件包字节数溢出。"))?;
        Ok(TreeLimits { max_entries: self.entries.len(), max_depth: 64, max_total_bytes: total, max_file_bytes: self.entries.iter().map(|entry| entry.bytes).max().unwrap_or(0) })
    }
}

fn collect(root: &Path, relative: &str, depth: usize, limits: &TreeLimits, total: &mut u64, entries: &mut Vec<TreeEntry>) -> CoreResult<()> {
    if depth > limits.max_depth { return Err("文件包目录层级超过限制，未截断导入。".into()); }
    reject_reparse(root)?;
    let metadata = fs::symlink_metadata(root).map_err(|error| err("读取完整包", error))?;
    if metadata.is_dir() {
        entries.push(TreeEntry { relative_path: relative.into(), kind: EntryKind::Directory, bytes: 0, sha256: None });
        let mut children = fs::read_dir(root).map_err(|error| err("读取包目录", error))?.collect::<Result<Vec<_>, _>>().map_err(|error| err("读取包目录", error))?;
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let name = relative_name(&child.path())?;
            let next = if relative == "." { name } else { format!("{relative}/{name}") };
            collect(&child.path(), &next, depth + 1, limits, total, entries)?;
        }
    } else if metadata.is_file() {
        if metadata.len() > limits.max_file_bytes { return Err("文件超过包内单文件限制，未截断导入。".into()); }
        *total = total.checked_add(metadata.len()).ok_or("文件包字节数溢出。")?;
        if *total > limits.max_total_bytes { return Err("文件包超过总大小限制，未截断导入。".into()); }
        entries.push(TreeEntry { relative_path: relative.into(), kind: EntryKind::File, bytes: metadata.len(), sha256: Some(file_hash(root)?) });
    } else { return Err("文件包包含无法复制的特殊文件。".into()); }
    if entries.len() > limits.max_entries { return Err("文件包超过清单数量限制，未截断导入。".into()); }
    Ok(())
}

pub(crate) fn scan_tree(root: &Path, limits: &TreeLimits) -> CoreResult<TreeManifest> {
    reject_reparse(root)?;
    let mut entries = Vec::new();
    let mut total = 0;
    if fs::symlink_metadata(root).map_err(|error| err("读取包来源", error))?.is_file() {
        entries.push(TreeEntry { relative_path: ".".into(), kind: EntryKind::Directory, bytes: 0, sha256: None });
        collect(root, &relative_name(root)?, 1, limits, &mut total, &mut entries)?;
    } else { collect(root, ".", 0, limits, &mut total, &mut entries)?; }
    manifest_for_entries(entries)
}

pub(crate) fn verify_tree(root: &Path, manifest: &TreeManifest) -> CoreResult<()> {
    let actual = scan_tree(root, &manifest.limits()?)?;
    if actual != *manifest { return Err("文件包在读取后变化或缺失，当前版本已保留。".into()); }
    Ok(())
}

pub(crate) fn copy_file_verified(source: &Path, target: &Path, expected_hash: &str, expected_bytes: u64) -> CoreResult<()> {
    reject_reparse(source)?;
    reject_reparse(target)?;
    fs::create_dir_all(target.parent().ok_or("文件目标缺少父目录。")?).map_err(|error| err("创建受管父目录", error))?;
    let mut input = open_original_file(source)?;
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(target).map_err(|error| err("创建文件副本，未覆盖已有文件", error))?;
    let bytes = std::io::copy(&mut input, &mut output).map_err(|error| err("复制文件", error))?;
    output.sync_all().map_err(|error| err("同步文件副本", error))?;
    drop(output);
    if bytes != expected_bytes || file_hash(target)? != expected_hash { return Err("文件副本核验失败，原文件已保留。".into()); }
    Ok(())
}

pub(crate) fn write_file_verified(target: &Path, bytes: &[u8], expected_hash: &str) -> CoreResult<()> {
    reject_reparse(target)?;
    if hash(bytes) != expected_hash { return Err("写入文本与提案哈希不同。".into()); }
    fs::create_dir_all(target.parent().ok_or("文件目标缺少父目录。")?).map_err(|error| err("创建受管父目录", error))?;
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(target).map_err(|error| err("创建受管文件，未覆盖已有文件", error))?;
    output.write_all(bytes).map_err(|error| err("写入受管文件", error))?;
    output.sync_all().map_err(|error| err("同步受管文件", error))?;
    drop(output);
    if file_hash(target)? != expected_hash { return Err("写入文件回读核验失败。".into()); }
    Ok(())
}

pub(crate) fn copy_tree_verified(source: &Path, staging: &Path, manifest: &TreeManifest) -> CoreResult<()> {
    reject_overlapping_paths(source, staging)?;
    verify_tree(source, manifest)?;
    reject_reparse(staging)?;
    fs::create_dir_all(staging.parent().ok_or("文件包目标缺少父目录。")?).map_err(|error| err("创建包父目录", error))?;
    fs::create_dir(staging).map_err(|error| err("创建独立包副本，未覆盖已有目录", error))?;
    let single_file = source.is_file();
    for entry in &manifest.entries {
        let relative = safe_relative_path(&entry.relative_path)?;
        let target = staging.join(relative);
        match entry.kind {
            EntryKind::Directory if entry.relative_path != "." => fs::create_dir_all(&target).map_err(|error| err("复制完整目录", error))?,
            EntryKind::Directory => {},
            EntryKind::File => {
                let original = if single_file { source.to_path_buf() } else { source.join(safe_relative_path(&entry.relative_path)?) };
                copy_file_verified(&original, &target, entry.sha256.as_deref().ok_or("文件清单缺少哈希。")?, entry.bytes)?;
            }
        }
    }
    verify_tree(staging, manifest)?;
    verify_tree(source, manifest)?;
    Ok(())
}

pub(crate) fn publish_immutable(staging: &Path, destination: &Path, manifest: &TreeManifest) -> CoreResult<Value> {
    reject_overlapping_paths(staging, destination)?;
    verify_tree(staging, manifest)?;
    reject_reparse(destination)?;
    if destination.exists() {
        verify_tree(destination, manifest)?;
        // Staging is a new caller-owned copy. Remove only its verified entries after successful reuse.
        let staging = resolved_path(staging)?;
        verify_tree(&staging, manifest)?;
        for entry in manifest.entries.iter().rev() {
            if entry.relative_path == "." { continue; }
            let path = staging.join(safe_relative_path(&entry.relative_path)?);
            reject_reparse(&path)?;
            match entry.kind {
                EntryKind::File => fs::remove_file(&path).map_err(|error| err("清理本次已复用文件副本", error))?,
                EntryKind::Directory => fs::remove_dir(&path).map_err(|error| err("清理本次已复用空目录", error))?,
            }
        }
        reject_reparse(&staging)?;
        fs::remove_dir(&staging).map_err(|error| err("清理本次已复用包副本", error))?;
        return Ok(json!({"reused": true, "treeHash": manifest.tree_hash, "verified": true}));
    }
    fs::create_dir_all(destination.parent().ok_or("包目标缺少父目录。")?).map_err(|error| err("创建包版本父目录", error))?;
    fs::rename(staging, destination).map_err(|error| err("发布不可变包，未覆盖当前版本", error))?;
    verify_tree(destination, manifest)?;
    Ok(json!({"reused": false, "treeHash": manifest.tree_hash, "verified": true}))
}

fn unique_refs(refs: &[ManagedTreeRef]) -> CoreResult<Vec<ManagedTreeRef>> {
    let mut unique = BTreeMap::<String, ManagedTreeRef>::new();
    for item in refs {
        if !matches!(item.domain.as_str(), "skills" | "projects" | "journal-club" | "library") || item.owner_id.is_empty() || item.version.is_empty() { return Err("受管包来源身份无效。".into()); }
        safe_relative_path(&item.relative_root)?;
        if !item.relative_root.starts_with(&(item.domain.clone() + "/")) { return Err("受管包目录与领域身份不同。".into()); }
        item.manifest.validate()?;
        let key = item.relative_root.to_lowercase();
        if let Some(old) = unique.get(&key) {
            if old.relative_root != item.relative_root || old.manifest != item.manifest { return Err("受管包版本目录冲突，未覆盖原件。".into()); }
        } else { unique.insert(key, item.clone()); }
    }
    Ok(unique.into_values().collect())
}

pub(crate) fn includes_library_pdf(managed: &Value) -> bool {
    managed["trees"].as_array().is_some_and(|trees| trees.iter().any(|tree| tree["domain"] == "library"))
}

pub(crate) fn backup_trees(vault: &Path, directory: &Path, refs: &[ManagedTreeRef]) -> CoreResult<Value> {
    let unique = unique_refs(refs)?;
    for item in &unique { verify_tree(&vault.join(safe_relative_path(&item.relative_root)?), &item.manifest)?; }
    for item in &unique {
        copy_tree_verified(&vault.join(safe_relative_path(&item.relative_root)?), &directory.join("managed").join(safe_relative_path(&item.relative_root)?), &item.manifest)?;
    }
    Ok(json!({"formatVersion": 1, "trees": refs, "uniqueTreeCount": unique.len(), "verified": true}))
}

pub(crate) fn restore_trees_verified(vault: &Path, directory: &Path, refs: &[ManagedTreeRef], recorded: &Value) -> CoreResult<Value> {
    let unique = unique_refs(refs)?;
    if recorded.is_null() && refs.is_empty() { return Ok(json!({"formatVersion":1,"installed":0,"reused":0,"verified":true,"legacy":true})); }
    if recorded["formatVersion"] != 1 { return Err("备份受管文件清单较新或缺失，当前数据库未替换。".into()); }
    let source: Vec<ManagedTreeRef> = serde_json::from_value(recorded["trees"].clone()).map_err(|error| err("读取备份受管版本", error))?;
    if source != refs { return Err("备份文件清单与数据库保留版本不同，当前数据库未替换。".into()); }
    for item in &unique {
        let relative = safe_relative_path(&item.relative_root)?;
        verify_tree(&directory.join("managed").join(&relative), &item.manifest)?;
        let target = vault.join(relative);
        reject_reparse(&target)?;
        if target.exists() { verify_tree(&target, &item.manifest)?; }
    }
    let mut installed = 0;
    let mut reused = 0;
    for item in &unique {
        let relative = safe_relative_path(&item.relative_root)?;
        let target = vault.join(&relative);
        if target.exists() { verify_tree(&target, &item.manifest)?; reused += 1; continue; }
        let staging = vault.join(".managed-staging").join(id("restore-tree"));
        copy_tree_verified(&directory.join("managed").join(relative), &staging, &item.manifest)?;
        publish_immutable(&staging, &target, &item.manifest)?;
        installed += 1;
    }
    Ok(json!({"formatVersion":1,"installed":installed,"reused":reused,"verified":true}))
}
