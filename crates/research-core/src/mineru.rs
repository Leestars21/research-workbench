//! Read-only reuse of MinerU caches written by Zotero plugins.
//!
//! A cache directory is only ever attributed to an attachment through the keys recorded in
//! its `_llm_source.json`, a unique current-PDF comparison, or an explicit user mapping. Directory numbers, file names and
//! "the first cache of the same parent item" are never used as identity.

use crate::{err, hash, html_notes, now, text, zotero, Core, CoreResult};
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

/// Bump to invalidate every stored index when chunking or identity rules change.
pub(crate) const INDEX_REVISION: &str = "continuous-reading-r1";
const AUTO_VERIFICATION_REVISION: &str = "047-feedback-narrative-v4";
const SCAN_LIMIT: usize = 20_000;
const CATALOG_TTL: Duration = Duration::from_secs(45);
const MAX_MARKDOWN: u64 = 20 * 1024 * 1024;
const MAX_JSON: u64 = 25 * 1024 * 1024;
const MAX_CHUNK_CHARS: usize = 3200;

#[derive(Clone, Debug)]
pub(crate) struct CacheEntry {
    pub dir: PathBuf,
    pub root: PathBuf,
    pub attachment_key: String,
    pub parent_key: String,
    pub attachment_id: Value,
    pub source_filename: String,
    pub parsed_at: String,
    pub mapping_version: Value,
    pub library_identity: String,
    pub server_id: String,
    pub content_sha256: String,
    /// "ok", "missing", "corrupt" or "too-large"
    pub mapping: &'static str,
    /// The parsed Markdown, wherever this layout keeps it.
    pub markdown: Option<PathBuf>,
    pub archive_markdown: Option<String>,
    /// "plugin" (source mapping + full.md), "legacy-directory" (`_content.md`),
    /// "legacy-file" (`<id>.md` next to the directories) or "markdown-directory".
    pub layout: &'static str,
    pub origin: String,
    /// The plugin is writing this cache right now and treats it as absent.
    pub write_pending: bool,
    pub has_content: bool,
    pub has_manifest: bool,
}
impl CacheEntry {
    fn summary(&self) -> Value {
        json!({"cacheDir":self.dir,"layout":self.layout,"attachmentKey":self.attachment_key,"parentItemKey":self.parent_key,"attachmentId":self.attachment_id,"sourceFilename":self.source_filename,"parsedAt":self.parsed_at,"origin":self.origin,"mappingVersion":self.mapping_version,"libraryIdentity":self.library_identity,"serverId":self.server_id,"contentSha256":self.content_sha256,"mapping":self.mapping,"writePending":self.write_pending,"markdownFile":self.archive_markdown.clone().or_else(|| self.markdown.as_ref().and_then(|p|p.file_name()).map(|n|n.to_string_lossy().into_owned())),"files":{"markdown":self.markdown.is_some(),"content_list.json":self.has_content,"manifest.json":self.has_manifest}})
    }
}
fn cache_preference(a: &CacheEntry, b: &CacheEntry) -> std::cmp::Ordering {
    b.parsed_at.cmp(&a.parsed_at).then_with(|| a.dir.cmp(&b.dir))
}
#[derive(Default)]
struct AutoMatches {
    matched: Vec<(CacheEntry, &'static str)>,
    ambiguous: Vec<Value>,
}
pub(crate) struct Catalog {
    pub entries: Vec<CacheEntry>,
    pub report: Value,
    pub scanned: usize,
    pub ignored: usize,
    pub truncated: bool,
    pub failures: Vec<Value>,
    /// Wall-clock time of the directory scan this catalogue came from.
    pub scanned_at: String,
    built: Instant,
}

pub(crate) struct Chunk {
    pub index: usize,
    pub text: String,
    pub raw: Option<String>,
    pub page: Option<i64>,
    pub kind: String,
    pub heading: String,
    pub section_id: String,
}
pub(crate) struct Loaded {
    pub resolution: Value,
    pub dir: PathBuf,
    pub markdown_path: PathBuf,
    pub markdown: String,
    pub manifest: Value,
    pub content: Value,
    pub fingerprint: String,
    pub sections: Vec<Value>,
    pub issues: Vec<Value>,
}

impl Core {
    fn mineru_attachment_entries(&self, paper_id: &str, listing_age: Duration) -> CoreResult<Vec<CacheEntry>> {
        let listing = self.attachment_listing(paper_id, listing_age)?;
        let mut entries = Vec::new();
        for attachment in listing["items"].as_array().into_iter().flatten() {
            let path = PathBuf::from(text(attachment, "path"));
            let Some(root) = path.parent() else { continue };
            if let Some(mut entry) = read_entry(root, &path) {
                let state = self.attachment_state(paper_id, text(attachment, "key"))?;
                if state["role"] == "mineru" || entry.mapping == "ok" || (entry.attachment_key.is_empty() && !entry.content_sha256.is_empty()) {
                    entry.origin = format!("Zotero 解析附件 · {} · {}", text(attachment, "key"), text(attachment, "title"));
                    entries.push(entry);
                }
            }
        }
        Ok(entries)
    }
    /// Associate only unclaimed parses, without changing their declared source identity.
    fn mineru_auto_matches(&self, paper_id: &str, key: &str, entries: &[CacheEntry], listing_age: Duration) -> CoreResult<AutoMatches> {
        let paper=self.paper(paper_id)?;
        let parent=text(&paper,"key");
        let library=self.source_library(&paper)?;
        let server=self.bound_server_id().unwrap_or_default();
        let eligible:Vec<_>=entries.iter().filter(|e|e.attachment_key.is_empty() && e.markdown.is_some() && !e.write_pending && e.mapping!="too-large" && (e.parent_key.is_empty() || e.parent_key==parent) && (e.library_identity.is_empty() || e.library_identity==library) && (e.server_id.is_empty() || server.is_empty() || e.server_id==server) && (e.origin.starts_with("Zotero 解析附件") || e.parent_key==parent || !e.content_sha256.is_empty())).collect();
        if eligible.is_empty() { return Ok(AutoMatches::default()); }
        let listing=self.attachment_listing(paper_id,listing_age)?;
        if listing["complete"] != true { return Ok(AutoMatches::default()); }
        let pdfs:Vec<_>=listing["items"].as_array().into_iter().flatten().filter(|a|crate::attachments::is_pdf(a)).collect();
        let mut current=Vec::new();
        for pdf in pdfs {
            let pdf_key=text(pdf,"key");
            let source=self.source_check(&json!({"paperId":paper_id,"attachmentKey":pdf_key,"forceHash":true,"refresh":false}))?;
            if source["usable"]==true { current.push((pdf_key.to_string(),text(&source["snapshot"],"contentSha256").to_string())); }
            else { return Ok(AutoMatches::default()); }
        }
        let mut matches=AutoMatches::default();
        for entry in eligible {
            let (targets,by)=if !entry.content_sha256.is_empty() {
                (current.iter().filter(|(_,sha)|sha.eq_ignore_ascii_case(&entry.content_sha256)).map(|(key,_)|key.clone()).collect::<Vec<_>>(),"auto-sha256")
            } else {
                if current.iter().any(|(key,_)|self.text_index_state(paper_id,key)["current"]!=true || self.text_index_state(paper_id,key)["indexed"]!=true) { continue; }
                let Ok(body)=read_association_body(entry) else { continue };
                let mut targets=Vec::new();
                for (target,_) in &current { if self.parse_body_matches_current_pdf(paper_id,target,&body)? { targets.push(target.clone()); } }
                (targets,"auto-pdf-text")
            };
            if targets.len()==1 && targets[0]==key { matches.matched.push((entry.clone(),by)); }
            else if targets.len()>1 && targets.iter().any(|target|target==key) {
                matches.ambiguous.push(json!({"cache":entry.summary(),"matchedBy":by,"attachmentKeys":targets}));
            }
        }
        Ok(matches)
    }
    /// Candidate cache roots with the reason each one is or is not in use.
    pub(crate) fn mineru_root_report(&self) -> (Vec<PathBuf>, Value) {
        let manual = self
            .get_setting("mineruRoot")
            .ok()
            .flatten()
            .and_then(|v| v.as_str().map(str::trim).map(str::to_string))
            .filter(|s| !s.is_empty());
        let mut auto: Vec<(PathBuf, String)> = Vec::new();
        if self.profile_discovery_enabled() {
            for prefs in zotero::profile_preferences() {
                for key in [
                    "extensions.zotero.aiButler.mineruExternalPath",
                    "extensions.zotero.llmforzotero.mineruCacheDir",
                    "extensions.zotero.llm-for-zotero.mineruCacheDir",
                ] {
                    if let Some(p) = zotero::preference_path(&prefs, key) {
                        auto.push((p, format!("zotero-preference:{key}")));
                    }
                }
            }
        }
        if let Some(data) = self.zotero_data_dir() {
            auto.push((data.join("llm-for-zotero-mineru"), "zotero-data-directory".into()));
        }
        auto.push((self.paths.cache_dir.clone(), "workspace-cache".into()));

        let probe = |path: &Path| -> Result<(), String> {
            if !path.exists() {
                return Err("目录不存在".into());
            }
            if !path.is_dir() {
                return Err("路径不是文件夹".into());
            }
            fs::read_dir(path).map(|_| ()).map_err(|e| format!("目录不可读取：{e}"))
        };
        let mut effective = Vec::new();
        let mut candidates = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut status = "none-found";
        let mut message = String::new();
        if let Some(manual_path) = &manual {
            let path = PathBuf::from(manual_path);
            match probe(&path) {
                Ok(()) => {
                    seen.insert(canonical_key(&path));
                    effective.push(path.clone());
                    status = "ready";
                    candidates.push(json!({"path":path,"origin":"manual","exists":true,"readable":true,"used":true,"reason":"手动指定的目录有效，优先使用"}));
                }
                Err(reason) => {
                    status = "manual-invalid";
                    message = format!("手动指定的 MinerU 缓存目录无效（{reason}）：{manual_path}。未自动改用其他目录；请修正路径，或清除手动设置以使用自动发现。");
                    candidates.push(json!({"path":path,"origin":"manual","exists":path.exists(),"readable":false,"used":false,"reason":reason}));
                }
            }
        }
        for (path, origin) in auto {
            let checked = probe(&path);
            let duplicate = !seen.insert(canonical_key(&path));
            let empty_workspace_cache = origin == "workspace-cache"
                && fs::read_dir(&path).ok().is_some_and(|mut entries| entries.next().is_none());
            let (used, reason) = if manual.is_some() && status == "ready" {
                if duplicate {
                    (false, "与手动指定的目录相同".to_string())
                } else {
                    (false, "已设置手动目录，自动发现的目录未使用".to_string())
                }
            } else if manual.is_some() {
                (false, "手动目录无效时不自动改用；清除手动设置后才会使用".to_string())
            } else if let Err(reason) = &checked {
                (false, reason.clone())
            } else if duplicate {
                (false, "与前一个候选目录是同一位置".to_string())
            } else if empty_workspace_cache {
                (false, "工作区缓存目录为空".to_string())
            } else {
                (true, "自动发现".to_string())
            };
            if used {
                effective.push(path.clone());
                status = "ready";
            }
            candidates.push(json!({"path":path,"origin":origin,"exists":path.exists(),"readable":checked.is_ok(),"used":used,"reason":reason}));
        }
        if status == "none-found" {
            message = "未发现可用的 MinerU 缓存目录。请在 Zotero 插件中完成解析，或在设置中手动指定缓存根目录。".into();
        }
        let report = json!({"mode":if manual.is_some(){"manual"}else{"auto"},"status":status,"message":message,"manualPath":manual,"effectiveRoots":effective,"candidates":candidates,"profileDiscovery":self.profile_discovery_enabled()});
        (effective, report)
    }
    pub(crate) fn mineru_invalidate(&self) {
        if let Ok(mut cached) = self.mineru_catalog.lock() {
            *cached = None;
        }
    }
    pub(crate) fn mineru_catalog(&self, rescan: bool) -> CoreResult<Arc<Catalog>> {
        if !rescan {
            let cached = self.mineru_catalog.lock().map_err(|_| "MinerU目录缓存锁失效".to_string())?;
            if let Some(catalog) = cached.as_ref() {
                if catalog.built.elapsed() < CATALOG_TTL {
                    return Ok(catalog.clone());
                }
            }
        }
        let (roots, report) = self.mineru_root_report();
        let mut cached = self
            .mineru_catalog
            .lock()
            .map_err(|_| "MinerU目录缓存锁失效".to_string())?;
        let mut entries = Vec::new();
        let mut scanned = 0;
        let mut ignored = 0;
        let mut truncated = false;
        let mut failures = Vec::new();
        'roots: for root in &roots {
            let listing = match fs::read_dir(root) {
                Ok(listing) => listing,
                Err(error) => {
                    failures.push(json!({"root":root,"error":error.to_string()}));
                    continue;
                }
            };
            for entry in listing {
                if scanned >= SCAN_LIMIT {
                    truncated = true;
                    break 'roots;
                }
                let Ok(entry) = entry else { continue };
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                if is_dir {
                    scanned += 1;
                }
                match read_entry(root, &entry.path()) {
                    Some(found) => entries.push(found),
                    None if is_dir => ignored += 1,
                    None => {}
                }
            }
        }
        entries.sort_by(|a, b| a.dir.cmp(&b.dir));
        let catalog = Arc::new(Catalog {
            entries,
            report,
            scanned,
            ignored,
            truncated,
            failures,
            scanned_at: now(),
            built: Instant::now(),
        });
        *cached = Some(catalog.clone());
        Ok(catalog)
    }

