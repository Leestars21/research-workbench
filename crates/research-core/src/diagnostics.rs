//! Connection diagnostics in terms a user can act on: what works, what does not, the likely
//! cause and how to fix it. Technical detail stays available but secondary.
//!
//! A check is only "verified" when the thing itself was exercised: a directory that exists
//! is not a readable MinerU cache, and a protocol handshake is not a working model.
//!
//! `diagnostics.run` reports eight checks. Each has one of four statuses and a `code` that
//! names the exact situation; the wording, causes and repair steps are chosen by the
//! interface from that code.
//!
//! - `verified`: the thing was exercised just now (or, for an API service, by a recent
//!   `providers.test`) and answered with real content.
//! - `partial`: part of it was exercised successfully and part was not.
//! - `not-run`: nothing was there to exercise, or the user has not triggered the test yet.
//! - `failed`: it was exercised, or its configuration was read, and it does not work.
//!
//! The agent connection lives in the desktop shell; Core cannot see it. The `models` check
//! therefore covers the API services only, and the interface adds the agent state to it.
//!
//! Every request to Zotero made here is a GET. Nothing in a result contains a key.

mod redaction;
#[cfg(test)]
mod tests;

pub(crate) use redaction::{sanitize, scrub};

use crate::{attachments, mineru, now, providers, text, Core, CoreResult};
use rusqlite::TransactionBehavior;
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Tables owned by this module. Additive and idempotent; see `MODULE_SCHEMAS` in lib.rs.
pub(crate) const SCHEMA: &str = "";

/// The checks of the default view, in display order.
const CHECKS: [&str; 8] = ["zotero", "attachments", "mineru", "models", "translate", "index", "database", "paths"];
/// Attachment files opened by one run, and the time one run spends opening them.
const FILE_READ_LIMIT: usize = 500;
const FILE_READ_BUDGET: Duration = Duration::from_secs(4);
/// The MinerU check reads caches of attachments the workbench already knows. It uses the
/// attachment lists as they are stored, however old: whether Zotero answers is a separate
/// check, and waiting for a Zotero that is not running would only delay this one.
const KNOWN_LISTINGS: Duration = Duration::from_secs(100 * 365 * 24 * 3600);

/// What a run did, step by step: the request stages of the technical view.
struct Trace {
    started: Instant,
    steps: Vec<Value>,
}
impl Trace {
    fn step(&mut self, check: &str, stage: &str, ok: bool, detail: impl Into<Value>) {
        self.steps.push(json!({"check":check,"stage":stage,"ok":ok,"detail":detail.into(),"atMs":self.started.elapsed().as_millis() as u64}));
    }
}
struct Outcome {
    status: &'static str,
    code: &'static str,
    facts: Value,
}
fn outcome(status: &'static str, code: &'static str, facts: Value) -> Outcome {
    Outcome { status, code, facts }
}

enum FileProbe {
    Readable,
    /// No local path is known for the attachment.
    Unresolved,
    Missing,
    /// A cloud placeholder: opening it would download the file, so it is not opened.
    CloudOnly,
    Unreadable(String),
}
#[cfg(windows)]
fn cloud_placeholder(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // OFFLINE, RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS
    meta.file_attributes() & (0x0000_1000 | 0x0004_0000 | 0x0040_0000) != 0
}
#[cfg(not(windows))]
fn cloud_placeholder(_: &fs::Metadata) -> bool {
    false
}
/// Opens the file and reads its first bytes. Existence alone is not counted as readable.
fn probe_pdf(path: Option<&Path>) -> FileProbe {
    let Some(path) = path else { return FileProbe::Unresolved };
    let meta = match fs::metadata(path) {
        Ok(meta) if meta.is_file() => meta,
        _ => return FileProbe::Missing,
    };
    if cloud_placeholder(&meta) {
        return FileProbe::CloudOnly;
    }
    let mut header = [0u8; 5];
    match fs::File::open(path).and_then(|mut file| file.read_exact(&mut header)) {
        Ok(()) if &header == b"%PDF-" => FileProbe::Readable,
        Ok(()) => FileProbe::Unreadable("文件头不是 PDF".into()),
        Err(error) => FileProbe::Unreadable(error.to_string()),
    }
}
/// Creates, writes and removes a small file: the only proof that a directory can be written.
fn probe_directory(directory: &Path) -> Result<(), String> {
    if !directory.exists() {
        return Err("目录不存在".into());
    }
    if !directory.is_dir() {
        return Err("路径不是文件夹".into());
    }
    let file = directory.join(format!(".rwb-diagnostics-{}-{}.tmp", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()));
    let written = fs::OpenOptions::new().write(true).create_new(true).open(&file).and_then(|mut handle| handle.write_all(b"probe"));
    let removed = fs::remove_file(&file);
    written.map_err(|error| format!("无法写入：{error}"))?;
    removed.map_err(|error| format!("写入成功，但无法删除检测文件：{error}"))
}
/// Words of a passage that the full-text index must be able to find again.
fn probe_tokens(passage: &str) -> Vec<String> {
    let words: Vec<&str> = passage.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let mut chosen: Vec<String> = words.iter().filter(|word| word.len() >= 4 && word.chars().all(|c| c.is_ascii_alphanumeric()) && word.chars().any(|c| c.is_ascii_alphabetic())).take(3).map(|word| word.to_string()).collect();
    if chosen.is_empty() {
        chosen = words.iter().filter(|word| word.chars().count() >= 2).take(3).map(|word| word.to_string()).collect();
    }
    chosen
}
/// How far one API service has been proven to work. `verified` needs a recent real request.
fn service_state(provider: &Value) -> (&'static str, &'static str) {
    if provider["ready"] != true {
        return ("not-run", "incomplete");
    }
    let test = &provider["lastTest"];
    if !test.is_object() {
        ("not-run", "not-tested")
    } else if test["fresh"] != true {
        ("not-run", "test-stale")
    } else if test["status"] == "ok" {
        ("verified", "tested-ok")
    } else {
        ("failed", "test-failed")
    }
}
/// What diagnostics says about one API service. The address is reduced to its host.
fn service_summary(provider: &Value) -> Value {
    let (state, code) = service_state(provider);
    let host = providers::base_url(provider).ok().and_then(|url| url.host_str().map(|host| match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    }));
    json!({"id":provider["id"],"name":provider["name"],"type":provider["type"],"builtin":provider["builtin"],"capabilities":provider["capabilities"],"ready":provider["ready"],"missing":provider["missing"],"keyRequired":provider["keyRequired"],"hasKey":provider["hasKey"],"defaultModel":provider["defaultModel"],"fallbackModel":provider["fallbackModel"],"host":host,"state":state,"code":code,"lastTest":provider["lastTest"]})
}
/// A proxy setting reduced to scheme, host and port: the value may carry a password.
fn proxy_summary(value: &str) -> Value {
    if value.trim().is_empty() {
        return Value::Null;
    }
    match url::Url::parse(value.trim()) {
        Ok(parsed) => json!(format!("{}://{}{}", parsed.scheme(), parsed.host_str().unwrap_or("?"), parsed.port().map(|port| format!(":{port}")).unwrap_or_default())),
        Err(_) => json!("已设置（格式未识别，未显示）"),
    }
}
fn proxy_endpoint(name: &str) -> Value {
    proxy_summary(&std::env::var(name).or_else(|_| std::env::var(name.to_lowercase())).unwrap_or_default())
}

