//! Real figure candidates and immutable assets for journal-club runs.
use crate::managed_files::{self, EntryKind, ManagedTreeRef, TreeEntry, TreeManifest};
use crate::{err, hash, id, now, text, Core, CoreResult};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{GenericImageView, ImageFormat, ImageReader, Limits};
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

#[cfg(test)]
#[path = "journal_club_figure_tests.rs"]
mod tests;

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS journal_club_assets(id TEXT PRIMARY KEY,run_id TEXT NOT NULL REFERENCES journal_club_runs(id),relative_root TEXT NOT NULL,tree_hash TEXT NOT NULL,manifest TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS journal_club_assets_run ON journal_club_assets(run_id,id);
"#;
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_PIXELS: u64 = 32_000_000;
const MAX_DIMENSION: u32 = 16_384;
const MAX_CANDIDATES: usize = 3_000;
const MAX_CAPTURE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ImageInfo {
    mime: &'static str,
    width: u32,
    height: u32,
}
struct CandidateSource {
    candidate: Value,
    image_path: Option<PathBuf>,
}

fn required_id<'a>(args: &'a Value, key: &str) -> CoreResult<&'a str> {
    let value = text(args, key);
    if !crate::reading::valid_id(value) {
        return Err(format!("组会图片：{key} 标识无效。"));
    }
    Ok(value)
}
fn workspace(core: &Core, args: &Value) -> CoreResult<()> {
    if text(args, "workspaceId") != crate::workspaces::workspace_id(&core.paths.root) {
        return Err("工作区已变化，原组会图片未覆盖。".into());
    }
    Ok(())
}
fn exists(db: &Connection, table: &str) -> CoreResult<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |r| r.get(0),
    )
    .map_err(|e| err("组会图片结构检查", e))
}
pub(crate) fn schema_complete(db: &Connection) -> CoreResult<bool> {
    for column in [
        "id",
        "run_id",
        "relative_root",
        "tree_hash",
        "manifest",
        "data",
        "created_at",
    ] {
        if !crate::has_column(db, "journal_club_assets", column)? {
            return Ok(false);
        }
    }
    let actual = db
        .prepare("SELECT name FROM pragma_index_info('journal_club_assets_run') ORDER BY seqno")
        .map_err(|e| err("组会图片索引", e))?
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| err("组会图片索引", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err("组会图片索引", e))?;
    Ok(actual == ["run_id", "id"])
}
fn asset_record(db: &Connection, asset_id: &str) -> CoreResult<Option<(Value, ManagedTreeRef)>> {
    let row = db.query_row("SELECT run_id,relative_root,tree_hash,manifest,data FROM journal_club_assets WHERE id=?1", [asset_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?))).optional().map_err(|e| err("组会图片记录读取", e))?;
    let Some((run_id, relative_root, tree_hash, raw_manifest, raw)) = row else {
        return Ok(None);
    };
    let data: Value = serde_json::from_str(&raw).map_err(|e| err("组会图片记录损坏", e))?;
    let manifest: TreeManifest =
        serde_json::from_str(&raw_manifest).map_err(|e| err("组会图片清单损坏", e))?;
    manifest.validate()?;
    crate::journal_club::load_run(db, &run_id)?;
    let sha = text(&data, "sha256");
    if data["formatVersion"] != 1
        || text(&data, "id") != asset_id
        || text(&data, "runId") != run_id
        || !crate::reading::valid_id(&run_id)
        || !crate::sources::valid_sha256(sha)
        || tree_hash != manifest.tree_hash
        || relative_root != format!("journal-club/{run_id}/assets/{sha}/content")
        || asset_id != format!("asset-{}", hash(format!("{run_id}\n{sha}").as_bytes()))
    {
        return Err("组会图片身份或版本目录不一致，原记录保留。".into());
    }
    let expected_name = match text(&data, "mime") {
        "image/png" => "image.png",
        "image/jpeg" => "image.jpg",
        _ => return Err("组会图片类型无效，原记录保留。".into()),
    };
    let image_entry = manifest
        .entries
        .iter()
        .find(|e| e.relative_path == expected_name && e.kind == EntryKind::File)
        .ok_or("组会图片清单缺少原图。")?;
    if manifest.entries.len() != 2
        || image_entry.sha256.as_deref() != Some(sha)
        || data["bytes"].as_u64() != Some(image_entry.bytes)
        || image_entry.bytes > MAX_IMAGE_BYTES
        || data["width"].as_u64().unwrap_or(0) == 0
        || data["height"].as_u64().unwrap_or(0) == 0
    {
        return Err("组会图片清单与原图事实不同，原记录保留。".into());
    }
    pixel_limits(
        data["width"].as_u64().unwrap_or(0),
        data["height"].as_u64().unwrap_or(0),
    )?;
    Ok(Some((
        data,
        ManagedTreeRef {
            domain: "journal-club".into(),
            owner_id: run_id,
            version: asset_id.into(),
            relative_root,
            manifest,
        },
    )))
}
pub(crate) fn retained_trees(db: &Connection) -> CoreResult<Vec<ManagedTreeRef>> {
    if !exists(db, "journal_club_assets")? {
        return Ok(Vec::new());
    }
    if !schema_complete(db)? {
        return Err("组会图片结构不完整，未省略历史图片。".into());
    }
    let ids = db
        .prepare("SELECT id FROM journal_club_assets ORDER BY run_id,id")
        .map_err(|e| err("组会图片保留清单", e))?
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| err("组会图片保留清单", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err("组会图片保留清单", e))?;
    ids.iter()
        .map(|id| {
            asset_record(db, id)?
                .map(|(_, tree)| tree)
                .ok_or_else(|| "组会图片在核对时消失。".into())
        })
        .collect()
}
pub(crate) fn validate_records(db: &Connection) -> CoreResult<()> {
    retained_trees(db).map(|_| ())
}
fn pixel_limits(width: u64, height: u64) -> CoreResult<()> {
    if width == 0
        || height == 0
        || width > u64::from(MAX_DIMENSION)
        || height > u64::from(MAX_DIMENSION)
        || width
            .checked_mul(height)
            .is_none_or(|pixels| pixels > MAX_PIXELS)
    {
        return Err("图片尺寸或像素数超过读取限制。".into());
    }
    Ok(())
}
fn decode_image(bytes: &[u8]) -> CoreResult<ImageInfo> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err("图片为空或超过 20MB。".into());
    }
    let format = image::guess_format(bytes).map_err(|_| "文件不是可识别的图片。")?;
    let mime = match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        _ => return Err("当前只读取 PNG 和 JPEG 图片。".into()),
    };
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|e| err("图片尺寸读取失败", e))?;
    pixel_limits(u64::from(width), u64::from(height))?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| reader.decode()))
        .map_err(|_| "图片解码失败，原文件未修改。")?
        .map_err(|e| err("图片损坏或无法完整解码", e))?;
    if decoded.dimensions() != (width, height) {
        return Err("图片实际尺寸与文件头不一致。".into());
    }
    Ok(ImageInfo {
        mime,
        width,
        height,
    })
}
fn caption_text(value: &Value) -> String {
    let pieces: Vec<&str> = if let Some(text) = value.as_str() {
        vec![text]
    } else {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    };
    pieces.join("\n").trim().to_string()
}
fn figure_number(caption: &str, table: bool) -> Option<String> {
    let plain = Regex::new(r"<[^>]*>").ok()?.replace_all(caption, "");
    let pattern = if table {
        r"(?i)^\s*(Table)\s+([0-9]+[a-z]?)\b"
    } else {
        r"(?i)^\s*(Fig(?:ure)?\.?)\s*([0-9]+[a-z]?)\b"
    };
    let captures = Regex::new(pattern).ok()?.captures(&plain)?;
    Some(format!(
        "{} {}",
        if table { "Table" } else { "Figure" },
        &captures[2]
    ))
}
fn read_original_bytes(path: &Path) -> CoreResult<Vec<u8>> {
    managed_files::reject_reparse(path)?;
    let metadata = fs::metadata(path).map_err(|_| "解析图片文件不存在或无法读取。")?;
    if !metadata.is_file() || metadata.len() > MAX_IMAGE_BYTES {
        return Err("解析图片不是普通文件或超过 20MB。".into());
    }
    let sha = managed_files::file_hash(path)?;
    managed_files::read_file_verified(path, &sha, metadata.len())
}
fn read_original_image(path: &Path) -> CoreResult<(Vec<u8>, ImageInfo)> {
    let bytes = read_original_bytes(path)?;
    let info = decode_image(&bytes)?;
    Ok((bytes, info))
}
fn sources_for_loaded(
    loaded: &crate::mineru::Loaded,
    title: &str,
) -> CoreResult<Vec<CandidateSource>> {
    let Some(blocks) = loaded.content.as_array() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut section = String::new();
    for (ordinal, block) in blocks.iter().enumerate() {
        let block_type = text(block, "type");
        if block_type == "title" || block["text_level"].as_i64().is_some_and(|level| level > 0) {
            let heading = caption_text(&block["text"]);
            section = loaded
                .sections
                .iter()
                .find(|item| text(item, "heading") == heading)
                .map(|item| text(item, "sectionId").to_string())
                .unwrap_or_default();
        }
        if !matches!(block_type, "image" | "chart" | "table") {
            continue;
        }
        if out.len() >= MAX_CANDIDATES {
            return Err("图片候选数量超过 3000，未截断为完整候选清单。".into());
        }
        let table = block_type == "table";
        let caption_key = if table {
            "table_caption"
        } else if block_type == "chart" && !block["chart_caption"].is_null() {
            "chart_caption"
        } else {
            "image_caption"
        };
        let caption = caption_text(&block[caption_key]);
        let image_path = if text(block, "img_path").is_empty() {
            None
        } else {
            managed_files::safe_relative_path(text(block, "img_path"))
                .ok()
                .filter(|p| p != Path::new("."))
                .map(|p| loaded.dir.join(p))
        };
        let image = image_path.as_ref().map(|path| read_original_bytes(path));
        let (image_sha, info, reason) = match image {
            Some(Ok(bytes)) => match decode_image(&bytes) {
                Ok(info) => (json!(hash(&bytes)), Some(info), Value::Null),
                Err(message) => (json!(hash(&bytes)), None, json!(message)),
            },
            Some(Err(message)) => (Value::Null, None, json!(message)),
            None => (
                Value::Null,
                None,
                json!(if text(block, "img_path").is_empty() {
                    "解析结果未提供图片文件。"
                } else {
                    "解析图片路径越界或无效，未读取。"
                }),
            ),
        };
        let paper = text(&loaded.resolution, "paperId");
        let key = text(&loaded.resolution, "attachmentKey");
        let candidate_id = format!(
            "figure-{}",
            hash(
                format!(
                    "{paper}\n{key}\n{}\n{ordinal}\n{block_type}\n{}\n{}",
                    loaded.fingerprint,
                    text(block, "img_path"),
                    image_sha.as_str().unwrap_or("")
                )
                .as_bytes()
            )
        );
        let verified = loaded.resolution["contentVerification"] == "sha256-verified";
        let candidate = json!({"id":candidate_id,"paperId":paper,"attachmentKey":key,"paperTitle":title,"kind":if table{"table"}else{"figure"},"figureNumber":figure_number(&caption,table),"caption":caption,"sourceOrdinal":ordinal,"sourceBlockId":format!("mineru:{}:block-{ordinal}",loaded.fingerprint),"sourceFingerprint":loaded.fingerprint,"sourceSha256":if verified{loaded.resolution["sourceContentSha256"].clone()}else{Value::Null},"sourceVerification":if verified{"sha256-verified"}else{"unverified"},"parserPage":block["page_idx"].as_u64().and_then(|page|page.checked_add(1)),"page":null,"pageVerification":"unverified","imageSha256":image_sha,"imageVerification":if info.is_some(){"decoded"}else{"unavailable"},"originKind":"mineru","availability":if info.is_some(){"available"}else{"metadata-only"},"unavailableReason":reason,"assetRef":null,"recommendationBasis":"caption-and-text","sectionIds":if section.is_empty(){Vec::<String>::new()}else{vec![section.clone()]}});
        out.push(CandidateSource {
            candidate,
            image_path,
        });
    }
    Ok(out)
}
fn run_record(core: &Core, db: &Connection, run_id: &str) -> CoreResult<Value> {
    let run = crate::journal_club::load_run(db, run_id)?;
    if run["workspaceId"] != crate::workspaces::workspace_id(&core.root) {
        return Err("组会记录属于另一工作区。".into());
    }
    Ok(run)
}
impl Core {
    pub(crate) fn journal_club_figure_candidates(&self, papers: &Value) -> CoreResult<Value> {
        let papers = papers.as_array().ok_or("组会文献列表必须为数组。")?;
        let mut candidates = Vec::new();
        let mut issues = Vec::new();
        for paper in papers {
            let paper_id = required_id(paper, "paperId")?;
            let attachment_key = text(paper, "attachmentKey");
            if paper["metadataOnly"] == true || !crate::reading::valid_id(attachment_key) {
                issues.push(json!({"paperId":paper_id,"attachmentKey":paper["attachmentKey"],"stage":"figures","message":"本次仅摘要读取或未选择明确的 PDF 附件，未载入图片候选。"}));
                continue;
            }
            let item = self.paper(paper_id)?;
            match self.mineru_load_within(paper_id,attachment_key,crate::zotero::LISTING_REUSE) {
                Ok(loaded) => {
                    for source in sources_for_loaded(&loaded,text(&item,"title"))? { candidates.push(source.candidate); }
                    issues.extend(loaded.issues.iter().map(|issue| json!({"paperId":paper_id,"attachmentKey":loaded.resolution["attachmentKey"],"issue":issue})));
                },
                Err(message) => issues.push(json!({"paperId":paper_id,"attachmentKey":paper["attachmentKey"],"stage":"figures","message":message})),
            }
            if candidates.len() > MAX_CANDIDATES {
                return Err("本次多文献图片候选超过 3000，未截断为完整清单。".into());
            }
        }
        Ok(json!({"candidates":candidates,"issues":issues}))
    }
    fn prepare_image(
        &self,
        run_id: &str,
        bytes: &[u8],
        info: &ImageInfo,
    ) -> CoreResult<(Value, ManagedTreeRef)> {
        let sha = hash(bytes);
        let asset_id = format!("asset-{}", hash(format!("{run_id}\n{sha}").as_bytes()));
        {
            let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
            if let Some((data, tree)) = asset_record(&db, &asset_id)? {
                if text(&data, "sha256") != sha
                    || data["width"] != info.width
                    || data["height"] != info.height
                    || text(&data, "mime") != info.mime
                {
                    return Err("已有组会图片事实不同，未覆盖历史资产。".into());
                }
                managed_files::verify_tree(
                    &self.paths.vault_dir.join(&tree.relative_root),
                    &tree.manifest,
                )?;
                return Ok((data, tree));
            }
        }
        let filename = if info.mime == "image/png" {
            "image.png"
        } else {
            "image.jpg"
        };
        let manifest = managed_files::manifest_for_entries(vec![
            TreeEntry {
                relative_path: ".".into(),
                kind: EntryKind::Directory,
                bytes: 0,
                sha256: None,
            },
            TreeEntry {
                relative_path: filename.into(),
                kind: EntryKind::File,
                bytes: bytes.len() as u64,
                sha256: Some(sha.clone()),
            },
        ])?;
        let relative_root = format!("journal-club/{run_id}/assets/{sha}/content");
        let staging = self
            .paths
            .vault_dir
            .join(".managed-staging")
            .join(id("journal-club-image"));
        managed_files::reject_reparse(&staging)?;
        fs::create_dir_all(&staging).map_err(|e| err("创建组会图片暂存目录", e))?;
        managed_files::write_file_verified(&staging.join(filename), bytes, &sha)?;
        managed_files::publish_immutable(
            &staging,
            &self.paths.vault_dir.join(&relative_root),
            &manifest,
        )?;
        let data = json!({"formatVersion":1,"id":asset_id,"runId":run_id,"mime":info.mime,"sha256":sha,"bytes":bytes.len(),"width":info.width,"height":info.height});
        Ok((
            data,
            ManagedTreeRef {
                domain: "journal-club".into(),
                owner_id: run_id.into(),
                version: asset_id,
                relative_root,
                manifest,
            },
        ))
    }
    fn register_image(
        &self,
        db: &Connection,
        data: &Value,
        tree: &ManagedTreeRef,
    ) -> CoreResult<Value> {
        let asset_id = text(data, "id");
        db.execute("INSERT OR IGNORE INTO journal_club_assets(id,run_id,relative_root,tree_hash,manifest,data,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",params![asset_id,tree.owner_id,tree.relative_root,tree.manifest.tree_hash,serde_json::to_string(&tree.manifest).map_err(|e|err("组会图片清单保存",e))?,data.to_string(),now()]).map_err(|e|err("组会图片记录保存",e))?;
        let (saved, tree) = asset_record(&db, &asset_id)?.ok_or("组会图片记录未完成保存。")?;
        if saved != *data {
            return Err("组会图片保存结果与实际字节不同。".into());
        }
        managed_files::verify_tree(
            &self.paths.vault_dir.join(tree.relative_root),
            &tree.manifest,
        )?;
        Ok(saved)
    }
    pub(crate) fn journal_club_capture_figures(
        &self,
        run_id: &str,
        figures: &Value,
    ) -> CoreResult<Value> {
        if !crate::reading::valid_id(run_id) {
            return Err("组会批次标识无效。".into());
        }
        let figures = figures.as_array().ok_or("组会候选必须为数组。")?;
        if figures.len() > MAX_CANDIDATES {
            return Err("组会图片候选超过限制。".into());
        }
        {
            let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
            run_record(self, &db, run_id)?;
        }
        let mut loaded = BTreeMap::new();
        for figure in figures {
            let key = (
                required_id(figure, "paperId")?.to_string(),
                required_id(figure, "attachmentKey")?.to_string(),
            );
            if loaded.contains_key(&key) {
                continue;
            }
            let source = self.mineru_load(&key.0, &key.1)?;
            let item = self.paper(&key.0)?;
            loaded.insert(key, sources_for_loaded(&source, text(&item, "title"))?);
        }
        let mut sources = Vec::new();
        let mut total = 0u64;
        for figure in figures {
            let key = (
                text(figure, "paperId").to_string(),
                text(figure, "attachmentKey").to_string(),
            );
            let source = loaded
                .get(&key)
                .and_then(|rows| {
                    rows.iter()
                        .find(|source| source.candidate["id"] == figure["id"])
                })
                .ok_or("图片或解析来源在准备后变化，请重新查看资料；原候选保留。")?;
            let mut expected = figure.clone();
            expected
                .as_object_mut()
                .ok_or("候选不是对象。")?
                .insert("assetRef".into(), Value::Null);
            if source.candidate != expected {
                return Err("图片候选事实在准备后变化，未使用不一致来源。".into());
            }
            if source.candidate["availability"] == "available" {
                let (bytes, info) =
                    read_original_image(source.image_path.as_deref().ok_or("可用图片缺少文件。")?)?;
                if source.candidate["imageSha256"] != hash(&bytes) {
                    return Err("图片字节在准备后变化，未捕获为原图。".into());
                }
                total = total
                    .checked_add(bytes.len() as u64)
                    .ok_or("组会图片总量溢出。")?;
                if total > MAX_CAPTURE_BYTES {
                    return Err("本次图片总量超过 512MB，未截断保存。".into());
                }
                sources.push((source.candidate.clone(), Some((bytes, info))));
            } else {
                sources.push((source.candidate.clone(), None));
            }
        }
        let mut candidates = Vec::new();
        for (mut candidate, image) in sources {
            if let Some((bytes, info)) = image {
                let (data, tree) = self.prepare_image(run_id, &bytes, &info)?;
                let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
                candidate["assetRef"] = self.register_image(&db, &data, &tree)?;
            }
            candidates.push(candidate);
        }
        Ok(json!({"candidates":candidates,"issues":[]}))
    }
    fn figure_preview(&self, args: &Value) -> CoreResult<Value> {
        let paper = required_id(args, "paperId")?;
        let key = required_id(args, "attachmentKey")?;
        let loaded = self.mineru_load(paper, key)?;
        if text(args, "sourceFingerprint") != loaded.fingerprint {
            return Err("图片解析来源已变化，请重新查看候选。".into());
        }
        let item = self.paper(paper)?;
        let sources = sources_for_loaded(&loaded, text(&item, "title"))?;
        let source = sources
            .iter()
            .find(|source| source.candidate["id"] == args["candidateId"])
            .ok_or("图片候选不存在或字节已变化。")?;
        if source.candidate["availability"] != "available" {
            return Err(text(&source.candidate, "unavailableReason").to_string());
        }
        let (bytes, info) =
            read_original_image(source.image_path.as_deref().ok_or("候选未提供图片文件。")?)?;
        if source.candidate["imageSha256"] != hash(&bytes) {
            return Err("图片字节在读取时变化。".into());
        }
        Ok(
            json!({"base64":STANDARD.encode(&bytes),"mime":info.mime,"sha256":hash(&bytes),"bytes":bytes.len(),"width":info.width,"height":info.height}),
        )
    }
    fn asset_read(&self, args: &Value) -> CoreResult<Value> {
        let run_id = required_id(args, "runId")?;
        let asset_id = required_id(args, "assetId")?;
        let (data, tree) = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
            run_record(self, &db, run_id)?;
            asset_record(&db, asset_id)?.ok_or("未找到已保存的组会图片。")?
        };
        if data["runId"] != run_id {
            return Err("图片不属于当前组会批次。".into());
        }
        let filename = if data["mime"] == "image/png" {
            "image.png"
        } else {
            "image.jpg"
        };
        let bytes = managed_files::read_file_verified(
            &self
                .paths
                .vault_dir
                .join(&tree.relative_root)
                .join(filename),
            text(&data, "sha256"),
            data["bytes"].as_u64().ok_or("图片字节数无效。")?,
        )?;
        let info = decode_image(&bytes)?;
        if data["width"] != info.width || data["height"] != info.height || data["mime"] != info.mime
        {
            return Err("已保存图片事实与实际内容不一致。".into());
        }
        Ok(
            json!({"base64":STANDARD.encode(&bytes),"mime":info.mime,"sha256":hash(&bytes),"bytes":bytes.len(),"width":info.width,"height":info.height}),
        )
    }
    pub(crate) fn journal_club_figures_dispatch(
        &self,
        op: &str,
        args: &Value,
    ) -> CoreResult<Option<Value>> {
        if !matches!(
            op,
            "journal-club.figures.preview"
                | "journal-club.asset.read"
                | "journal-club.crop.save"
                | "journal-club.selection.save"
        ) {
            return Ok(None);
        }
        workspace(self, args)?;
        Ok(Some(match op {
            "journal-club.figures.preview" => self.figure_preview(args)?,
            "journal-club.asset.read" => self.asset_read(args)?,
            "journal-club.crop.save" => self.crop_save(args)?,
            _ => {
                let run_id = required_id(args, "runId")?;
                let mut db = self.db.lock().map_err(|_| "SQLite锁失效")?;
                let tx = db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|e| err("组会图片选择保存", e))?;
                run_record(self, &tx, run_id)?;
                let run = crate::journal_club::save_selections(&tx, run_id, &args["items"])?;
                tx.commit().map_err(|e| err("组会图片选择提交", e))?;
                json!({"run":run})
            }
        }))
    }
}