    fn mineru_override(&self, paper_id: &str, attachment_key: &str) -> CoreResult<Option<Value>> {
        let stored: Option<String> = self
            .db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .query_row(
                "SELECT data FROM mineru_overrides WHERE paper_id=?1 AND attachment_key=?2",
                params![paper_id, attachment_key],
                |r| r.get(0),
            )
            .ok();
        Ok(stored.and_then(|s| serde_json::from_str(&s).ok()))
    }
    /// Records that the user asserts a cache directory belongs to an attachment.
    pub(crate) fn mineru_map(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        let attachment_key = text(args, "attachmentKey");
        if attachment_key.is_empty() {
            return Err("手动映射需要附件key".into());
        }
        if args["clear"] == true {
            let paper_id = text(&paper, "id");
            let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("MinerU映射", e))?;
            let removed = tx
                .execute("DELETE FROM mineru_overrides WHERE paper_id=?1 AND attachment_key=?2", params![paper_id, attachment_key])
                .map_err(|e| err("MinerU映射", e))?;
            let withdrawn = withdraw_asserted_index(&tx, paper_id, attachment_key, None)?;
            tx.commit().map_err(|e| err("MinerU映射", e))?;
            return Ok(json!({"attachmentKey":attachment_key,"cleared":true,"mappingRemoved":removed > 0,"indexRemoved":withdrawn.is_some(),"removedChunks":withdrawn.unwrap_or(0)}));
        }
        if args["confirmed"] != true {
            return Err("手动映射会把该缓存当作此附件的解析结果；需要明确确认 confirmed:true。".into());
        }
        let listing = self.attachment_listing(text(&paper, "id"), zotero::LISTING_REUSE)?;
        if !listing["items"].as_array().into_iter().flatten().any(|a| text(a, "key") == attachment_key) {
            return Err("手动映射：该附件不属于此文献".into());
        }
        if self.resolve_in_listing(text(&paper,"id"), attachment_key, &listing)?["status"] != "resolved" { return Err("解析结果必须关联到当前文献的可用 PDF。".into()); }
        let source_key = text(args, "sourceAttachmentKey");
        let source_path = listing["items"].as_array().into_iter().flatten().find(|a| text(a, "key") == source_key).map(|a| text(a, "path")).unwrap_or("");
        if !source_key.is_empty() && source_path.is_empty() { return Err("解析附件不属于当前文献或没有本地文件。".into()); }
        let directory = PathBuf::from(if source_key.is_empty() { text(args, "cacheDir") } else { source_path })
            .canonicalize()
            .map_err(|e| err("缓存目录", e))?;
        let catalog = self.mineru_catalog(true)?;
        let mut entries = catalog.entries.clone();
        entries.extend(self.mineru_attachment_entries(text(&paper, "id"), zotero::LISTING_REUSE)?);
        if !source_key.is_empty() {
            if let Some(mut entry) = read_entry(directory.parent().unwrap_or(&directory), &directory) { entry.origin = format!("Zotero 解析附件 · {source_key}"); entries.push(entry); }
        }
        let entry = entries
            .iter()
            .find(|e| e.dir.canonicalize().ok().as_ref() == Some(&directory))
            .ok_or("手动映射：只能选择当前生效缓存根目录中已扫描到的缓存")?;
        if entry.markdown.is_none() {
            return Err("手动映射：该缓存没有解析出的 Markdown 文件，不能作为解析结果".into());
        }
        let mut record = json!({"attachmentKey":attachment_key,"paperId":paper["id"],"cacheDir":entry.dir,"sourceAttachmentKey":source_key,"declaredAttachmentKey":entry.attachment_key,"declaredParentItemKey":entry.parent_key,"mappedAt":now(),"method":"user-asserted"});
        if !source_key.is_empty() { self.merge_attachment_state(text(&paper, "id"), source_key, &json!({"role":"mineru","roleSetAt":now()}))?; }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("MinerU映射", e))?;
        tx.execute("INSERT INTO mineru_overrides(attachment_key,paper_id,cache_dir,data,updated_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(paper_id,attachment_key) DO UPDATE SET cache_dir=excluded.cache_dir,data=excluded.data,updated_at=excluded.updated_at",params![attachment_key,text(&paper,"id"),entry.dir.to_string_lossy(),record.to_string(),now()]).map_err(|e|err("MinerU映射",e))?;
        // Passages indexed from another cache the user had assigned before are no longer
        // what the user asserts for this attachment.
        let withdrawn = withdraw_asserted_index(&tx, text(&paper, "id"), attachment_key, Some(&entry.dir))?;
        tx.commit().map_err(|e| err("MinerU映射", e))?;
        record["previousIndexRemoved"] = json!(withdrawn.is_some());
        Ok(record)
    }

    /// Decides which cache, if any, belongs to one attachment of a paper.
    pub(crate) fn mineru_resolve(&self, paper_id: &str, requested: &str) -> CoreResult<Value> {
        self.mineru_resolve_within(paper_id, requested, zotero::LISTING_REUSE)
    }
    /// As `mineru_resolve`, with the attachment list of the paper reused when it is at most
    /// `listing_age` old instead of being read from Zotero again. The rules that decide
    /// which cache belongs to the attachment are the same; file availability is always
    /// checked on disk.
    pub(crate) fn mineru_resolve_within(&self, paper_id: &str, requested: &str, listing_age: Duration) -> CoreResult<Value> {
        // The directory scan is cached briefly. A "no cache" answer or a mapping that changed
        // on disk is confirmed against a fresh scan before it is reported.
        let first = self.mineru_resolve_once(paper_id, requested, listing_age)?;
        let recheck = first["staleCatalog"] == true
            || (first["status"] == "no-cache" && self.mineru_catalog(false)?.built.elapsed() > Duration::from_secs(3));
        if !recheck {
            return Ok(first);
        }
        self.mineru_catalog(true)?;
        self.mineru_resolve_once(paper_id, requested, listing_age)
    }
    fn mineru_resolve_once(&self, paper_id: &str, requested: &str, listing_age: Duration) -> CoreResult<Value> {
        let paper = self.paper(paper_id)?;
        let paper_id = text(&paper, "id").to_string();
        let parent_key = text(&paper, "key").to_string();
        let catalog = self.mineru_catalog(false)?;
        let mut entries = catalog.entries.clone();
        entries.extend(self.mineru_attachment_entries(&paper_id, listing_age)?);
        if entries.is_empty() && catalog.report["effectiveRoots"].as_array().map(Vec::is_empty).unwrap_or(true) {
            let status = if catalog.report["status"] == "manual-invalid" { "root-invalid" } else { "root-missing" };
            return Ok(json!({"status":status,"paperId":paper_id,"message":catalog.report["message"],"roots":catalog.report}));
        }
        let choice = self.resolve_attachment_within(&paper_id, requested, listing_age)?;
        if choice["status"] != "resolved" {
            // Tell the user which of the candidate attachments actually have a cache.
            let candidates = choice["candidates"].as_array().cloned().unwrap_or_default().into_iter().map(|mut candidate| {
                let key = text(&candidate, "key").to_string();
                candidate["mineruCache"] = json!(catalog.entries.iter().any(|e| e.mapping == "ok" && e.attachment_key == key));
                candidate
            }).collect::<Vec<_>>();
            let status = match text(&choice, "status") {
                "ambiguous" => "ambiguous-attachment",
                other => other,
            };
            let message = if status == "ambiguous-attachment" {
                "附件缓存归属不明确：此文献有多个 PDF 附件，尚未指定要使用的附件。请选择附件或设置首选阅读附件；未随机使用其中一份缓存。".to_string()
            } else {
                text(&choice, "message").to_string()
            };
            return Ok(json!({"status":status,"paperId":paper_id,"message":message,"candidates":candidates,"attachmentChoice":choice["status"]}));
        }
        let attachment = choice["attachment"].clone();
        let key = text(&attachment, "key").to_string();
        let brief = json!({"key":key,"title":attachment["title"],"filename":attachment["filename"],"role":attachment["role"],"fileModifiedAt":attachment["fileModifiedAt"],"bytes":attachment["bytes"]});
        let base = json!({"paperId":paper_id,"attachmentKey":key,"attachment":brief,"attachmentPath":attachment["path"],"chosenBy":choice["by"]});
        let with = |status: &str, extra: Value| {
            let mut out = base.clone();
            out["status"] = json!(status);
            if let Some(map) = extra.as_object() {
                for (k, v) in map {
                    out[k] = v.clone();
                }
            }
            out
        };
        let mut warnings: Vec<Value> = Vec::new();
        let mut matched_by = "attachment-key";
        let chosen: CacheEntry = if let Some(mapping) = self.mineru_override(&paper_id, &key)? {
            let directory = PathBuf::from(text(&mapping, "cacheDir"));
            match entries.iter().find(|e| e.dir == directory) {
                Some(entry) => {
                    matched_by = "manual-override";
                    warnings.push(json!({"code":"user-asserted-mapping","message":"此缓存由您手动指定给该附件，来源映射未经插件记录确认。"}));
                    entry.clone()
                }
                None => return Ok(with("override-missing", json!({"message":"手动映射指向的缓存目录已不在当前缓存根目录中。请重新映射或清除映射。","cacheDir":directory}))),
            }
        } else {
            if key == "local" || !zotero::valid_key(&key) {
                return Ok(with("no-mapping", json!({"message":"本地 PDF 没有 Zotero 附件 key，无法与插件缓存自动对应。可在缓存检查中手动指定。"})));
            }
            let automatic=if entries.iter().any(|e|e.mapping=="ok" && e.attachment_key==key) { AutoMatches::default() } else { self.mineru_auto_matches(&paper_id,&key,&entries,listing_age)? };
            let declared: Vec<&CacheEntry> = entries.iter().filter(|e| e.mapping == "ok" && e.attachment_key == key).chain(automatic.matched.iter().map(|(entry,_)|entry)).collect();
            if declared.is_empty() {
                if !automatic.ambiguous.is_empty() {
                    return Ok(with("association-ambiguous",json!({"usable":false,"message":"解析结果同时匹配此文献的多个 PDF，尚未自动关联。请在对应 PDF 的首选解析结果中选择这份解析并核验。","associationCandidates":automatic.ambiguous})));
                }
                let siblings = catalog.entries.iter().filter(|e| e.mapping == "ok" && !parent_key.is_empty() && e.parent_key == parent_key).map(CacheEntry::summary).collect::<Vec<_>>();
                let message = if siblings.is_empty() {
                    "未找到该附件的 MinerU 缓存。请在 Zotero 插件中解析此附件。".to_string()
                } else {
                    format!("该附件没有 MinerU 缓存；同一文献的其他附件有 {} 份缓存，它们不属于当前附件，未被使用。", siblings.len())
                };
                return Ok(with("no-cache", json!({"message":message,"siblingCaches":siblings})));
            }
            let consistent: Vec<&CacheEntry> = declared.iter().copied().filter(|e| e.parent_key.is_empty() || parent_key.is_empty() || e.parent_key == parent_key).collect();
            if consistent.is_empty() {
                return Ok(with("parent-mismatch", json!({"message":"缓存记录的父条目与当前文献不一致，可能来自另一个文献库。未使用该缓存。","declared":declared.iter().map(|e|e.summary()).collect::<Vec<_>>() })));
            }
            let mut ordered = consistent.clone();
            // Several caches of one attachment are re-parses; the newest recorded parse wins.
            ordered.sort_by(|a, b| cache_preference(a,b));
            if let Some((_,by))=automatic.matched.iter().find(|(entry,_)|entry.dir==ordered[0].dir) { matched_by=by; }
            if ordered.len() > 1 {
                warnings.push(json!({"code":"duplicate-caches","message":format!("同一附件存在 {} 份缓存，使用解析时间最新的一份。", ordered.len())}));
            }
            ordered[0].clone()
        };
        // Identity is taken from the mapping file as it is now, not as it was when scanned.
        let chosen_origin = chosen.origin.clone();
        let mut chosen = match read_entry(&chosen.root, &chosen.dir) {
            Some(fresh) if fresh.attachment_key == chosen.attachment_key && fresh.parent_key == chosen.parent_key && fresh.mapping == chosen.mapping && fresh.library_identity==chosen.library_identity && fresh.server_id==chosen.server_id && fresh.content_sha256==chosen.content_sha256 => fresh,
            _ => return Ok(with("catalog-changed", json!({"staleCatalog":true,"message":"缓存目录内容在扫描后发生变化，请重新扫描。"}))),
        };
        chosen.origin = chosen_origin;
        if chosen.write_pending {
            return Ok(with("cache-being-written", json!({"message":"Zotero 插件正在写入这份缓存，暂不读取；请稍后重试。","cacheDir":chosen.dir,"cache":chosen.summary()})));
        }
        let library=self.source_library(&paper)?;
        let server=self.bound_server_id().unwrap_or_default();
        if (!chosen.library_identity.is_empty() && chosen.library_identity!=library) || (!chosen.server_id.is_empty() && !server.is_empty() && chosen.server_id!=server) {
            return Ok(with("library-mismatch",json!({"message":"缓存声明的 Zotero 库与当前文献库不同，未使用同名附件 key 的缓存"})));
        }
        let state=self.attachment_state(&paper_id,&key)?;
        let current_sha=text(&state,"sha256");
        let content_verification=if !chosen.content_sha256.is_empty() && !current_sha.is_empty() {
            if !chosen.content_sha256.eq_ignore_ascii_case(current_sha) {
                return Ok(with("content-mismatch",json!({"message":"MinerU 缓存记录的 PDF 内容哈希与当前附件不同，未用于当前原文","recordedSha256":chosen.content_sha256,"currentSha256":current_sha})));
            }
            "sha256-verified"
        } else {"unverified"};
        if content_verification=="unverified" {
            warnings.push(json!({"code":"content-version-unverified","message":"缓存映射没有可与当前 PDF 核对的内容哈希；仅确认附件 key，原文内容版本仍待 PDF 文本比对。"}));
        }
        let Some(markdown_path) = chosen.markdown.clone() else {
            return Ok(with("incomplete-cache", json!({"message":"缓存目录缺少 full.md，不能读取解析全文。","cacheDir":chosen.dir,"cache":chosen.summary()})));
        };
        if matched_by == "attachment-key" {
            let recorded = normalised_filename(&chosen.source_filename);
            let current = normalised_filename(text(&attachment, "filename"));
            if !recorded.is_empty() && !current.is_empty() && recorded != current {
                warnings.push(json!({"code":"source-filename-differs","message":"缓存记录的源文件名与当前附件文件名不同，请核对是否为同一文件。","recorded":chosen.source_filename,"current":attachment["filename"]}));
            }
        }
        let modified = text(&attachment, "fileModifiedAt");
        let mut freshness = "unknown";
        if !modified.is_empty() && !chosen.parsed_at.is_empty() {
            match (chrono::DateTime::parse_from_rfc3339(modified), chrono::DateTime::parse_from_rfc3339(&chosen.parsed_at)) {
                (Ok(file_time), Ok(parsed_time)) if file_time > parsed_time => {
                    freshness = "attachment-modified-after-parse";
                    warnings.push(json!({"code":"attachment-modified-after-parse","message":"附件文件在解析之后被修改，缓存可能不是当前文件的解析结果；页码不能作为当前 PDF 的证据定位。"}));
                }
                (Ok(_), Ok(_)) => freshness = "parsed-after-last-file-change",
                _ => {}
            }
        }
        Ok(with("matched", json!({"matchedBy":matched_by,"cacheDir":chosen.dir,"markdownPath":markdown_path,"cacheRoot":chosen.root,"cache":chosen.summary(),"availableCaches":entries.iter().filter(|e| e.attachment_key == key || e.dir == chosen.dir).map(CacheEntry::summary).collect::<Vec<_>>(),"freshness":freshness,"warnings":warnings,"libraryIdentity":library,"contentVerification":content_verification,"sourceContentSha256":if content_verification=="sha256-verified"{json!(current_sha)}else{Value::Null}})))
    }

    /// Reads the files of the matched cache. Fails with the resolver's explanation otherwise.
    pub(crate) fn mineru_load(&self, paper_id: &str, requested: &str) -> CoreResult<Loaded> {
        self.mineru_load_within(paper_id, requested, zotero::LISTING_REUSE)
    }
    /// As `mineru_load`; see `mineru_resolve_within` for `listing_age`.
    pub(crate) fn mineru_load_within(&self, paper_id: &str, requested: &str, listing_age: Duration) -> CoreResult<Loaded> {
        let resolution = self.mineru_resolve_within(paper_id, requested, listing_age)?;
        if resolution["status"] != "matched" {
            return Err(format!("MinerU：{}", text(&resolution, "message")));
        }
        let dir = PathBuf::from(text(&resolution, "cacheDir"));
        let mut issues = Vec::new();
        let markdown_path = PathBuf::from(text(&resolution, "markdownPath"));
        let archive = if resolution["cache"]["layout"] == "zip-file" { Some(read_parse_zip(&markdown_path)?) } else { None };
        let markdown_bytes = if let Some(files) = &archive { files.markdown.clone() } else { read_capped(&markdown_path, MAX_MARKDOWN).map_err(|e| format!("MinerU Markdown：{e}"))? };
        let markdown = String::from_utf8(markdown_bytes.clone()).map_err(|e| err("MinerU编码", e))?;
        if markdown.trim().is_empty() {
            return Err("MinerU：解析出的 Markdown 是空文件，没有可用的解析全文".into());
        }
        let mut optional = |name: &str| -> (Value, Vec<u8>) {
            if let Some(files) = &archive {
                let bytes = files.optional.get(name).cloned().unwrap_or_default();
                return (serde_json::from_slice(&bytes).unwrap_or(Value::Null), bytes);
            }
            let path = dir.join(name);
            if !path.is_file() {
                issues.push(json!({"file":name,"status":"missing"}));
                return (Value::Null, Vec::new());
            }
            match read_capped(&path, MAX_JSON) {
                Ok(bytes) => match serde_json::from_slice::<Value>(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes)) {
                    Ok(value) => (value, bytes),
                    Err(error) => {
                        issues.push(json!({"file":name,"status":"corrupt","error":error.to_string()}));
                        (Value::Null, bytes)
                    }
                },
                Err(error) => {
                    issues.push(json!({"file":name,"status":"unreadable","error":error}));
                    (Value::Null, Vec::new())
                }
            }
        };
        let (manifest, manifest_bytes) = optional("manifest.json");
        let (content, content_bytes) = optional("content_list.json");
        let mapping_bytes = if let Some(files) = &archive { files.optional.get("_llm_source.json").cloned().unwrap_or_default() } else { fs::read(dir.join("_llm_source.json")).unwrap_or_default() };
        // Identity and every parsed input take part: replacing any of them invalidates the index.
        let fingerprint = hash(
            format!(
                "{INDEX_REVISION}\n{}\n{}\n{}\n{}\n{}\n{}",
                text(&resolution, "attachmentKey"),
                text(&resolution, "matchedBy"),
                hash(&mapping_bytes),
                hash(&markdown_bytes),
                hash(&content_bytes),
                hash(&manifest_bytes)
            )
            .as_bytes(),
        );
        let sections = manifest["sections"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(index, s)| {
                let id = if text(s, "sectionId").is_empty() { format!("s{index}") } else { text(s, "sectionId").to_string() };
                json!({"sectionId":id,"heading":clean_inline(text(s,"heading")),"level":s["level"],"parserPage":s["page"].as_i64().map(|p|p+1),"charStart":s["charStart"],"charEnd":s["charEnd"],"path":clean_inline(text(s,"path")),"characters":s["charEnd"].as_i64().zip(s["charStart"].as_i64()).map(|(end,start)|(end-start).max(0)),"equationCount":s["equationCount"],"figures":s["figures"].as_array().map(Vec::len),"tables":s["tables"].as_array().map(Vec::len)})
            })
            .collect::<Vec<_>>();
        Ok(Loaded {
            resolution,
            dir,
            markdown_path,
            markdown,
            manifest,
            content,
            fingerprint,
            sections,
            issues,
        })
    }
    fn mineru_page_mapping(&self, paper_id: &str, attachment_key: &str, manifest: &Value) -> Value {
        let parser_pages = manifest["totalPages"].as_i64();
        let observed = self
            .attachment_state(paper_id, attachment_key)
            .ok()
            .and_then(|state| state["pageCount"].as_i64());
        let status = match (parser_pages, observed) {
            (Some(parsed), Some(actual)) if parsed == actual => "page-count-consistent",
            (Some(_), Some(_)) => "page-count-mismatch",
            _ => "unchecked",
        };
        json!({"status":status,"parserTotalPages":parser_pages,"pdfPageCount":observed,"note":match status{"page-count-consistent"=>"解析页数与已打开的 PDF 页数一致；逐页内容仍未核验","page-count-mismatch"=>"解析页数与当前 PDF 页数不一致，解析页码不能用于定位当前 PDF","_"|_=>"尚未在阅读器中打开该附件，无法比较页数"}})
    }

    pub(crate) fn mineru_read(&self, args: &Value) -> CoreResult<Value> {
        let loaded = self.mineru_load(text(args, "paperId"), text(args, "attachmentKey"))?;
        let resolution = &loaded.resolution;
        let attachment_key = text(resolution, "attachmentKey");
        let manifest = &loaded.manifest;
        // Manifest pages are 0-based; they are exposed as 1-based `parserPage` only.
        let list = |keys: [&str; 2]| {
            keys.iter()
                .find_map(|k| manifest[*k].as_array().cloned())
                .unwrap_or_default()
                .into_iter()
                .map(|mut item| {
                    if let Some(object) = item.as_object_mut() {
                        let page = object.remove("page").and_then(|p| p.as_i64());
                        object.insert("parserPage".into(), json!(page.map(|p| p + 1)));
                    }
                    item
                })
                .collect::<Vec<_>>()
        };
        let cache = &resolution["cache"];
        let safe_source = json!({"attachmentId":cache["attachmentId"],"attachmentKey":cache["attachmentKey"],"parentItemKey":cache["parentItemKey"],"sourceFilename":cache["sourceFilename"],"parsedAt":cache["parsedAt"],"mappingVersion":cache["mappingVersion"]});
        let mut out = json!({"paperId":resolution["paperId"],"attachmentKey":attachment_key,"attachment":resolution["attachment"],"matchedBy":resolution["matchedBy"],"path":loaded.markdown_path,"cacheDir":loaded.dir,"layout":cache["layout"],"sha256":loaded.fingerprint,"source":safe_source,"sections":loaded.sections,"figures":list(["allFigures","figures"]),"tables":list(["allTables","tables"]),"totalPages":manifest["totalPages"],"totalChars":manifest["totalChars"],"structureVersion":manifest["structure"]["version"],"pageMapping":self.mineru_page_mapping(text(resolution,"paperId"),attachment_key,manifest),"warnings":resolution["warnings"],"issues":loaded.issues,"verification":"parser-output-unverified","freshness":resolution["freshness"]});
        // The whole document is only returned on request; callers normally read sections.
        if args["includeMarkdown"] != false {
            out["markdown"] = json!(loaded.markdown);
        }
        Ok(out)
    }
    /// Returns selected sections of the parsed document instead of the whole file.
    pub(crate) fn mineru_sections(&self, args: &Value) -> CoreResult<Value> {
        let loaded = self.mineru_load(text(args, "paperId"), text(args, "attachmentKey"))?;
        let wanted: Vec<&str> = args["sectionIds"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let budget = args["maxCharacters"].as_u64().unwrap_or(12_000).clamp(500, 120_000) as usize;
        let mut used = 0;
        let mut items = Vec::new();
        let mut omitted = Vec::new();
        for section in &loaded.sections {
            let id = text(section, "sectionId");
            if !wanted.is_empty() && !wanted.contains(&id) {
                continue;
            }
            let (Some(start), Some(end)) = (section["charStart"].as_u64(), section["charEnd"].as_u64()) else { continue };
            let body = slice_utf16(&loaded.markdown, start as usize, end as usize);
            let length = body.chars().count();
            if used + length > budget {
                let remaining = budget.saturating_sub(used);
                if remaining < 400 {
                    omitted.push(json!({"sectionId":id,"reason":"context-budget"}));
                    continue;
                }
                let cut: String = body.chars().take(remaining).collect();
                used += remaining;
                let mut item = section.clone();
                item["text"] = json!(cut);
                item["truncated"] = json!(true);
                items.push(item);
                continue;
            }
            used += length;
            let mut item = section.clone();
            item["text"] = json!(body);
            item["truncated"] = json!(false);
            items.push(item);
        }
        Ok(json!({"paperId":loaded.resolution["paperId"],"attachmentKey":loaded.resolution["attachmentKey"],"items":items,"omitted":omitted,"characters":used,"maxCharacters":budget,"availableSections":loaded.sections.len(),"fingerprint":loaded.fingerprint,"verification":"parser-output-unverified"}))
    }

    pub(crate) fn mineru_index(&self, args: &Value) -> CoreResult<Value> {
        let paper_id = text(args, "paperId");
        if paper_id.is_empty() {
            let list = self.cached_papers(&json!({"limit":100}))?;
            let mut outcomes = Vec::new();
            for p in list["items"].as_array().into_iter().flatten() {
                match self.mineru_index(&json!({"paperId":text(p,"id")})) {
                    Ok(v) => outcomes.push(v),
                    Err(e) => outcomes
                        .push(json!({"paperId":text(p,"id"),"status":"unavailable","error":e})),
                }
            }
            return Ok(json!({"items":outcomes,"limit":100}));
        }
        let loaded = self.mineru_load(paper_id, text(args, "attachmentKey"))?;
        let paper_id = text(&loaded.resolution, "paperId").to_string();
        let attachment_key = text(&loaded.resolution, "attachmentKey").to_string();
        let source = if loaded.content.is_array() { loaded.dir.join("content_list.json") } else { loaded.markdown_path.clone() };
        if args["force"] == true {
            // Preserve a change already detected by an older version before force rebuild
            // overwrites indexed_at. A different cache fingerprint remains usable.
            let state = self.attachment_state(&paper_id, &attachment_key)?;
            if !state["invalidatedMineruFingerprints"].is_array() {
                if let Ok(changed_at) = chrono::DateTime::parse_from_rfc3339(text(&state, "contentChangedAt")) {
                    let index = self.mineru_index_state(&paper_id, &attachment_key);
                    let fingerprint = text(&index, "fingerprint");
                    if !fingerprint.is_empty() && chrono::DateTime::parse_from_rfc3339(text(&index, "indexedAt")).map(|at| at <= changed_at).unwrap_or(true) {
                        self.merge_attachment_state(&paper_id, &attachment_key, &json!({"invalidatedMineruFingerprints":[fingerprint]}))?;
                    }
                }
            }
        }
        let stored: Option<(String, i64)> = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let state: Option<String> = db.query_row("SELECT fingerprint FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'", params![paper_id, attachment_key], |r| r.get(0)).ok();
            let count: i64 = db.query_row("SELECT COUNT(*) FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version LIKE 'mineru%'", params![paper_id, attachment_key], |r| r.get(0)).map_err(|e| err("索引状态", e))?;
            state.map(|s| (s, count))
        };
        // An index is current only if the stored rows are still there, not merely recorded.
        if args["force"] != true {
            if let Some((fingerprint, count)) = &stored {
                if *fingerprint == loaded.fingerprint && *count > 0 && self.mineru_index_state(&paper_id, &attachment_key)["current"] == true {
                    if loaded.resolution["contentVerification"]=="sha256-verified" {
                        let db=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?;
                        let record:String=db.query_row("SELECT data FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'",params![paper_id,attachment_key],|r|r.get(0)).map_err(|e|err("解析内容核验状态",e))?;
                        let mut record:Value=serde_json::from_str(&record).map_err(|e|err("解析内容核验JSON",e))?;
                        record["contentVerification"]=json!("sha256-verified");record["sourceContentSha256"]=loaded.resolution["sourceContentSha256"].clone();
                        db.execute("UPDATE attachment_index SET data=?1 WHERE paper_id=?2 AND attachment_key=?3 AND parser='mineru'",params![record.to_string(),paper_id,attachment_key]).map_err(|e|err("解析内容核验保存",e))?;
                    }
                    let index = self.mineru_index_state(&paper_id, &attachment_key);
                    let text_index = self.text_index_state(&paper_id, &attachment_key);
                    // Cache bytes can be unchanged while their identity comparison is obsolete.
                    // Recheck existing original parser rows; no parser execution or rebuild is needed.
                    if !crate::fulltext::content_comparison_current(&index["contentComparison"], &text_index) {
                        self.verify_parser_pages(&paper_id, &attachment_key)?;
                    }
                    return Ok(json!({"paperId":paper_id,"attachmentKey":attachment_key,"status":"unchanged","chunks":count,"sha256":loaded.fingerprint,"warnings":loaded.resolution["warnings"]}));
                }
            }
        }
        let (chunks, stats) = build_chunks(&loaded);
        if chunks.is_empty() {
            return Err("MinerU：缓存文件可以读取，但没有解析出任何正文片段，未建立索引".into());
        }
        // Record the PDF's own page count once, so parser pages can be checked against it.
        let attachment_path = PathBuf::from(text(&loaded.resolution, "attachmentPath"));
        if self.attachment_state(&paper_id, &attachment_key)?["pageCount"].is_null() && attachment_path.is_file() {
            if let Ok(bytes) = read_capped(&attachment_path, 100 * 1024 * 1024) {
                if let Some(pages) = crate::attachments::pdf_page_count_hint(&bytes) {
                    self.merge_attachment_state(&paper_id, &attachment_key, &json!({"pageCount":pages,"pageCountSource":"pdf-structure-scan","pageCountAt":now()}))?;
                }
            }
        }
        let page_mapping = self.mineru_page_mapping(&paper_id, &attachment_key, &loaded.manifest);
        let parser = if loaded.content.is_array() { "mineru-content-list" } else { "mineru-markdown" };
        let record = json!({"indexRevision":INDEX_REVISION,"parser":parser,"chunks":chunks.len(),"stats":stats,"cacheDir":loaded.dir,"matchedBy":loaded.resolution["matchedBy"],"parsedAt":loaded.resolution["cache"]["parsedAt"],"sourceFilename":loaded.resolution["cache"]["sourceFilename"],"totalPages":loaded.manifest["totalPages"],"structureVersion":loaded.manifest["structure"]["version"],"pageMapping":page_mapping["status"],"freshness":loaded.resolution["freshness"],"libraryIdentity":loaded.resolution["libraryIdentity"],"contentVerification":loaded.resolution["contentVerification"],"sourceContentSha256":loaded.resolution["sourceContentSha256"],"warnings":loaded.resolution["warnings"],"issues":loaded.issues});
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("索引事务", e))?;
        // Rows written before attachments were tracked cannot be attributed; they are replaced.
        tx.execute("DELETE FROM chunks WHERE paper_id=?1 AND ((attachment_key=?2 AND parser_version LIKE 'mineru%') OR attachment_key='')", params![paper_id, attachment_key])
            .map_err(|e| err("索引更新", e))?;
        tx.execute("DELETE FROM index_state WHERE paper_id=?1", [&paper_id]).map_err(|e| err("旧索引状态", e))?;
        for chunk in &chunks {
            tx.execute("INSERT INTO chunks(id,paper_id,text,page,source,section,parser_version,fingerprint,attachment_key,kind,section_id,block_index,raw) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",params![format!("{paper_id}:{attachment_key}:mineru:{}",chunk.index),paper_id,chunk.text,chunk.page,source.to_string_lossy(),chunk.heading,parser,loaded.fingerprint,attachment_key,chunk.kind,chunk.section_id,chunk.index as i64,chunk.raw]).map_err(|e|err("索引写入",e))?;
        }
        tx.execute("INSERT INTO attachment_index(paper_id,attachment_key,parser,fingerprint,cache_dir,data,indexed_at) VALUES(?1,?2,'mineru',?3,?4,?5,?6) ON CONFLICT(paper_id,attachment_key,parser) DO UPDATE SET fingerprint=excluded.fingerprint,cache_dir=excluded.cache_dir,data=excluded.data,indexed_at=excluded.indexed_at",params![paper_id,attachment_key,loaded.fingerprint,loaded.dir.to_string_lossy(),record.to_string(),now()]).map_err(|e|err("索引状态",e))?;
        tx.commit().map_err(|e| err("索引事务", e))?;
        drop(db);
        let verification = self.verify_parser_pages(&paper_id, &attachment_key)?;
        Ok(json!({"paperId":paper_id,"attachmentKey":attachment_key,"status":if stored.is_some(){"reindexed"}else{"indexed"},"chunks":chunks.len(),"stats":record["stats"],"sha256":loaded.fingerprint,"source":source,"pageMapping":page_mapping,"pageVerification":verification,"warnings":loaded.resolution["warnings"],"issues":loaded.issues}))
    }

    /// Index facts for one attachment, including whether the stored index is still valid.
    pub(crate) fn mineru_index_state(&self, paper_id: &str, attachment_key: &str) -> Value {
        let Ok(db) = self.db.lock() else { return Value::Null };
        let row: Option<(String, String, String)> = db.query_row("SELECT fingerprint,data,indexed_at FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'", params![paper_id, attachment_key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok();
        let count: i64 = db.query_row("SELECT COUNT(*) FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version LIKE 'mineru%'", params![paper_id, attachment_key], |r| r.get(0)).unwrap_or(0);
        let legacy: i64 = db.query_row("SELECT COUNT(*) FROM chunks WHERE paper_id=?1 AND attachment_key=''", [paper_id], |r| r.get(0)).unwrap_or(0);
        match row {
            Some((fingerprint, data, indexed_at)) => {
                let data: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                json!({"indexed":count>0,"chunks":count,"fingerprint":fingerprint,"indexedAt":indexed_at,"parser":data["parser"],"pageMapping":data["pageMapping"],"contentComparison":data["contentComparison"],"contentVerification":data["contentVerification"],"indexRevision":data["indexRevision"],"current":data["indexRevision"]==INDEX_REVISION && count>0,"legacyChunks":legacy})
            }
            None => json!({"indexed":false,"chunks":count,"legacyChunks":legacy,"current":false}),
        }
    }
    /// Cache facts for the attachments of one paper, without parsing any cache content.
    pub(crate) fn mineru_attachment_status(&self, paper_id: &str, parent_key: &str, attachment: &Value) -> Value {
        let key = text(attachment, "key");
        let Ok(catalog) = self.mineru_catalog(false) else {
            return json!({"status":"catalog-unavailable"});
        };
        let mut entries = catalog.entries.clone();
        entries.extend(self.mineru_attachment_entries(paper_id,zotero::LISTING_REUSE).unwrap_or_default());
        if entries.is_empty() && catalog.report["effectiveRoots"].as_array().map(Vec::is_empty).unwrap_or(true) {
            return json!({"status":if catalog.report["status"]=="manual-invalid"{"root-invalid"}else{"root-missing"},"message":catalog.report["message"]});
        }
        let overridden = self.mineru_override(paper_id, key).ok().flatten();
        let automatic=if entries.iter().any(|e|e.mapping=="ok" && e.attachment_key==key) { AutoMatches::default() } else { self.mineru_auto_matches(paper_id,key,&entries,zotero::LISTING_REUSE).unwrap_or_default() };
        let declared: Vec<&CacheEntry> = entries.iter().filter(|e| e.mapping == "ok" && e.attachment_key == key).chain(automatic.matched.iter().map(|(entry,_)|entry)).collect();
        let consistent = declared.iter().filter(|e| e.parent_key.is_empty() || parent_key.is_empty() || e.parent_key == parent_key).count();
        let status = if overridden.is_some() {
            "mapped-by-user"
        } else if declared.is_empty() {
            if automatic.ambiguous.is_empty() { "no-cache" } else { "association-ambiguous" }
        } else if consistent == 0 {
            "parent-mismatch"
        } else if declared.iter().any(|e| e.markdown.is_none()) && consistent == declared.len() && declared.len() == 1 {
            "incomplete-cache"
        } else {
            "cache-found"
        };
        let chosen = overridden.as_ref().and_then(|record| entries.iter().find(|entry| json!(entry.dir) == record["cacheDir"])).or_else(|| declared.iter().copied().filter(|e|e.parent_key.is_empty() || parent_key.is_empty() || e.parent_key==parent_key).min_by(|a,b|cache_preference(a,b)));
        let mut candidates=declared.iter().map(|e|e.summary()).collect::<Vec<_>>();
        for candidate in &automatic.ambiguous { if !candidates.iter().any(|item|item["cacheDir"]==candidate["cache"]["cacheDir"]) { candidates.push(candidate["cache"].clone()); } }
        json!({"status":status,"caches":candidates.len(),"parsedAt":chosen.map(|e|e.parsed_at.clone()),"cacheDir":chosen.map(|e|json!(e.dir)),"origin":chosen.map(|e|e.origin.clone()),"candidates":candidates,"associationCandidates":automatic.ambiguous,"index":self.mineru_index_state(paper_id,key),"note":"选择首选解析后仍须核验；Agent 每轮单独记录实际使用的来源。"})
    }

    /// Overview of roots, scanned caches and stored indexes.
    pub(crate) fn mineru_inspect(&self, args: &Value) -> CoreResult<Value> {
        let catalog = self.mineru_catalog(args["rescan"] == true)?;
        let entries = &catalog.entries;
        let mapped = entries.iter().filter(|e| e.mapping == "ok").count();
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut known = std::collections::HashSet::new();
        {
            let mut stmt = db.prepare("SELECT key,data FROM attachments").map_err(|e| err("附件缓存", e))?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| err("附件缓存", e))?;
            for row in rows.flatten() {
                let data: Value = serde_json::from_str(&row.1).unwrap_or(Value::Null);
                if text(&data, "itemType") == "attachment" && data["isPdf"] != false {
                    known.insert(row.0);
                }
            }
        }
        let matched_known = known.iter().filter(|key| entries.iter().any(|e| e.mapping == "ok" && &e.attachment_key == *key)).count();
        let indexed: i64 = db.query_row("SELECT COUNT(*) FROM attachment_index WHERE parser='mineru'", [], |r| r.get(0)).unwrap_or(0);
        let chunks: i64 = db.query_row("SELECT COUNT(*) FROM chunks WHERE attachment_key!='' AND parser_version LIKE 'mineru%'", [], |r| r.get(0)).unwrap_or(0);
        let legacy: i64 = db.query_row("SELECT COUNT(*) FROM chunks WHERE attachment_key=''", [], |r| r.get(0)).unwrap_or(0);
        let last: Option<String> = db.query_row("SELECT MAX(indexed_at) FROM attachment_index WHERE parser='mineru'", [], |r| r.get(0)).unwrap_or(None);
        let overrides: i64 = db.query_row("SELECT COUNT(*) FROM mineru_overrides", [], |r| r.get(0)).unwrap_or(0);
        // Mappings the user asserted, with enough context to recognise and undo each one.
        let mut user_mappings = Vec::new();
        {
            let mut stmt = db.prepare("SELECT paper_id,attachment_key,cache_dir,data,updated_at FROM mineru_overrides ORDER BY updated_at DESC LIMIT 200").map_err(|e| err("MinerU映射", e))?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?))).map_err(|e| err("MinerU映射", e))?;
            for (paper_id, attachment_key, cache_dir, data, updated_at) in rows.flatten() {
                let data: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                let title: Option<String> = db.query_row("SELECT title FROM papers WHERE id=?1", [&paper_id], |r| r.get(0)).ok();
                let attachment: Value = db.query_row("SELECT data FROM attachments WHERE key=?1", [&attachment_key], |r| r.get::<_, String>(0)).ok().and_then(|stored| serde_json::from_str(&stored).ok()).unwrap_or(Value::Null);
                let directory = PathBuf::from(&cache_dir);
                user_mappings.push(json!({"paperId":paper_id,"paperTitle":title,"attachmentKey":attachment_key,"attachmentTitle":attachment["title"],"attachmentFilename":attachment["filename"],"cacheDir":cache_dir,"mappedAt":if text(&data,"mappedAt").is_empty(){json!(updated_at)}else{data["mappedAt"].clone()},"cacheFound":entries.iter().any(|e| e.dir == directory)}));
            }
        }
        let mut stale_indexes = 0usize;
        let mut index_parsers = std::collections::BTreeMap::<String, usize>::new();
        {
            let mut stmt = db.prepare("SELECT data FROM attachment_index WHERE parser='mineru'").map_err(|e| err("索引状态", e))?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| err("索引状态", e))?;
            for data in rows.flatten() {
                let data: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                if data["indexRevision"] != INDEX_REVISION {
                    stale_indexes += 1;
                }
                *index_parsers.entry(text(&data, "parser").to_string()).or_default() += 1;
            }
        }
        drop(db);
        let unmapped = entries.iter().filter(|e| e.mapping == "missing").map(CacheEntry::summary).take(50).collect::<Vec<_>>();
        let problems = entries.iter().filter(|e| e.mapping == "corrupt" || e.mapping == "too-large" || (e.mapping == "ok" && e.markdown.is_none())).map(CacheEntry::summary).take(50).collect::<Vec<_>>();
        let mut layouts = std::collections::BTreeMap::<&str, usize>::new();
        for entry in entries.iter() {
            *layouts.entry(entry.layout).or_default() += 1;
        }
        // What the interface needs to let the user assign a cache that names no attachment:
        // every such cache with a line of its content, since its directory name proves nothing.
        const LISTED: usize = 200;
        let unmapped_items = entries
            .iter()
            .filter(|e| e.mapping == "missing")
            .take(LISTED)
            .map(|e| {
                let mut item = e.summary();
                item["name"] = json!(e.dir.file_name().map(|n| n.to_string_lossy().into_owned()));
                item["preview"] = json!(e.markdown.as_deref().map(markdown_preview));
                if let Some(file) = &e.markdown {
                    zotero::file_facts(file, &mut item);
                }
                item["mappedTo"] = json!(user_mappings.iter().filter(|m| Path::new(text(m, "cacheDir")) == e.dir).map(|m| json!({"paperId":m["paperId"],"attachmentKey":m["attachmentKey"]})).collect::<Vec<_>>());
                item
            })
            .collect::<Vec<_>>();
        let problem_items = entries
            .iter()
            .filter_map(|e| {
                let (problem, reason) = match e.mapping {
                    "corrupt" => ("mapping-corrupt", "来源映射文件无法解析，或没有记录附件 key"),
                    "too-large" => ("mapping-too-large", "来源映射文件超过 1 MB，未读取"),
                    "ok" if e.markdown.is_none() => ("markdown-missing", "缺少解析出的 Markdown（full.md）"),
                    _ => return None,
                };
                let mut item = e.summary();
                item["name"] = json!(e.dir.file_name().map(|n| n.to_string_lossy().into_owned()));
                item["problem"] = json!(problem);
                item["reason"] = json!(reason);
                Some(item)
            })
            .take(LISTED)
            .collect::<Vec<_>>();
        let unmatched_mapped = entries.iter().filter(|e| e.mapping == "ok" && !known.contains(&e.attachment_key)).count();
        let mut per_attachment = std::collections::HashMap::<&str, usize>::new();
        let mut mapping_versions = std::collections::BTreeMap::<String, usize>::new();
        for entry in entries.iter().filter(|e| e.mapping == "ok") {
            *per_attachment.entry(entry.attachment_key.as_str()).or_default() += 1;
            let version = match &entry.mapping_version {
                Value::Null => "未记录".to_string(),
                Value::String(version) => version.clone(),
                other => other.to_string(),
            };
            *mapping_versions.entry(version).or_default() += 1;
        }
        let root_stats = catalog.report["effectiveRoots"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|root| {
                let inside: Vec<&CacheEntry> = entries.iter().filter(|e| json!(e.root) == *root).collect();
                json!({"root":root,"caches":inside.len(),"mappedCaches":inside.iter().filter(|e| e.mapping == "ok").count(),"unmappedCaches":inside.iter().filter(|e| e.mapping == "missing").count()})
            })
            .collect::<Vec<_>>();
        let mut out = json!({
            "roots":catalog.report,
            "scannedDirectories":catalog.scanned,
            "ignoredDirectories":catalog.ignored,
            "scanTruncated":catalog.truncated,
            "scanFailures":catalog.failures,
            "caches":entries.len(),
            "mappedCaches":mapped,
            "unmappedCaches":entries.iter().filter(|e|e.mapping=="missing").count(),
            "corruptMappings":entries.iter().filter(|e|e.mapping=="corrupt"||e.mapping=="too-large").count(),
            "missingFullMarkdown":entries.iter().filter(|e|e.markdown.is_none()).count(),
            "missingContentList":entries.iter().filter(|e|e.layout=="plugin"&&e.markdown.is_some()&&!e.has_content).count(),
            "missingManifest":entries.iter().filter(|e|e.layout=="plugin"&&e.markdown.is_some()&&!e.has_manifest).count(),
            "layouts":layouts,
            "beingWritten":entries.iter().filter(|e|e.write_pending).count(),
            "knownPdfAttachments":known.len(),
            "knownAttachmentsWithCache":matched_known,
            "knownAttachmentsWithoutCache":known.len()-matched_known,
            "userMappings":overrides,
            "readVerifiedAttachments":indexed,
            "indexedChunks":chunks,
            "legacyChunksWithoutAttachment":legacy,
            "lastIndexedAt":last,
            "indexRevision":INDEX_REVISION,
            "unmappedSamples":unmapped,
            "problemSamples":problems,
            "explanation":"“已知附件”指工作站已读取过的 Zotero PDF 附件。“实际读取成功”只统计已解析并建立索引的附件；目录或映射存在不等于内容可用。没有来源映射的旧缓存不会按目录编号猜测归属。"
        });
        // Added for the settings view; the fields above are unchanged.
        out["scannedAt"] = json!(catalog.scanned_at);
        out["rootStats"] = json!(root_stats);
        out["unmatchedMappedCaches"] = json!(unmatched_mapped);
        out["duplicateAttachmentCaches"] = json!(per_attachment.values().filter(|count| **count > 1).count());
        out["newestParsedAt"] = json!(entries.iter().map(|e| e.parsed_at.as_str()).filter(|at| !at.is_empty()).max());
        out["mappingVersions"] = json!(mapping_versions);
        out["staleIndexes"] = json!(stale_indexes);
        out["indexParsers"] = json!(index_parsers);
        out["unmappedItems"] = json!(unmapped_items);
        out["unmappedItemsTruncated"] = json!(entries.iter().filter(|e| e.mapping == "missing").count() > LISTED);
        out["problemItems"] = json!(problem_items);
        out["userMappingItems"] = json!(user_mappings);
        Ok(out)
    }

    /// Checks a directory as a cache root without saving it: `{path}`. The settings view
    /// uses this before the user commits to a manual root, because an invalid manual root is
    /// never replaced by an automatically discovered one.
    pub(crate) fn mineru_root_probe(&self, args: &Value) -> CoreResult<Value> {
        let raw = text(args, "path").trim();
        if raw.is_empty() {
            return Err("MinerU：请先填写或选择要检查的目录".into());
        }
        let path = PathBuf::from(raw);
        let (current, _) = self.mineru_root_report();
        let base = json!({"path":path,"exists":path.exists(),"isDirectory":path.is_dir(),"isEffective":current.iter().any(|root| canonical_key(root) == canonical_key(&path))});
        let failed = |reason: &str| {
            let mut out = base.clone();
            out["readable"] = json!(false);
            out["usable"] = json!(false);
            out["reason"] = json!(reason);
            out["message"] = json!(format!("此目录不能作为 MinerU 缓存根目录（{reason}）。保存后不会自动改用其他目录。"));
            Ok(out)
        };
        if !path.exists() {
            return failed("目录不存在");
        }
        if !path.is_dir() {
            return failed("路径不是文件夹");
        }
        let listing = match fs::read_dir(&path) {
            Ok(listing) => listing,
            Err(error) => return failed(&format!("目录不可读取：{error}")),
        };
        let (mut scanned, mut caches, mut mapped, mut unmapped, mut truncated) = (0usize, 0usize, 0usize, 0usize, false);
        for entry in listing.flatten() {
            if scanned >= SCAN_LIMIT {
                truncated = true;
                break;
            }
            scanned += 1;
            if let Some(found) = read_entry(&path, &entry.path()) {
                caches += 1;
                match found.mapping {
                    "ok" => mapped += 1,
                    "missing" => unmapped += 1,
                    _ => {}
                }
            }
        }
        let mut out = base;
        out["readable"] = json!(true);
        out["usable"] = json!(true);
        out["entries"] = json!(scanned);
        out["caches"] = json!(caches);
        out["mappedCaches"] = json!(mapped);
        out["unmappedCaches"] = json!(unmapped);
        out["scanTruncated"] = json!(truncated);
        out["message"] = json!(if caches == 0 {
            "目录可以读取，但其中没有发现 MinerU 缓存。仍可保存；保存后只使用这个目录。".to_string()
        } else {
            format!("目录可以读取，发现 {caches} 份缓存，其中 {mapped} 份带有来源映射。是否可用以“验证实际读取”的结果为准。")
        });
        Ok(out)
    }

    /// Checks existing cache provenance without opening a reader, downloading or running a parser.
    /// The receipt is tied to current PDF bytes, cache file facts and any existing text comparison.
    pub(crate) fn mineru_auto_verify(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        let paper_id = text(&paper, "id");
        let age = Duration::from_secs(u32::MAX as u64);
        let choice = self.resolve_attachment_within(paper_id, text(args, "attachmentKey"), age)?;
        if choice["status"] != "resolved" {
            return Ok(json!({"paperId":paper_id,"status":if choice["status"]=="ambiguous"{"needs-choice"}else{"unavailable"},"stage":choice["status"],"usable":false,"message":choice["message"],"candidates":choice["candidates"]}));
        }
        let key = text(&choice["attachment"], "key");
        let source = self.source_check(&json!({"paperId":paper_id,"attachmentKey":key,"forceHash":false,"refresh":false}))?;
        if source["usable"] != true {
            return Ok(json!({"paperId":paper_id,"attachmentKey":key,"status":"unavailable","usable":false,"message":source["message"],"source":source}));
        }
        let resolution = self.mineru_resolve_within(paper_id, key, age)?;
        if resolution["status"] != "matched" {
            let pdf_available = self.text_index_state(paper_id,key)["indexed"] == true && self.text_index_state(paper_id,key)["current"] == true;
            return Ok(json!({"paperId":paper_id,"attachmentKey":key,"status":"unverified","stage":resolution["status"],"usable":false,"pdfAvailable":pdf_available,"message":if pdf_available {format!("{}；Agent 可直接使用当前 PDF 正文。",text(&resolution,"message"))}else{text(&resolution,"message").to_string()},"resolution":resolution,"source":source}));
        }
        let directory = PathBuf::from(text(&resolution, "cacheDir"));
        let mut files = Vec::new();
        for name in ["_llm_source.json", "full.md", "content_list.json", "manifest.json"] {
            let path = if name == "full.md" { PathBuf::from(text(&resolution, "markdownPath")) } else { directory.join(name) };
            let facts = fs::metadata(&path).ok().map(|metadata| json!({"bytes":metadata.len(),"modified":metadata.modified().ok().and_then(|time|time.duration_since(std::time::UNIX_EPOCH).ok()).map(|time|time.as_nanos().to_string())}));
            files.push(json!({"path":path,"facts":facts}));
        }
        let state = self.attachment_state(paper_id, key)?;
        let text_index = self.text_index_state(paper_id, key);
        let stamp = hash(json!({"verificationRevision":AUTO_VERIFICATION_REVISION,"contentComparisonRevision":crate::fulltext::CONTENT_COMPARISON_REVISION,"source":source["snapshot"]["contentSha256"],"library":source["snapshot"]["libraryIdentity"],"directory":directory,"verification":resolution["contentVerification"],"files":files,"textIndex":text_index}).to_string().as_bytes());
        let previous = &state["mineruAutoVerification"];
        let index = self.mineru_index_state(paper_id, key);
        if previous["stamp"] == stamp && previous["result"].is_object() && previous["result"]["verificationRevision"]==AUTO_VERIFICATION_REVISION && index["indexed"]==true && index["current"]==true && crate::fulltext::content_comparison_current(&index["contentComparison"], &text_index) {
            let mut reused = previous["result"].clone();
            reused["reused"] = json!(true);
            return Ok(reused);
        }
        let selected = self.mineru_load_within(paper_id, key, age)?;
        if selected.dir != directory { return Err("首选解析已变化，请核验当前首选。".into()); }
        let indexed = self.mineru_index(&json!({"paperId":paper_id,"attachmentKey":key}))?;
        let current = self.mineru_load_within(paper_id, key, age)?;
        if current.dir != directory || current.fingerprint != selected.fingerprint || self.mineru_index_state(paper_id,key)["fingerprint"] != selected.fingerprint {
            return Err("核验期间首选解析或文件内容已变化，请重新核验当前首选。".into());
        }
        let trust = self.page_trust(paper_id, key);
        let usable = trust["contentVerified"] == true && indexed["chunks"].as_u64().unwrap_or(0) > 0;
        let warnings: Vec<_> = resolution["warnings"].as_array().into_iter().flatten().filter(|warning| !usable || warning["code"] != "content-version-unverified").cloned().collect();
        let result = json!({"paperId":paper_id,"attachmentKey":key,"status":if usable{"verified"}else{"unverified"},"usable":usable,"reused":false,"verifiedAt":now(),"chunks":indexed["chunks"],"indexCurrent":true,"source":source,"resolution":resolution,"cache":resolution["cache"],"cacheDir":directory,"parsedAt":resolution["cache"]["parsedAt"],"origin":resolution["cache"]["origin"],"index":self.mineru_index_state(paper_id,key),"pageVerification":trust,"message":if usable{"解析结果已核验与当前 PDF 正文一致；本轮 Agent 是否使用以发送后的资料记录为准。"}else if text_index["indexed"]==true && text_index["current"]==true{"解析结果缺少可靠的内容一致性证据，未供给 Agent；当前 PDF 正文可直接用于下一问。"}else{"解析结果缺少可靠的内容一致性证据，未供给 Agent；PDF 正文也尚不可用，将按实际情况使用摘要。"},"warnings":warnings,"checks":[{"name":"当前 PDF 内容","ok":source["usable"]==true},{"name":"已有缓存归属","ok":true},{"name":"缓存与当前 PDF 内容对应","ok":usable}]});
        let mut result = result;
        result["verificationRevision"] = json!(AUTO_VERIFICATION_REVISION);
        result["pdfAvailable"] = json!(text_index["indexed"] == true && text_index["current"] == true);
        self.merge_attachment_state(paper_id, key, &json!({"mineruAutoVerification":{"stamp":stamp,"result":result}}))?;
        Ok(result)
    }

    /// Proves, for one attachment, that the cache can actually be parsed into usable passages.
    pub(crate) fn mineru_validate(&self, args: &Value) -> CoreResult<Value> {
        self.mineru_validate_within(args, zotero::LISTING_REUSE)
    }
    /// As `mineru_validate`; see `mineru_resolve_within` for `listing_age`. Diagnostics checks
    /// the attachments the workbench already knows and passes a long window, so that reading
    /// a cache does not wait for a Zotero that is not running.
    pub(crate) fn mineru_validate_within(&self, args: &Value, listing_age: Duration) -> CoreResult<Value> {
        let paper_id = text(args, "paperId");
        let resolution = self.mineru_resolve_within(paper_id, text(args, "attachmentKey"), listing_age)?;
        let mut checks = vec![json!({"name":"缓存根目录","ok":!matches!(text(&resolution,"status"),"root-invalid"|"root-missing"),"detail":self.mineru_root_report().1["effectiveRoots"]})];
        if resolution["status"] != "matched" {
            checks.push(json!({"name":"附件与缓存匹配","ok":false,"detail":resolution["message"]}));
            return Ok(json!({"status":"failed","stage":resolution["status"],"message":resolution["message"],"resolution":resolution,"checks":checks,"usable":false}));
        }
        checks.push(json!({"name":"附件与缓存匹配","ok":true,"detail":format!("附件 {} ← {}（依据：{}）", text(&resolution,"attachmentKey"), text(&resolution,"cacheDir"), text(&resolution,"matchedBy"))}));
        let loaded = match self.mineru_load_within(paper_id, text(&resolution, "attachmentKey"), listing_age) {
            Ok(loaded) => loaded,
            Err(error) => {
                checks.push(json!({"name":"读取解析文件","ok":false,"detail":error}));
                return Ok(json!({"status":"failed","stage":"read","message":error,"resolution":resolution,"checks":checks,"usable":false}));
            }
        };
        checks.push(json!({"name":"读取解析文件","ok":true,"detail":format!("{} {} 字符；附属文件问题 {} 项", loaded.markdown_path.file_name().map(|n|n.to_string_lossy().into_owned()).unwrap_or_default(), loaded.markdown.chars().count(), loaded.issues.len())}));
        let (chunks, stats) = build_chunks(&loaded);
        let usable = !chunks.is_empty();
        checks.push(json!({"name":"解析为正文片段","ok":usable,"detail":stats}));
        let paper = text(&resolution, "paperId");
        let key = text(&resolution, "attachmentKey");
        let page_mapping = self.mineru_page_mapping(paper, key, &loaded.manifest);
        checks.push(json!({"name":"页码映射","ok":page_mapping["status"]!="page-count-mismatch","detail":page_mapping}));
        let index = self.mineru_index_state(paper, key);
        let current = index["fingerprint"] == loaded.fingerprint && index["chunks"].as_i64().unwrap_or(0) > 0;
        checks.push(json!({"name":"索引与缓存一致","ok":current,"detail":if current{"索引与当前缓存内容一致"}else if index["indexed"]==true{"缓存或来源映射已变化，旧索引已失效，需要重建"}else{"尚未建立索引"}}));
        let samples = chunks.iter().filter(|c| c.kind == "text").take(2).map(|c| json!({"page":c.page,"section":c.heading,"excerpt":c.text.chars().take(220).collect::<String>()})).collect::<Vec<_>>();
        Ok(json!({"status":if usable{"verified"}else{"failed"},"stage":if usable{"parsed"}else{"parse"},"usable":usable,"message":if usable{format!("已实际读取并解析出 {} 个片段", chunks.len())}else{"缓存文件存在，但没有解析出任何正文片段".to_string()},"paperId":paper,"attachmentKey":key,"cacheDir":loaded.dir,"fingerprint":loaded.fingerprint,"chunks":chunks.len(),"stats":stats,"sections":loaded.sections.len(),"pageMapping":page_mapping,"indexCurrent":current,"index":index,"warnings":resolution["warnings"],"issues":loaded.issues,"samples":samples,"checks":checks,"verifiedAt":now()}))
    }
}