impl Core {
    /// Operations of this module. Returns `None` for anything it does not own.
    pub(crate) fn diagnostics_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "diagnostics.run" => self.diagnostics_run(args),
            "diagnostics.repair" => self.diagnostics_repair(args),
            // Checks a directory as a MinerU cache root without saving it (see mineru.rs).
            "mineru.root.probe" => self.mineru_root_probe(args),
            _ => return None,
        })
    }

    /// Runs the checks and returns facts, never advice.
    ///
    /// `{only?: [check id], rescan?: bool, sample?: 1..10}`. `rescan` re-reads the MinerU
    /// cache directories instead of using the short-lived catalogue; `sample` is how many
    /// matched caches are actually read and parsed.
    ///
    /// Returns `{generatedAt, elapsedMs, checks[], items[{id, status, code, facts, checkedAt,
    /// elapsedMs}], technical{versions, environment, tests[], errors[], log[]}}`.
    fn diagnostics_run(&self, args: &Value) -> CoreResult<Value> {
        let started = Instant::now();
        let wanted: Vec<&str> = match args["only"].as_array() {
            Some(list) => {
                let chosen: Vec<&str> = list.iter().filter_map(Value::as_str).collect();
                if let Some(unknown) = chosen.iter().find(|id| !CHECKS.contains(id)) {
                    return Err(format!("诊断：未知的检查项 {unknown}"));
                }
                CHECKS.iter().copied().filter(|id| chosen.contains(id)).collect()
            }
            None => CHECKS.to_vec(),
        };
        let mut trace = Trace { started, steps: Vec::new() };
        let mut items = Vec::new();
        for id in wanted {
            let began = Instant::now();
            let result = match id {
                "zotero" => self.check_zotero(&mut trace),
                "attachments" => self.check_attachments(&mut trace),
                "mineru" => self.check_mineru(args, &mut trace),
                "models" => self.check_models(&mut trace),
                "translate" => self.check_translate(&mut trace),
                "index" => self.check_index(&mut trace),
                "database" => self.check_database(&mut trace),
                _ => self.check_paths(&mut trace),
            };
            items.push(json!({"id":id,"status":result.status,"code":result.code,"facts":result.facts,"checkedAt":now(),"elapsedMs":began.elapsed().as_millis() as u64}));
        }
        let technical = self.diagnostics_technical(&trace, &items);
        let mut report = json!({"generatedAt":now(),"elapsedMs":started.elapsed().as_millis() as u64,"checks":CHECKS,"items":items,"technical":technical,"redaction":{"credentials":"removed","paths":"unchanged"}});
        sanitize(&mut report, &self.stored_keys());
        Ok(report)
    }

    /// The keys currently stored for the configured services. Only used to remove them
    /// from results; never returned.
    fn stored_keys(&self) -> Vec<String> {
        let listed = self.providers_list().unwrap_or(Value::Null);
        listed["items"].as_array().into_iter().flatten().filter_map(|provider| self.provider_key(text(provider, "id")).ok().flatten()).filter(|key| key.len() >= 4).collect()
    }

    /// Zotero is connected when a real read of the Local API returned library data, and the
    /// library is the one this workspace is bound to.
    fn check_zotero(&self, trace: &mut Trace) -> Outcome {
        let (cached, cached_at): (i64, Option<String>) = self
            .db
            .lock()
            .ok()
            .map(|db| {
                (
                    db.query_row("SELECT COUNT(*) FROM papers WHERE zotero_key!=''", [], |r| r.get(0)).unwrap_or(0),
                    db.query_row("SELECT MAX(cached_at) FROM papers WHERE zotero_key!=''", [], |r| r.get(0)).unwrap_or(None),
                )
            })
            .unwrap_or((0, None));
        let base = match self.zotero_base() {
            Ok(base) => base,
            Err(error) => {
                trace.step("zotero", "address", false, error.clone());
                return outcome("failed", "invalid-address", json!({"stage":"address","message":error,"cachedPapers":cached,"lastCachedAt":cached_at}));
            }
        };
        let endpoint = base.to_string();
        let ping = self.local_http.get(base.join("connector/ping").unwrap_or(base.clone())).timeout(Duration::from_secs(3)).send();
        let (version, ping_status) = match ping {
            Ok(response) => (response.headers().get("x-zotero-version").and_then(|v| v.to_str().ok()).map(str::to_string), response.status().as_u16()),
            Err(error) => {
                let reason = if error.is_timeout() { "timeout" } else if error.is_connect() { "connection-refused" } else { "request-failed" };
                trace.step("zotero", "ping", false, reason);
                return outcome("failed", if error.is_timeout() { "timeout" } else { "offline" }, json!({"stage":"ping","endpoint":endpoint,"reason":reason,"cachedPapers":cached,"lastCachedAt":cached_at,"binding":self.library_binding_status(false)}));
            }
        };
        trace.step("zotero", "ping", true, format!("HTTP {ping_status}"));
        let request = self.local_http.get(base.join("api/users/0/items/top?limit=1").unwrap_or(base.clone())).header("Zotero-API-Version", "3").timeout(Duration::from_secs(5)).send();
        let response = match request {
            Ok(response) => response,
            Err(error) => {
                let reason = if error.is_timeout() { "timeout" } else { "request-failed" };
                trace.step("zotero", "local-api", false, reason);
                return outcome("failed", "local-api-unreachable", json!({"stage":"local-api","endpoint":endpoint,"version":version,"reason":reason,"cachedPapers":cached,"lastCachedAt":cached_at}));
            }
        };
        let http_status = response.status().as_u16();
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let api_version = header("zotero-api-version");
        let schema_version = header("zotero-schema-version");
        let server_id = header("zotero-server-id").filter(|id| (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        let total = header("total-results").and_then(|count| count.parse::<u64>().ok());
        let body: Value = response.json().unwrap_or(Value::Null);
        if http_status != 200 || !body.is_array() {
            let code = match http_status {
                403 => "local-api-disabled",
                200 => "unexpected-response",
                _ => "local-api-error",
            };
            trace.step("zotero", "local-api", false, format!("HTTP {http_status}"));
            return outcome("failed", code, json!({"stage":"local-api","endpoint":endpoint,"version":version,"httpStatus":http_status,"cachedPapers":cached,"lastCachedAt":cached_at}));
        }
        trace.step("zotero", "local-api", true, format!("HTTP 200，读取到 {} 条，文献库共 {} 条顶层条目", body.as_array().map(Vec::len).unwrap_or(0), total.map(|n| n.to_string()).unwrap_or_else(|| "未知".into())));
        // The instance that just answered is the one the binding is compared with; an
        // identifier remembered from an earlier answer must not stand in for it.
        if let Ok(mut memo) = self.zotero_memo.lock() {
            memo.server_id = server_id.clone();
        }
        let binding = self.library_binding_status(true);
        let (status, code) = match text(&binding, "status") {
            "mismatch" => ("failed", "library-mismatch"),
            "bound-unidentified" => ("partial", "identity-unconfirmed"),
            _ => ("verified", "connected"),
        };
        trace.step("zotero", "binding", status != "failed", text(&binding, "status"));
        outcome(status, code, json!({"stage":"binding","endpoint":endpoint,"version":version,"apiVersion":api_version,"schemaVersion":schema_version,"serverId":server_id,"topLevelItems":total,"itemsReturned":body.as_array().map(Vec::len),"binding":binding,"dataDir":self.zotero_data_dir(),"readOnly":true,"cachedPapers":cached,"lastCachedAt":cached_at}))
    }

    /// Attachments are readable when the PDF files the workbench knows were opened and
    /// their header was read. A file that merely exists is not counted.
    fn check_attachments(&self, trace: &mut Trace) -> Outcome {
        let data_dir = self.zotero_data_dir();
        // (paper id, attachment key, file name, local path)
        let mut known: Vec<(String, String, String, Option<PathBuf>)> = Vec::new();
        let mut local_pdfs = 0usize;
        let mut storage_unresolved = 0usize;
        {
            let Ok(db) = self.db.lock() else {
                return outcome("failed", "database-locked", json!({"stage":"list"}));
            };
            if let Ok(mut statement) = db.prepare("SELECT key,paper_id,data FROM attachments ORDER BY cached_at DESC") {
                let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)));
                for (key, paper_id, data) in rows.into_iter().flatten().flatten() {
                    let data: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                    if text(&data, "itemType") != "attachment" || !attachments::is_pdf(&data) {
                        continue;
                    }
                    let filename = text(&data, "filename").to_string();
                    let recorded = text(&data, "path");
                    // A linked file must keep its resolved external location.
                    let path = if !recorded.is_empty() {
                        Some(PathBuf::from(recorded))
                    } else if !matches!(text(&data, "linkMode"), "linked_file" | "linked_url") && !filename.is_empty() && !filename.contains(['/', '\\']) && !filename.contains("..") {
                        if data_dir.is_none() { storage_unresolved += 1; }
                        data_dir.as_ref().map(|root| root.join("storage").join(&key).join(&filename))
                    } else {
                        None
                    };
                    known.push((paper_id, key, filename, path));
                }
            }
            if let Ok(mut statement) = db.prepare("SELECT id,metadata FROM papers WHERE id LIKE 'local-pdf-%'") {
                let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)));
                for (paper_id, metadata) in rows.into_iter().flatten().flatten() {
                    let metadata: Value = serde_json::from_str(&metadata).unwrap_or(Value::Null);
                    let path = text(&metadata, "pdfPath");
                    if path.is_empty() {
                        continue;
                    }
                    let file = PathBuf::from(path);
                    local_pdfs += 1;
                    known.push((paper_id, "local".into(), file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), Some(file)));
                }
            };
        }
        let facts = |extra: Value| {
            let mut facts = json!({"known":known.len(),"zoteroAttachments":known.len() - local_pdfs,"localPdfs":local_pdfs,"dataDir":data_dir,"dataDirFound":data_dir.is_some(),"storageUnresolved":storage_unresolved,"readLimit":FILE_READ_LIMIT});
            for (name, value) in extra.as_object().into_iter().flatten() {
                facts[name] = value.clone();
            }
            facts
        };
        if known.is_empty() {
            trace.step("attachments", "list", true, "工作站还没有读取过任何 PDF 附件");
            return outcome("not-run", "no-attachments-known", facts(json!({"stage":"list"})));
        }
        let began = Instant::now();
        let (mut readable, mut missing, mut unresolved, mut cloud_only, mut unreadable, mut not_checked) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
        let mut problems = Vec::new();
        for (index, (paper_id, key, filename, path)) in known.iter().enumerate() {
            if index >= FILE_READ_LIMIT || began.elapsed() > FILE_READ_BUDGET {
                not_checked += 1;
                continue;
            }
            let (problem, detail) = match probe_pdf(path.as_deref()) {
                FileProbe::Readable => {
                    readable += 1;
                    continue;
                }
                FileProbe::Unresolved => {
                    unresolved += 1;
                    ("unresolved", "请保持 Zotero 运行，在文献详情重新读取附件位置".to_string())
                }
                FileProbe::Missing => {
                    missing += 1;
                    ("missing", String::new())
                }
                FileProbe::CloudOnly => {
                    cloud_only += 1;
                    ("cloud-only", String::new())
                }
                FileProbe::Unreadable(reason) => {
                    unreadable += 1;
                    ("unreadable", reason)
                }
            };
            if problems.len() < 8 {
                problems.push(json!({"paperId":paper_id,"attachmentKey":key,"filename":filename,"problem":problem,"detail":detail,"path":path}));
            }
        }
        let checked = known.len() - not_checked;
        trace.step("attachments", "read", readable > 0, format!("打开 {checked} 个文件：{readable} 个读到 PDF 文件头，{missing} 个文件不存在，{unresolved} 个没有本地路径，{cloud_only} 个仅在云端，{unreadable} 个无法读取，{not_checked} 个未检查"));
        let counts = json!({"stage":"read","checked":checked,"readable":readable,"missing":missing,"unresolved":unresolved,"cloudOnly":cloud_only,"unreadable":unreadable,"notChecked":not_checked,"problems":problems});
        let (status, code) = if readable == known.len() {
            ("verified", "all-readable")
        } else if readable == 0 {
            ("failed", if storage_unresolved > 0 { "data-dir-missing" } else { "none-readable" })
        } else if readable + not_checked == known.len() {
            ("partial", "partially-checked")
        } else {
            ("partial", "some-unreadable")
        };
        outcome(status, code, facts(counts))
    }

    /// A MinerU cache is usable only when a cache that belongs to a known attachment was
    /// actually read and parsed into passages during this run.
    fn check_mineru(&self, args: &Value, trace: &mut Trace) -> Outcome {
        let inspect = match self.mineru_inspect(&json!({"rescan":args["rescan"] == true})) {
            Ok(inspect) => inspect,
            Err(error) => {
                trace.step("mineru", "scan", false, error.clone());
                return outcome("failed", "scan-error", json!({"stage":"scan","message":error}));
            }
        };
        let roots = &inspect["roots"];
        let mut facts = json!({"stage":"scan","roots":{"mode":roots["mode"],"status":roots["status"],"message":roots["message"],"manualPath":roots["manualPath"],"effectiveRoots":roots["effectiveRoots"],"candidates":roots["candidates"]}});
        for name in ["scannedAt", "caches", "mappedCaches", "unmappedCaches", "corruptMappings", "missingFullMarkdown", "beingWritten", "knownPdfAttachments", "knownAttachmentsWithCache", "knownAttachmentsWithoutCache", "unmatchedMappedCaches", "userMappings", "readVerifiedAttachments", "indexedChunks", "lastIndexedAt", "scanTruncated", "scanFailures"] {
            facts[name] = inspect[name].clone();
        }
        let caches = inspect["caches"].as_u64().unwrap_or(0);
        let known = inspect["knownPdfAttachments"].as_u64().unwrap_or(0);
        trace.step("mineru", "scan", roots["status"] == "ready", format!("根目录状态 {}；扫描到 {caches} 份缓存；已知 PDF 附件 {known} 个", text(roots, "status")));
        if roots["status"] == "manual-invalid" {
            return outcome("failed", "manual-root-invalid", facts);
        }
        if roots["status"] != "ready" {
            return outcome("not-run", "root-not-found", facts);
        }
        if caches == 0 {
            let unreadable = inspect["scanFailures"].as_array().is_some_and(|failures| !failures.is_empty());
            return if unreadable { outcome("failed", "scan-failed", facts) } else { outcome("not-run", "no-caches", facts) };
        }
        // Caches that claim a known attachment, and caches the user assigned by hand.
        let wanted = args["sample"].as_u64().unwrap_or(3).clamp(1, 10) as usize;
        let mut candidates: Vec<(String, String)> = Vec::new();
        if let Ok(catalog) = self.mineru_catalog(false) {
            let mapped: std::collections::HashSet<&str> = catalog.entries.iter().filter(|entry| entry.mapping == "ok").map(|entry| entry.attachment_key.as_str()).collect();
            if let Ok(db) = self.db.lock() {
                if let Ok(mut statement) = db.prepare("SELECT paper_id,attachment_key FROM mineru_overrides ORDER BY updated_at DESC") {
                    let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)));
                    candidates.extend(rows.into_iter().flatten().flatten());
                }
                if let Ok(mut statement) = db.prepare("SELECT key,paper_id,data FROM attachments ORDER BY cached_at DESC") {
                    let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)));
                    for (key, paper_id, data) in rows.into_iter().flatten().flatten() {
                        let data: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                        if text(&data, "itemType") == "attachment" && attachments::is_pdf(&data) && mapped.contains(key.as_str()) && !candidates.contains(&(paper_id.clone(), key.clone())) {
                            candidates.push((paper_id, key));
                        }
                    }
                }
            }
        }
        facts["matchedAttachments"] = json!(candidates.len());
        if candidates.is_empty() {
            trace.step("mineru", "match", false, "没有一份缓存属于工作站已知的 PDF 附件");
            facts["stage"] = json!("match");
            return if known == 0 { outcome("not-run", "nothing-to-match", facts) } else { outcome("failed", "no-match", facts) };
        }
        let mut samples = Vec::new();
        let mut usable = 0usize;
        for (paper_id, key) in candidates.iter().take(wanted) {
            let title: String = self.paper(paper_id).ok().map(|paper| text(&paper, "title").chars().take(80).collect()).unwrap_or_default();
            let sample = match self.mineru_validate_within(&json!({"paperId":paper_id,"attachmentKey":key}), KNOWN_LISTINGS) {
                Ok(report) => {
                    let ok = report["usable"] == true;
                    usable += ok as usize;
                    json!({"paperId":paper_id,"attachmentKey":key,"title":title,"usable":ok,"stage":report["stage"],"message":report["message"],"chunks":report["chunks"],"cacheDir":report["cacheDir"],"indexCurrent":report["indexCurrent"]})
                }
                Err(error) => json!({"paperId":paper_id,"attachmentKey":key,"title":title,"usable":false,"stage":"error","message":error}),
            };
            trace.step("mineru", "read", sample["usable"] == true, format!("附件 {key}：{}", text(&sample, "message")));
            samples.push(sample);
        }
        facts["stage"] = json!("read");
        facts["sampled"] = json!(samples.len());
        facts["sampledUsable"] = json!(usable);
        facts["samples"] = json!(samples);
        let (status, code) = if usable == samples.len() {
            ("verified", "usable")
        } else if usable > 0 {
            ("partial", "some-unreadable")
        } else {
            ("failed", "unreadable")
        };
        outcome(status, code, facts)
    }

    /// The API services that can answer a chat request. The agent connection is not visible
    /// from Core: the interface adds it to this check.
    fn check_models(&self, trace: &mut Trace) -> Outcome {
        let listed = match self.providers_list() {
            Ok(listed) => listed,
            Err(error) => return outcome("failed", "providers-unavailable", json!({"stage":"list","message":error})),
        };
        let services: Vec<Value> = listed["items"].as_array().into_iter().flatten().filter(|provider| text(provider, "type") == "openai-compatible" && providers::has_capability(provider, "chat")).map(service_summary).collect();
        let count = |state: &str| services.iter().filter(|service| service["state"] == state).count();
        let (verified, failed) = (count("verified"), count("failed"));
        let (status, code) = if services.is_empty() {
            ("not-run", "no-api-service")
        } else if verified > 0 && failed == 0 {
            ("verified", "service-verified")
        } else if verified > 0 {
            ("partial", "service-mixed")
        } else if failed > 0 {
            ("failed", "service-failed")
        } else {
            ("not-run", "service-not-verified")
        };
        trace.step("models", "api-services", failed == 0, format!("可对话的 API 服务 {} 个：{verified} 个经真实请求验证，{failed} 个测试失败", services.len()));
        outcome(status, code, json!({"stage":"api-services","scope":"api-services","agent":"reported-by-desktop-shell","services":services,"secretStorage":listed["secretStorage"]}))
    }

    /// The translation service in use. Its state only ever comes from a real request made
    /// by `providers.test`.
    fn check_translate(&self, trace: &mut Trace) -> Outcome {
        let setting = |key: &str| self.get_setting(key).ok().flatten().and_then(|value| value.as_str().map(str::to_string)).filter(|value| !value.is_empty());
        let primary_id = setting("translateProvider").unwrap_or_else(|| "mymemory".into());
        let fallback_id = setting("translateFallback").filter(|id| *id != primary_id);
        let dictionary_enabled = !matches!(self.get_setting("translateDictionary"), Ok(Some(Value::Bool(false))));
        let dictionary = self.provider(&setting("translateDictionaryProvider").unwrap_or_else(|| "free-dictionary".into())).ok().map(|provider| service_summary(&provider));
        let fallback = fallback_id.as_ref().map(|id| match self.provider(id) {
            Ok(provider) => service_summary(&provider),
            Err(error) => json!({"id":id,"state":"failed","code":"missing","message":error}),
        });
        let mut facts = json!({"stage":"configuration","primaryId":primary_id,"fallback":fallback,"dictionary":{"enabled":dictionary_enabled,"service":dictionary}});
        let primary = match self.provider(&primary_id) {
            Ok(provider) => provider,
            Err(error) => {
                trace.step("translate", "configuration", false, error.clone());
                facts["message"] = json!(error);
                return outcome("failed", "service-missing", facts);
            }
        };
        let summary = service_summary(&primary);
        facts["primary"] = summary.clone();
        if !providers::has_capability(&primary, "translate") {
            trace.step("translate", "configuration", false, "所选服务不提供翻译");
            return outcome("failed", "service-unsupported", facts);
        }
        facts["stage"] = json!("test");
        let fallback_state = fallback.as_ref().map(|service| text(service, "state").to_string()).unwrap_or_default();
        let (status, code) = match (text(&summary, "state"), text(&summary, "code")) {
            ("verified", _) if fallback_state == "failed" => ("partial", "fallback-failed"),
            ("verified", _) => ("verified", "tested-ok"),
            ("failed", _) if fallback_state == "verified" => ("partial", "fallback-only"),
            ("failed", _) => ("failed", "test-failed"),
            // The service the user selected cannot run at all until it is completed.
            (_, "incomplete") if fallback_state == "verified" => ("partial", "fallback-only"),
            (_, "incomplete") => ("failed", "not-configured"),
            (_, "test-stale") => ("not-run", "test-stale"),
            _ => ("not-run", "not-tested"),
        };
        trace.step("translate", "test", status == "verified", format!("翻译服务 {}：{}", text(&summary, "name"), text(&summary, "code")));
        outcome(status, code, facts)
    }

    /// The full-text index works when a word of a stored passage is found again through it.
    fn check_index(&self, trace: &mut Trace) -> Outcome {
        let Ok(db) = self.db.lock() else {
            return outcome("failed", "database-locked", json!({"stage":"count"}));
        };
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        let chunks = count("SELECT COUNT(*) FROM chunks");
        let legacy = count("SELECT COUNT(*) FROM chunks WHERE attachment_key=''");
        let last: Option<String> = db.query_row("SELECT MAX(indexed_at) FROM attachment_index", [], |r| r.get(0)).unwrap_or(None);
        let mut stale = 0i64;
        if let Ok(mut statement) = db.prepare("SELECT data FROM attachment_index WHERE parser='mineru'") {
            let rows = statement.query_map([], |r| r.get::<_, String>(0));
            for data in rows.into_iter().flatten().flatten() {
                let data: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                stale += (data["indexRevision"] != mineru::INDEX_REVISION) as i64;
            }
        }
        let mut facts = json!({
            "stage":"count",
            "chunks":chunks,
            "mineruChunks":count("SELECT COUNT(*) FROM chunks WHERE attachment_key!='' AND parser_version LIKE 'mineru%'"),
            "pdfTextChunks":count("SELECT COUNT(*) FROM chunks WHERE parser_version='pdfjs-text'"),
            "legacyChunksWithoutAttachment":legacy,
            "indexedPapers":count("SELECT COUNT(DISTINCT paper_id) FROM chunks"),
            "mineruIndexedAttachments":count("SELECT COUNT(*) FROM attachment_index WHERE parser='mineru'"),
            "pdfTextIndexedAttachments":count("SELECT COUNT(*) FROM attachment_index WHERE parser='pdf-text'"),
            "staleMineruIndexes":stale,
            "indexRevision":mineru::INDEX_REVISION,
            "lastIndexedAt":last,
            "notes":count("SELECT COUNT(*) FROM notes"),
        });
        if chunks == 0 {
            trace.step("index", "count", true, "没有已建立索引的原文片段");
            return outcome("not-run", "no-index", facts);
        }
        // Search for words of the newest passages and expect to get those passages back.
        let mut passages: Vec<(i64, String)> = Vec::new();
        if let Ok(mut statement) = db.prepare("SELECT rowid,text FROM chunks ORDER BY rowid DESC LIMIT 5") {
            let rows = statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)));
            passages.extend(rows.into_iter().flatten().flatten());
        }
        let (mut probes, mut hits) = (0usize, 0usize);
        let mut failure = String::new();
        for (rowid, passage) in &passages {
            for word in probe_tokens(passage) {
                probes += 1;
                let phrase = format!("\"{}\"", word.replace('"', "\"\""));
                match db.query_row("SELECT EXISTS(SELECT 1 FROM chunks_fts WHERE chunks_fts MATCH ?1 AND rowid=?2)", rusqlite::params![phrase, rowid], |r| r.get::<_, bool>(0)) {
                    Ok(true) => hits += 1,
                    Ok(false) => {}
                    Err(error) => failure = error.to_string(),
                }
            }
        }
        facts["stage"] = json!("search");
        facts["searchProbes"] = json!(probes);
        facts["searchHits"] = json!(hits);
        if !failure.is_empty() {
            facts["message"] = json!(failure);
        }
        trace.step("index", "search", hits > 0, format!("用已入库片段中的词检索 {probes} 次，命中原片段 {hits} 次"));
        if hits == 0 {
            return outcome("failed", "search-probe-failed", facts);
        }
        if legacy > 0 {
            outcome("partial", "legacy-chunks", facts)
        } else if stale > 0 {
            outcome("partial", "stale-indexes", facts)
        } else {
            outcome("verified", "searchable", facts)
        }
    }

    /// The database is sound when its integrity check passes, every table of the current
    /// schema is present and a write transaction can be opened (and is rolled back).
    fn check_database(&self, trace: &mut Trace) -> Outcome {
        let path = self.paths.database();
        let mut facts = json!({"stage":"open","path":path,"sizeBytes":fs::metadata(&path).ok().map(|meta| meta.len())});
        {
            let Ok(mut db) = self.db.lock() else {
                return outcome("failed", "database-locked", facts);
            };
            let integrity: String = db.query_row("PRAGMA quick_check", [], |r| r.get(0)).unwrap_or_else(|error| error.to_string());
            facts["integrity"] = json!(integrity);
            facts["schemaVersion"] = json!(db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).ok());
            facts["journalMode"] = json!(db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0)).ok());
            facts["sqliteVersion"] = json!(db.query_row("SELECT sqlite_version()", [], |r| r.get::<_, String>(0)).ok());
            trace.step("database", "integrity", integrity == "ok", integrity.clone());
            if integrity != "ok" {
                facts["stage"] = json!("integrity");
                return outcome("failed", "integrity-failed", facts);
            }
            let missing: Vec<String> = crate::schema_tables().into_iter().filter(|table| !db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1)", [table], |r| r.get::<_, bool>(0)).unwrap_or(false)).collect();
            trace.step("database", "schema", missing.is_empty(), if missing.is_empty() { "当前结构的表齐全".to_string() } else { format!("缺少表：{}", missing.join("、")) });
            if !missing.is_empty() {
                facts["stage"] = json!("schema");
                facts["missingTables"] = json!(missing);
                return outcome("failed", "schema-incomplete", facts);
            }
            // Take the write lock, write one row and roll it back: nothing is changed.
            let written = db.transaction_with_behavior(TransactionBehavior::Immediate).and_then(|tx| {
                tx.execute("INSERT INTO settings(key,value,updated_at) VALUES('diagnosticsWriteProbe','true',?1) ON CONFLICT(key) DO UPDATE SET updated_at=excluded.updated_at", [now()])?;
                tx.rollback()
            });
            trace.step("database", "write", written.is_ok(), match &written {
                Ok(()) => "写入事务可以打开并已回滚".to_string(),
                Err(error) => error.to_string(),
            });
            if let Err(error) = written {
                facts["stage"] = json!("write");
                facts["message"] = json!(error.to_string());
                return outcome("failed", "not-writable", facts);
            }
        }
        facts["stage"] = json!("write");
        facts["writeProbe"] = json!("rolled-back");
        facts["counts"] = self.status().map(|status| status["counts"].clone()).unwrap_or(Value::Null);
        let mut backups: Vec<String> = fs::read_dir(&self.paths.backups_dir).into_iter().flatten().flatten().filter(|entry| entry.path().join("manifest.json").is_file()).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        backups.sort();
        facts["backups"] = json!(backups.len());
        facts["latestBackup"] = json!(backups.last());
        outcome("verified", "ok", facts)
    }

    /// Workspace directories are usable when a file can be created and removed in each.
    fn check_paths(&self, trace: &mut Trace) -> Outcome {
        let paths = &self.paths;
        let directories: [(&str, PathBuf, bool); 8] = [
            ("root", paths.root.clone(), true),
            ("databaseDir", paths.database_dir.clone(), true),
            ("vaultDir", paths.vault_dir.clone(), true),
            ("notesDir", paths.notes(), true),
            ("cacheDir", paths.cache_dir.clone(), false),
            ("reportsDir", paths.reports_dir.clone(), false),
            ("backupsDir", paths.backups_dir.clone(), false),
            ("logsDir", paths.logs_dir.clone(), false),
        ];
        let mut items = Vec::new();
        let (mut essential_failed, mut other_failed) = (0usize, 0usize);
        for (id, directory, essential) in directories {
            let probe = probe_directory(&directory);
            trace.step("paths", id, probe.is_ok(), match &probe {
                Ok(()) => "已创建并删除检测文件".to_string(),
                Err(error) => error.clone(),
            });
            if probe.is_err() {
                if essential { essential_failed += 1 } else { other_failed += 1 }
            }
            items.push(json!({"id":id,"path":directory,"essential":essential,"exists":directory.is_dir(),"writable":probe.is_ok(),"error":probe.err()}));
        }
        // SQLite files inside a synchronised folder can be damaged by the sync client.
        let normal = |path: &Path| path.to_string_lossy().trim_start_matches("\\\\?\\").replace('\\', "/").to_lowercase();
        let database = normal(&paths.database_dir);
        let synchronised = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].iter().filter_map(|name| std::env::var_os(name)).map(|root| normal(Path::new(&root))).find(|root| !root.is_empty() && (database == *root || database.starts_with(&format!("{root}/"))));
        let workspace = crate::workspace_descriptor(paths);
        let facts = json!({"stage":"write","workspace":{"id":workspace["id"],"name":workspace["name"],"path":workspace["path"]},"directories":items,"synchronisedFolder":synchronised.map(|_| "OneDrive")});
        if essential_failed > 0 {
            outcome("failed", "essential-unwritable", facts)
        } else if other_failed > 0 {
            outcome("partial", "some-unwritable", facts)
        } else {
            outcome("verified", "writable", facts)
        }
    }

    /// Versions, environment and the step log of a run, for the folded technical view.
    fn diagnostics_technical(&self, trace: &Trace, items: &[Value]) -> Value {
        let errors: Vec<Value> = items
            .iter()
            .filter(|item| item["status"] != "verified")
            .map(|item| {
                let facts = &item["facts"];
                let detail = ["message", "reason", "httpStatus"].iter().map(|name| &facts[*name]).find(|value| !value.is_null()).cloned().unwrap_or(Value::Null);
                json!({"check":item["id"],"status":item["status"],"code":item["code"],"stage":facts["stage"],"detail":detail})
            })
            .collect();
        let tests: Vec<Value> = items.iter().map(|item| json!({"check":item["id"],"status":item["status"],"code":item["code"],"elapsedMs":item["elapsedMs"]})).collect();
        let (sqlite, schema): (Option<String>, Option<i64>) = self.db.lock().ok().map(|db| (db.query_row("SELECT sqlite_version()", [], |r| r.get(0)).ok(), db.query_row("PRAGMA user_version", [], |r| r.get(0)).ok())).unwrap_or((None, None));
        json!({
            "versions":{"core":env!("CARGO_PKG_VERSION"),"schemaVersion":schema,"indexRevision":mineru::INDEX_REVISION,"sqlite":sqlite},
            "environment":{
                "os":std::env::consts::OS,
                "arch":std::env::consts::ARCH,
                "dataRoot":self.root,
                "executable":std::env::current_exe().ok(),
                "userProfile":std::env::var_os("USERPROFILE").map(PathBuf::from),
                "secretStorage":self.secrets.backend(),
                "zoteroAddress":self.zotero_base().map(|url| url.to_string()).ok(),
                "zoteroProfileDiscovery":self.profile_discovery_enabled(),
                "proxy":{"http":proxy_endpoint("HTTP_PROXY"),"https":proxy_endpoint("HTTPS_PROXY"),"all":proxy_endpoint("ALL_PROXY"),"noProxySet":std::env::var_os("NO_PROXY").or_else(|| std::env::var_os("no_proxy")).is_some(),"note":"访问本机 Zotero 不经过代理"},
                "tls":"Rustls；系统根证书与 Mozilla 根证书；证书校验开启",
            },
            "tests":tests,
            "errors":errors,
            "log":trace.steps,
        })
    }

    /// Repairs that only rebuild derived data. `{target:"fulltext-index", confirmed:true}`
    /// rebuilds the search indexes from the stored passages and notes.
    fn diagnostics_repair(&self, args: &Value) -> CoreResult<Value> {
        if text(args, "target") != "fulltext-index" {
            return Err("诊断修复：未知的修复目标".into());
        }
        if args["confirmed"] != true {
            return Err("诊断修复：重建全文检索索引需要明确确认 confirmed:true。已入库的原文片段和笔记不会被修改。".into());
        }
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        db.execute("INSERT INTO chunks_fts(chunks_fts) VALUES('rebuild')", []).map_err(|e| crate::err("诊断修复", e))?;
        db.execute("INSERT INTO notes_fts(notes_fts) VALUES('rebuild')", []).map_err(|e| crate::err("诊断修复", e))?;
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        Ok(json!({"target":"fulltext-index","status":"rebuilt","chunks":count("SELECT COUNT(*) FROM chunks"),"notes":count("SELECT COUNT(*) FROM notes"),"rebuiltAt":now()}))
    }
}