fn rectangle(value: &Value, label: &str) -> CoreResult<[f64; 4]> {
    let items = value
        .as_array()
        .filter(|items| items.len() == 4)
        .ok_or_else(|| format!("{label}必须包含四个 PDF 点坐标。"))?;
    let mut out = [0.; 4];
    for (index, item) in items.iter().enumerate() {
        out[index] = item
            .as_f64()
            .filter(|number| number.is_finite())
            .ok_or_else(|| format!("{label}坐标无效。"))?;
    }
    if out[2] <= out[0] || out[3] <= out[1] {
        return Err(format!("{label}必须有正宽高。"));
    }
    Ok(out)
}
fn stable_source_snapshot(snapshot: &Value) -> Value {
    let mut snapshot = snapshot.clone();
    if let Some(fields) = snapshot.as_object_mut() {
        fields.remove("checkedAt");
    }
    snapshot
}
impl Core {
    fn crop_save(&self, args: &Value) -> CoreResult<Value> {
        let run_id = required_id(args, "runId")?;
        let paper = required_id(args, "paperId")?;
        let key = required_id(args, "attachmentKey")?;
        if args["confirmed"] != true {
            return Err("请先核对图片、实际 PDF 页和裁剪矩形，再确认保存。".into());
        }
        let sha = text(args, "sourceSha256");
        if !crate::sources::valid_sha256(sha)
            || args["sourceSnapshot"]["contentSha256"] != sha
            || args["sourceSnapshot"]["paperId"] != paper
            || args["sourceSnapshot"]["attachmentKey"] != key
        {
            return Err("裁剪来源缺少 reader.load 的实际 PDF 身份。".into());
        }
        let run = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
            run_record(self, &db, run_id)?
        };
        let papers = run["papers"].as_array().ok_or("组会批次没有原文献来源。")?;
        if !papers
            .iter()
            .any(|entry| text(entry, "paperId") == paper && text(entry, "attachmentKey") == key)
        {
            return Err("裁剪文献或附件不属于当前组会。".into());
        }
        let page = args["page"]
            .as_u64()
            .filter(|page| *page > 0)
            .ok_or("实际 PDF 物理页无效。")?;
        let count = args["pageCount"]
            .as_u64()
            .filter(|count| *count > 0 && *count <= 100_000)
            .ok_or("PDF.js 实际页数无效。")?;
        if page > count {
            return Err("裁剪页超过实际 PDF 页数。".into());
        }
        let box_points = rectangle(&args["pageBox"], "页面范围")?;
        let rect = rectangle(&args["pdfRect"], "裁剪矩形")?;
        if rect[0] < box_points[0] - 0.001
            || rect[1] < box_points[1] - 0.001
            || rect[2] > box_points[2] + 0.001
            || rect[3] > box_points[3] + 0.001
        {
            return Err("裁剪矩形越过实际 PDF 页面范围。".into());
        }
        let rotation = args["rotation"]
            .as_u64()
            .filter(|rotation| [0, 90, 180, 270].contains(rotation))
            .ok_or("PDF 页面旋转无效。")?;
        let scale = args["renderScale"]
            .as_f64()
            .filter(|scale| scale.is_finite() && *scale > 0. && *scale <= 100.)
            .ok_or("裁剪渲染比例无效。")?;
        let encoded = text(args, "pngBase64");
        if encoded.len() > ((MAX_IMAGE_BYTES as usize + 2) / 3) * 4 {
            return Err("裁剪 PNG 超过 20MB。".into());
        }
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| "裁剪 PNG 编码无效。")?;
        let info = decode_image(&bytes)?;
        if info.mime != "image/png" {
            return Err("PDF 裁剪必须是 PNG 图片。".into());
        }
        let (width, height) = if rotation == 90 || rotation == 270 {
            (rect[3] - rect[1], rect[2] - rect[0])
        } else {
            (rect[2] - rect[0], rect[3] - rect[1])
        };
        if (f64::from(info.width) - width * scale).abs() > 1.01
            || (f64::from(info.height) - height * scale).abs() > 1.01
        {
            return Err("裁剪 PNG 实际尺寸与 PDF 矩形、渲染比例不同。".into());
        }
        let pdf =
            self.load_pdf(&json!({"paperId":paper,"attachmentKey":key,"expectedSha256":sha}))?;
        let pdf_bytes = STANDARD
            .decode(text(&pdf, "base64"))
            .map_err(|_| "PDF 回执编码无效。")?;
        let hint = crate::attachments::pdf_page_count_hint(&pdf_bytes);
        if hint.is_some_and(|hint| hint as u64 != count) {
            return Err("PDF 页树与 PDF.js 实际页数不一致。".into());
        }
        if pdf["sha256"] != sha {
            return Err("PDF 在裁剪前变化，原组会保留。".into());
        }
        let source_snapshot = stable_source_snapshot(&pdf["sourceSnapshot"]);
        if stable_source_snapshot(&args["sourceSnapshot"]) != source_snapshot {
            return Err("PDF 来源身份或文件事实在裁剪后变化，请重新查看并确认。".into());
        }
        let linked = text(args, "linkedCandidateId");
        let original = if linked.is_empty() {
            None
        } else {
            Some(
                run["figures"]
                    .as_array()
                    .and_then(|items| {
                        items.iter().find(|item| {
                            text(item, "id") == linked
                                && text(item, "paperId") == paper
                                && text(item, "attachmentKey") == key
                        })
                    })
                    .ok_or("关联的原图候选不属于当前文献。")?,
            )
        };
        let caption = caption_text(&args["caption"]);
        let usage = text(args, "usageNote");
        if caption.chars().count() > 16_000 || usage.chars().count() > 2_000 {
            return Err("裁剪图片说明超过限制，原记录未覆盖。".into());
        }
        let image_sha = hash(&bytes);
        let candidate_id=format!("crop-{}",hash(json!({"runId":run_id,"paperId":paper,"attachmentKey":key,"sourceSha256":sha,"page":page,"pdfRect":rect,"rotation":rotation,"imageSha256":image_sha}).to_string().as_bytes()));
        let (asset, asset_tree) = self.prepare_image(run_id, &bytes, &info)?;
        let candidate = json!({"id":candidate_id,"runId":run_id,"paperId":paper,"attachmentKey":key,"paperTitle":self.paper(paper)?["title"],"kind":original.map(|v|v["kind"].clone()).unwrap_or(json!("figure")),"figureNumber":original.map(|v|v["figureNumber"].clone()).unwrap_or(Value::Null),"caption":if caption.is_empty(){original.map(|v|text(v,"caption").to_string()).unwrap_or_default()}else{caption},"sourceOrdinal":null,"sourceBlockId":null,"sourceFingerprint":null,"sourceSha256":sha,"sourceVerification":"sha256-verified","parserPage":original.map(|v|v["parserPage"].clone()).unwrap_or(Value::Null),"page":page,"pageVerification":"user-confirmed-physical-page","pageCountVerification":if hint.is_some(){"pdf-structure-and-pdfjs"}else{"pdfjs-user-confirmed"},"imageSha256":image_sha,"imageVerification":"decoded","originKind":"user-pdf-crop","availability":"available","unavailableReason":null,"assetRef":asset,"recommendationBasis":"user-confirmed-crop","sectionIds":[] ,"crop":{"pageBox":box_points,"pdfRect":rect,"rotation":rotation,"renderScale":scale,"pageCount":count,"sourceSnapshot":source_snapshot,"linkedCandidateId":if linked.is_empty(){Value::Null}else{json!(linked)},"usageNote":usage}});
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("裁剪图片候选保存", e))?;
        self.register_image(&tx, &asset, &asset_tree)?;
        let updated = crate::journal_club::add_crop_candidate(&tx, run_id, &candidate)?;
        tx.commit().map_err(|e| err("裁剪图片候选提交", e))?;
        Ok(json!({"candidate":candidate,"run":updated}))
    }
}