/// Removes the passages and the index record of an attachment when they were built from a
/// cache the user assigned by hand (`matchedBy: manual-override`), unless that cache is
/// `keep`. They were attributed on the user's word alone; once the word is withdrawn or
/// given to another cache they must not stay attributed to the attachment. An index built
/// from a cache the plugin recorded for the attachment is never touched here.
/// Returns the number of passages removed, or `None` when nothing was withdrawn.
fn withdraw_asserted_index(db: &rusqlite::Connection, paper_id: &str, attachment_key: &str, keep: Option<&Path>) -> CoreResult<Option<usize>> {
    let stored: Option<String> = db
        .query_row("SELECT data FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'", params![paper_id, attachment_key], |r| r.get(0))
        .ok();
    let Some(record) = stored.and_then(|data| serde_json::from_str::<Value>(&data).ok()) else { return Ok(None) };
    if record["matchedBy"] != "manual-override" || keep.is_some_and(|dir| Path::new(text(&record, "cacheDir")) == dir) {
        return Ok(None);
    }
    let removed = db
        .execute("DELETE FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version LIKE 'mineru%'", params![paper_id, attachment_key])
        .map_err(|e| err("MinerU映射", e))?;
    db.execute("DELETE FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'", params![paper_id, attachment_key])
        .map_err(|e| err("MinerU映射", e))?;
    Ok(Some(removed))
}
fn canonical_key(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .trim_start_matches("\\\\?\\")
        .replace('\\', "/")
        .to_lowercase()
}
fn normalised_filename(name: &str) -> String {
    name.trim().to_lowercase()
}
fn read_capped(path: &Path, cap: u64) -> Result<Vec<u8>, String> {
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > cap {
        return Err(format!("文件超过 {} MB 限制", cap / 1024 / 1024));
    }
    fs::read(path).map_err(|e| e.to_string())
}
#[derive(Debug)]
struct ParseZip {
    markdown: Vec<u8>,
    markdown_file: String,
    optional: std::collections::BTreeMap<String, Vec<u8>>,
}
/// Read in memory: paths are validated and no archive entry is extracted to a source directory.
fn read_parse_zip(path: &Path) -> CoreResult<ParseZip> {
    use std::io::{Cursor, Read};
    let bytes = read_capped(path, 100 * 1024 * 1024)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| err("MinerU ZIP", e))?;
    if archive.len() > 4000 { return Err("MinerU ZIP 条目过多。".into()); }
    let mut files = std::collections::BTreeMap::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| err("MinerU ZIP", e))?;
        let name = entry.name().map_err(|e| err("MinerU ZIP 文件名", e))?.replace('\\', "/");
        if name.starts_with('/') || name.contains(':') || name.split('/').any(|part| part == "..") { return Err("MinerU ZIP 含不安全路径。".into()); }
        if entry.unix_mode().is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000 | 0o040000)) { return Err("MinerU ZIP 含特殊文件。".into()); }
        if entry.is_dir() { continue; }
        total = total.saturating_add(entry.size());
        if total > 250 * 1024 * 1024 { return Err("MinerU ZIP 展开内容超过限制。".into()); }
        let filename = name.rsplit('/').next().unwrap_or("");
        if !name.to_lowercase().ends_with(".md") && !["_llm_source.json", "manifest.json", "content_list.json"].contains(&filename) { continue; }
        let cap = if name.to_lowercase().ends_with(".md") { MAX_MARKDOWN } else { MAX_JSON };
        if entry.size() > cap { return Err("MinerU ZIP 解析文件超过限制。".into()); }
        let mut body = Vec::new(); entry.by_ref().take(cap + 1).read_to_end(&mut body).map_err(|e| err("MinerU ZIP 读取", e))?;
        if body.len() as u64 > cap || files.insert(name, body).is_some() { return Err("MinerU ZIP 文件重复或超过限制。".into()); }
    }
    let markdowns: Vec<_> = files.keys().filter(|name| name.to_lowercase().ends_with(".md")).cloned().collect();
    let preferred: Vec<_> = markdowns.iter().filter(|name| ["full.md", "_content.md"].contains(&name.rsplit('/').next().unwrap_or(""))).cloned().collect();
    let selected = if preferred.len() == 1 { preferred[0].clone() } else if markdowns.len() == 1 { markdowns[0].clone() } else { return Err("MinerU ZIP 有多份正文或缺少 Markdown，无法可靠选择。".into()); };
    let prefix = selected.rsplit_once('/').map(|(prefix, _)| format!("{prefix}/")).unwrap_or_default();
    let optional = ["_llm_source.json", "manifest.json", "content_list.json"].iter().filter_map(|name| files.get(&format!("{prefix}{name}")).cloned().map(|body| (name.to_string(), body))).collect();
    Ok(ParseZip { markdown: files.remove(&selected).unwrap_or_default(), markdown_file: selected, optional })
}

#[cfg(test)]
mod feedback_zip_tests {
    use super::*;
    use std::io::{Cursor, Write};
    fn write_zip(path:&Path, names:&[&str]) {
        let mut archive=zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in names { archive.start_file(*name,zip::write::SimpleFileOptions::default()).unwrap(); archive.write_all(b"A sufficiently long parsed body paragraph for a controlled ZIP test.").unwrap(); }
        fs::write(path,archive.finish().unwrap().into_inner()).unwrap();
    }
    #[test]
    fn zip_requires_one_main_body_and_never_extracts_source_files() {
        let dir=tempfile::tempdir().unwrap(); let path=dir.path().join("parse.zip");
        write_zip(&path,&["paper/full.md"]);
        let result=read_parse_zip(&path).unwrap(); assert!(!result.markdown.is_empty());
        assert_eq!(read_entry(dir.path(),&path).unwrap().layout,"zip-file"); assert!(!dir.path().join("paper").exists());
        write_zip(&path,&["a/full.md","b/full.md"]); assert!(read_parse_zip(&path).unwrap_err().contains("多份正文"));
        write_zip(&path,&["../full.md"]); assert!(read_parse_zip(&path).unwrap_err().contains("不安全路径"));
    }
}
/// The first line of text of a parsed document. It only helps a person recognise a cache
/// that names no attachment; it is never used to decide what a cache belongs to.
fn markdown_preview(path: &Path) -> String {
    use std::io::Read;
    let mut head = Vec::new();
    if let Ok(file) = fs::File::open(path) {
        let _ = file.take(4096).read_to_end(&mut head);
    }
    let content = String::from_utf8_lossy(&head);
    content
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| clean_inline(line.trim().trim_start_matches('#').trim()))
        .find(|line| line.chars().count() >= 3)
        .map(|line| line.chars().take(120).collect())
        .unwrap_or_default()
}
/// Describes one entry of a cache root, or `None` when it is not a parse result.
fn read_entry(root: &Path, path: &Path) -> Option<CacheEntry> {
    let mut entry = CacheEntry {
        dir: path.to_path_buf(),
        root: root.to_path_buf(),
        attachment_key: String::new(),
        parent_key: String::new(),
        attachment_id: Value::Null,
        source_filename: String::new(),
        parsed_at: String::new(),
        mapping_version: Value::Null,
        library_identity: String::new(),
        server_id: String::new(),
        content_sha256: String::new(),
        mapping: "missing",
        markdown: None,
        archive_markdown: None,
        layout: "plugin",
        origin: String::new(),
        write_pending: false,
        has_content: false,
        has_manifest: false,
    };
    let is_markdown = |p: &Path| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md"));
    if path.is_file() {
        if path.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("zip")) {
            let files = read_parse_zip(path).ok()?;
            entry.layout = "zip-file"; entry.markdown = Some(path.to_path_buf());
            entry.archive_markdown = Some(files.markdown_file.clone());
            entry.has_content = files.optional.contains_key("content_list.json");
            entry.has_manifest = files.optional.contains_key("manifest.json");
            if let Some(mapping) = files.optional.get("_llm_source.json").and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok()) {
                entry.attachment_key = text(&mapping, "attachmentKey").into(); entry.parent_key = text(&mapping, "parentItemKey").into();
                entry.source_filename = text(&mapping, "sourceFilename").into(); entry.parsed_at = text(&mapping, "parsedAt").into();
                entry.library_identity = text(&mapping, "libraryIdentity").into(); entry.server_id = text(&mapping, "serverId").into();
                entry.content_sha256 = ["contentSha256", "sourceSha256", "pdfSha256"].iter().map(|key| text(&mapping,key)).find(|value| crate::sources::valid_sha256(value)).unwrap_or("").to_lowercase();
                entry.mapping = if zotero::valid_key(&entry.attachment_key) { "ok" } else { "corrupt" };
            }
            return Some(entry);
        }
        // Oldest plugin layout: `<id>.md` next to the directories. Nothing says which
        // attachment it belongs to, so it is only usable through an explicit mapping.
        if !is_markdown(path) {
            return None;
        }
        entry.layout = "legacy-file";
        entry.markdown = Some(path.to_path_buf());
        return Some(entry);
    }
    let source = path.join("_llm_source.json");
    let full = path.join("full.md");
    let legacy = path.join("_content.md");
    let has_source = source.is_file();
    if full.is_file() || legacy.is_file() {
        entry.markdown = Some(if full.is_file() { full } else { legacy });
        // Written before the plugin recorded which attachment a cache belongs to.
        if !has_source {
            entry.layout = "legacy-directory";
        }
    } else if !has_source {
        // A directory holding exactly one Markdown file (other tools name it after the title).
        let mut found = fs::read_dir(path).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_markdown(p));
        let only = found.next()?;
        if found.next().is_some() {
            return None;
        }
        entry.layout = "markdown-directory";
        entry.markdown = Some(only);
    }
    entry.write_pending = path.join("_llm_write_pending.json").is_file();
    entry.has_content = path.join("content_list.json").is_file();
    entry.has_manifest = path.join("manifest.json").is_file();
    if has_source {
        entry.mapping = match fs::metadata(&source) {
            Ok(meta) if meta.len() > 1024 * 1024 => "too-large",
            _ => match fs::read(&source).ok().and_then(|bytes| serde_json::from_slice::<Value>(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes)).ok()) {
                Some(mapping) if mapping.is_object() => {
                    entry.attachment_key = text(&mapping, "attachmentKey").to_string();
                    entry.parent_key = text(&mapping, "parentItemKey").to_string();
                    entry.attachment_id = mapping["attachmentId"].clone();
                    entry.source_filename = text(&mapping, "sourceFilename").to_string();
                    entry.parsed_at = text(&mapping, "parsedAt").to_string();
                    entry.origin = text(&mapping, "origin").to_string();
                    entry.mapping_version = mapping["version"].clone();
                    entry.library_identity = text(&mapping,"libraryIdentity").to_string();
                    entry.server_id = ["serverId","zoteroServerId"].iter().map(|field|text(&mapping,field)).find(|value|!value.is_empty()).unwrap_or("").to_string();
                    entry.content_sha256 = ["contentSha256","sourceSha256","pdfSha256"].iter().map(|field|text(&mapping,field)).find(|value|crate::sources::valid_sha256(value)).unwrap_or("").to_lowercase();
                    // A mapping without an attachment key cannot identify an attachment.
                    if zotero::valid_key(&entry.attachment_key) { "ok" } else { "corrupt" }
                }
                _ => "corrupt",
            },
        };
    }
    Some(entry)
}

/// Removes parser markup that splits words (`<sub>p</sub>rediction`) so search and quote
/// matching work on readable text. The untouched parser output is kept separately.
pub(crate) fn clean_inline(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let lower: String = tail.chars().take(8).collect::<String>().to_ascii_lowercase();
        let tag = ["<sub>", "</sub>", "<sup>", "</sup>", "<br>", "<br/>", "<i>", "</i>", "<b>", "</b>"].iter().find(|t| lower.starts_with(**t));
        match tag {
            Some(tag) => {
                if tag.starts_with("<br") {
                    out.push(' ');
                }
                rest = &tail[tag.len()..];
            }
            None => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn table_text(html: &str) -> String {
    // Table bodies are HTML; reuse the note converter so cells become plain, searchable text.
    html_notes::note_from_html(html).text.replace('\t', " | ")
}
fn strings(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
        _ => String::new(),
    }
}
/// `manifest.json` offsets are JavaScript string indices, i.e. UTF-16 code units.
pub(crate) fn slice_utf16(text: &str, start: usize, end: usize) -> String {
    let mut out = String::new();
    let mut position = 0;
    for c in text.chars() {
        if position >= end {
            break;
        }
        if position >= start {
            out.push(c);
        }
        position += c.len_utf16();
    }
    out
}
fn split_long(body: &str) -> Vec<String> {
    if body.chars().count() <= MAX_CHUNK_CHARS {
        return vec![body.to_string()];
    }
    let mut parts = Vec::new();
    let mut current = String::new();
    for sentence in body.split_inclusive(['.', '。', '；', ';', '\n']) {
        if current.chars().count() + sentence.chars().count() > MAX_CHUNK_CHARS && !current.is_empty() {
            parts.push(std::mem::take(&mut current));
        }
        if sentence.chars().count() > MAX_CHUNK_CHARS {
            let chars: Vec<char> = sentence.chars().collect();
            for piece in chars.chunks(MAX_CHUNK_CHARS) {
                parts.push(piece.iter().collect());
            }
        } else {
            current.push_str(sentence);
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}

/// Turns a loaded cache into passages. Pages come only from the parser's own page index.
fn read_association_body(entry: &CacheEntry) -> CoreResult<Vec<String>> {
    let path=entry.markdown.as_ref().ok_or("解析文件缺失")?;
    let archive=if entry.layout=="zip-file" { Some(read_parse_zip(path)?) } else { None };
    let markdown=if let Some(archive)=&archive { archive.markdown.clone() } else { read_capped(path,MAX_MARKDOWN)? };
    let content=if let Some(archive)=&archive { archive.optional.get("content_list.json").cloned().unwrap_or_default() } else { fs::read(entry.dir.join("content_list.json")).unwrap_or_default() };
    let loaded=Loaded{resolution:Value::Null,dir:entry.dir.clone(),markdown_path:path.clone(),markdown:String::from_utf8(markdown).map_err(|e|err("解析正文编码",e))?,manifest:Value::Null,content:serde_json::from_slice(&content).unwrap_or(Value::Null),fingerprint:String::new(),sections:Vec::new(),issues:Vec::new()};
    Ok(build_chunks(&loaded).0.into_iter().filter(|chunk|crate::fulltext::is_identity_body(chunk.raw.as_deref().unwrap_or(&chunk.text),&chunk.kind,&chunk.heading)).map(|chunk|chunk.raw.unwrap_or(chunk.text)).collect())
}
pub(crate) fn build_chunks(loaded: &Loaded) -> (Vec<Chunk>, Value) {
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut kinds = std::collections::BTreeMap::<String, usize>::new();
    let mut skipped = 0usize;
    let mut push = |chunks: &mut Vec<Chunk>, raw: String, page: Option<i64>, kind: &str, heading: &str, section_id: &str| {
        for part in split_long(raw.trim()) {
            let cleaned = clean_inline(&part);
            if cleaned.is_empty() {
                continue;
            }
            *kinds.entry(kind.to_string()).or_default() += 1;
            let index = chunks.len();
            chunks.push(Chunk {
                index,
                raw: if cleaned == part.trim() { None } else { Some(part.trim().to_string()) },
                text: cleaned,
                page,
                kind: kind.to_string(),
                heading: heading.to_string(),
                section_id: section_id.to_string(),
            });
        }
    };
    let section_headings: Vec<(String, String)> = loaded.sections.iter().map(|s| (text(s, "sectionId").to_string(), text(s, "heading").to_lowercase())).collect();
    let mut method = "content-list";
    if let Some(blocks) = loaded.content.as_array() {
        let mut heading = String::new();
        let mut section_id = String::new();
        let mut cursor = 0usize;
        for block in blocks {
            let kind = text(block, "type");
            let page = block["page_idx"].as_i64().filter(|p| *p >= 0).map(|p| p + 1);
            match kind {
                // Running headers, footers and page numbers repeat on every page and are not content.
                "header" | "footer" | "page_number" | "aside_text" => skipped += 1,
                "text" | "title" if block["text_level"].as_i64().is_some_and(|l| l > 0) || kind == "title" => {
                    heading = clean_inline(text(block, "text"));
                    let lower = heading.to_lowercase();
                    if let Some(offset) = section_headings.iter().skip(cursor).position(|(_, h)| *h == lower) {
                        cursor += offset;
                        section_id = section_headings[cursor].0.clone();
                        cursor += 1;
                    } else {
                        section_id = format!("h{}", chunks.len());
                    }
                }
                "text" => push(&mut chunks, text(block, "text").to_string(), page, "text", &heading, &section_id),
                "equation" => push(&mut chunks, text(block, "text").to_string(), page, "equation", &heading, &section_id),
                "table" => {
                    let body = format!("{}\n{}\n{}", strings(&block["table_caption"]), table_text(text(block, "table_body")), strings(&block["table_footnote"]));
                    push(&mut chunks, body, page, "table", &heading, &section_id)
                }
                "image" | "chart" => {
                    let caption_key = if kind == "chart" && block.get("chart_caption").is_some() { "chart_caption" } else { "image_caption" };
                    let footnote_key = if kind == "chart" && block.get("chart_footnote").is_some() { "chart_footnote" } else { "image_footnote" };
                    let body = format!("{} {} {}", strings(&block[caption_key]), strings(&block[footnote_key]), strings(&block["content"]));
                    push(&mut chunks, body, page, "figure", &heading, &section_id)
                }
                "code" => {
                    let body = format!("{}\n{}", strings(&block["code_caption"]), ["code_body", "text", "content"].iter().map(|k| strings(&block[*k])).find(|s| !s.is_empty()).unwrap_or_default());
                    push(&mut chunks, body, page, "code", &heading, &section_id)
                }
                "list" => push(&mut chunks, format!("{} {}", strings(&block["list_items"]), strings(&block["text"])), page, "text", &heading, &section_id),
                "ref_text" => push(&mut chunks, text(block, "text").to_string(), page, "reference", &heading, &section_id),
                "page_footnote" => push(&mut chunks, text(block, "text").to_string(), page, "footnote", &heading, &section_id),
                other => {
                    let body = strings(&block["text"]);
                    if body.trim().is_empty() {
                        skipped += 1;
                    } else {
                        push(&mut chunks, body, page, if other.is_empty() { "text" } else { other }, &heading, &section_id)
                    }
                }
            }
        }
    }
    if chunks.is_empty() && !loaded.sections.is_empty() {
        // No block list: use the section structure. Pages inside a section are not known.
        method = "manifest-sections";
        for section in &loaded.sections {
            let (Some(start), Some(end)) = (section["charStart"].as_u64(), section["charEnd"].as_u64()) else { continue };
            let body = slice_utf16(&loaded.markdown, start as usize, end as usize);
            for paragraph in body.split("\n\n").filter(|p| !p.trim().is_empty()) {
                if paragraph.trim_start().starts_with('#') {
                    continue;
                }
                push(&mut chunks, paragraph.to_string(), None, "markdown-block", text(section, "heading"), text(section, "sectionId"));
            }
        }
    }
    if chunks.is_empty() {
        method = "markdown-paragraphs";
        let mut heading = String::new();
        let mut section = 0usize;
        for paragraph in loaded.markdown.split("\n\n").filter(|p| !p.trim().is_empty()) {
            let trimmed = paragraph.trim();
            if trimmed.starts_with('#') {
                heading = clean_inline(trimmed.trim_start_matches('#'));
                section += 1;
                continue;
            }
            push(&mut chunks, trimmed.to_string(), None, "markdown-block", &heading, &format!("m{section}"));
        }
    }
    let with_page = chunks.iter().filter(|c| c.page.is_some()).count();
    let pages: Vec<i64> = chunks.iter().filter_map(|c| c.page).collect();
    let stats = json!({"method":method,"chunks":chunks.len(),"kinds":kinds,"skippedBlocks":skipped,"chunksWithParserPage":with_page,"chunksWithoutPage":chunks.len()-with_page,"parserPageRange":if pages.is_empty(){Value::Null}else{json!([pages.iter().min(),pages.iter().max()])},"sectionsInManifest":loaded.sections.len()});
    (chunks, stats)
}
