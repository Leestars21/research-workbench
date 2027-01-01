//! Optional Workbench host for the main window's workspace-bound export operations.
//! Trusted local installation only. No paths or executable options from CSL JSON.
use crate::{hash, managed_files, CoreResult};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs::OpenOptions,
    io::{ErrorKind, Read, Write},
    path::{Component, Path, Prefix},
    process::{Command, Stdio},
    sync::{Arc, LazyLock, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::{Duration, Instant},
};

const MAX: usize = 8 * 1024 * 1024;
// Store only serialized successful results. Never hold this lock while running Lua.
type Entries = VecDeque<(String, Vec<u8>)>;
static CACHE: LazyLock<Mutex<Entries>> = LazyLock::new(|| Mutex::new(VecDeque::new()));
fn cached(key: &str) -> Option<Value> {
    let mut entries = CACHE.lock().ok()?;
    let index = entries.iter().position(|(k, _)| k == key)?;
    let entry = entries.remove(index)?;
    let result = serde_json::from_slice(&entry.1).ok()?;
    entries.push_back(entry);
    Some(result)
}
fn remember(key: String, result: &Value) {
    let Ok(bytes) = serde_json::to_vec(result) else { return };
    if bytes.len() > MAX { return; }
    let Ok(mut entries) = CACHE.lock() else { return };
    entries.retain(|(k, _)| k != &key);
    let mut used = entries.iter().map(|(_, b)| b.len()).sum::<usize>();
    while entries.len() >= 16 || used + bytes.len() > MAX {
        let Some((_, old)) = entries.pop_front() else { break };
        used -= old.len();
    }
    entries.push_back((key, bytes));
}
fn check(path: &Path, expected: &str, kind: &str) -> CoreResult<()> {
    managed_files::reject_reparse(path).map_err(|_| "CSL_UNSAFE_PATH")?;
    let actual = managed_files::file_hash(path).map_err(|_| format!("CSL_MISSING_{kind}"))?;
    if actual != expected { return Err(format!("CSL_CHANGED_{kind}")); }
    Ok(())
}
fn bounded(stream: impl Read, limit: usize) -> CoreResult<Vec<u8>> {
    let mut bytes = Vec::new();
    stream.take((limit+1) as u64).read_to_end(&mut bytes).map_err(|_| "CSL_ENGINE_PIPE")?;
    if bytes.len() > limit { return Err("CSL_SIZE_LIMIT".into()); }
    Ok(bytes)
}

type JobKey = (String, String);
static ACTIVE: LazyLock<Mutex<HashMap<JobKey, Arc<AtomicBool>>>> = LazyLock::new(Default::default);

pub struct Job {
    key: JobKey,
    cancelled: Arc<AtomicBool>,
}

impl Job {
    // Register before dispatching to the blocking queue so a queued job can be cancelled.
    pub fn register(workspace: &str, id: &str) -> CoreResult<Self> {
        if workspace.is_empty() || id.len() != 36 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return Err("CSL_INPUT".into());
        }
        let key = (workspace.to_owned(), id.to_owned());
        let mut active = ACTIVE.lock().map_err(|_| "CSL_ENGINE_FAILED")?;
        if active.contains_key(&key) { return Err("CSL_DUPLICATE_REQUEST".into()); }
        let cancelled = Arc::new(AtomicBool::new(false));
        active.insert(key.clone(), cancelled.clone());
        Ok(Self { key, cancelled })
    }

    fn check(&self) -> CoreResult<()> {
        if self.cancelled.load(Ordering::Acquire) { return Err("CSL_CANCELLED".into()); }
        Ok(())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock() { active.remove(&self.key); }
    }
}

pub fn cancel(workspace: &str, id: &str) -> CoreResult<bool> {
    let active = ACTIVE.lock().map_err(|_| "CSL_ENGINE_FAILED")?;
    if let Some(flag) = active.get(&(workspace.to_owned(), id.to_owned())) {
        flag.store(true, Ordering::Release);
        return Ok(true);
    }
    Ok(false)
}

pub fn render(root: &Path, worker: &Path, job: &Job, request: &Value) -> CoreResult<Value> {
    job.check()?;
    let workspace = &job.key.0;
    if root.as_os_str().is_empty() { return Err("CSL_INSTALLATION_REQUIRED".into()); }
    let local = matches!(root.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)));
    let raw = root.to_str().ok_or("CSL_UNSAFE_PATH")?;
    if !local || !root.is_absolute() || root.parent().is_none() || !worker.is_absolute() || raw.chars().any(char::is_control) ||
       raw[2..].split(['/', '\\']).any(|s| s.ends_with(['.', ' ']) || s.contains([':', '<', '>', '"', '|', '?', '*'])) {
        return Err("CSL_UNSAFE_PATH".into());
    }
    if workspace.is_empty() || request.as_object().ok_or("CSL_INPUT")?.keys().any(|k|
        !matches!(k.as_str(), "style" | "locale" | "items" | "clusters")) { return Err("CSL_INPUT".into()); }
    let pins: Value = serde_json::from_str(include_str!("runtime.lock.json")).map_err(|_| "CSL_LOCK")?;
    let assets: Value = serde_json::from_str(include_str!("assets.lock.json")).map_err(|_| "CSL_LOCK")?;
    let style = request["style"].as_str().ok_or("CSL_STYLE_UNAVAILABLE")?;
    let locale = request["locale"].as_str().ok_or("CSL_LOCALE_UNAVAILABLE")?;
    let style_hash = assets["styles"][style].as_str().ok_or("CSL_STYLE_UNAVAILABLE")?;
    let input = serde_json::to_vec(request).map_err(|_| "CSL_INPUT")?;
    if input.len() > 2*MAX { return Err("CSL_INPUT_LIMIT".into()); }
    for field in ["items", "clusters"] {
        let count = request[field].as_array().ok_or("CSL_INPUT")?.len();
        if !(1..=1000).contains(&count) { return Err("CSL_INPUT_LIMIT".into()); }
    }
    let dist = root.join("texmf-dist");
    let dir = dist.join("tex/latex/citation-style-language");
    let bin = root.join("bin/windows");
    let exe = bin.join("texlua.exe");
    let scripts = dist.join("scripts/citation-style-language");
    check(worker, &hash(include_bytes!("render.lua")), "WORKER")?;
    check(&exe, pins["texlua"].as_str().ok_or("CSL_LOCK")?, "ENGINE")?;
    for (name, sha) in pins["libraries"].as_object().ok_or("CSL_LOCK")? {
        check(&bin.join(name),sha.as_str().ok_or("CSL_LOCK")?, "ENGINE")?;
    }
    for (name, sha) in pins["modules"].as_object().ok_or("CSL_LOCK")? {
        job.check()?;
        check(&scripts.join(name),sha.as_str().ok_or("CSL_LOCK")?, "MODULE")?;
    }
    check(&dir.join(format!("styles/{style}.csl")),style_hash,"STYLE")?;
    for lang in [locale, "en-US"] {
        let sha = assets["locales"][lang].as_str().ok_or("CSL_LOCALE_UNAVAILABLE")?;
        check(&dir.join(format!("locales/csl-locales-{lang}.xml")),sha,"LOCALE")?;
    }
    let key = hash(json!([workspace,raw,style_hash,hash(&input)]).to_string().as_bytes());
    job.check()?;
    if let Some(result) = cached(&key) { job.check()?; return Ok(result); }
    let mut cmd = Command::new(exe);
    #[cfg(windows)] {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd.env_clear().env("PATH",&bin).env("TEXMFHOME",bin.join("no-user-tree"))
        .env("TEXMFLOCAL",bin.join("no-local-tree"));
    if let Some(system) = std::env::var_os("SystemRoot") { cmd.env("SystemRoot",system); }
    let mut child = cmd.current_dir(bin).arg(worker).arg(dir).arg(scripts)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|_| "CSL_ENGINE_FAILED")?;
    let mut stdin = child.stdin.take().ok_or("CSL_ENGINE_PIPE")?;
    let stdout = child.stdout.take().ok_or("CSL_ENGINE_PIPE")?;
    let stderr = child.stderr.take().ok_or("CSL_ENGINE_PIPE")?;
    let writer = thread::spawn(move || stdin.write_all(&input));
    let output = thread::spawn(move || bounded(stdout,MAX));
    let errors = thread::spawn(move || bounded(stderr,4096));
    let start = Instant::now();
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if job.check().is_ok() && start.elapsed() < Duration::from_secs(60) => thread::sleep(Duration::from_millis(20)),
            _ => { let _ = child.kill(); let _ = child.wait(); break false; }
        }
    };
    let sent = matches!(writer.join(),Ok(Ok(())));
    let bytes = output.join();
    let warning = errors.join();
    job.check()?;
    let bytes = bytes.map_err(|_| "CSL_ENGINE_PIPE")??;
    let warning = warning.map_err(|_| "CSL_ENGINE_PIPE")??;
    let warning = std::str::from_utf8(&warning).map_err(|_| "CSL_ENGINE_FAILED")?.trim();
    let sort_warning = warning == format!("Warning: Locale \"{locale}\" is not provided by lua-uca. The sorting order may be incorrect.");
    if !success || !sent || (!warning.is_empty() && !sort_warning) { return Err("CSL_ENGINE_FAILED".into()); }
    let mut result: Value = serde_json::from_slice(&bytes).map_err(|_| "CSL_ENGINE_RESPONSE")?;
    if result["engine"] != "0.3.0" || result["locale"] != locale { return Err("CSL_ENGINE_RESPONSE".into()); }
    result["styleSha256"] = json!(style_hash);
    result["sortWarning"] = json!(sort_warning);
    for (output, source) in [("bibliography", "items"), ("citations", "clusters")] {
        let rows = result[output].as_array().ok_or("CSL_ENGINE_RESPONSE")?;
        let mut ids = Vec::new();
        for row in rows {
            if row["html"].as_str().unwrap_or("").trim().is_empty() { return Err("CSL_ENGINE_RESPONSE".into()); }
            ids.push(row["id"].as_str().ok_or("CSL_ENGINE_RESPONSE")?);
        }
        let mut expected: Vec<_> = request[source].as_array().ok_or("CSL_INPUT")?.iter()
            .filter_map(|row| row["id"].as_str()).collect();
        if output == "bibliography" { ids.sort_unstable(); expected.sort_unstable(); }
        if ids != expected || rows.len() != request[source].as_array().ok_or("CSL_INPUT")?.len() {
            return Err("CSL_ENGINE_RESPONSE".into());
        }
    }
    job.check()?;
    remember(key, &result);
    Ok(result)
}

pub fn file_name(file: &Value) -> CoreResult<&str> {
    if file.as_object().map(|o| o.len()) != Some(3) { return Err("CSL_INVALID_FILE".into()); }
    let name = file["name"].as_str().ok_or("CSL_INVALID_FILE")?;
    let content = file["content"].as_str().ok_or("CSL_INVALID_FILE")?.as_bytes();
    let raw = matches!(name, "references.ris" | "references.bib" | "references.json");
    let formatted = name.split_once('.').is_some_and(|(stem, ext)| {
        matches!(stem.split_once('-'), Some(("bibliography" | "citation", "ieee" | "nature" | "apa"))) &&
            matches!(ext, "txt" | "html" | "rtf")
    });
    if !(raw || formatted) ||
       content.is_empty() || content.len() > MAX || file["sha256"] != hash(content) {
        return Err("CSL_INVALID_FILE".into());
    }
    Ok(name)
}

// Directory comes only from a native picker in the authorized main window.
pub fn save_new(directory: &Path, file: &Value) -> CoreResult<Value> {
    let name = file_name(file)?;
    let content = file["content"].as_str().ok_or("CSL_INVALID_FILE")?.as_bytes();
    if !directory.is_absolute() || !directory.is_dir() { return Err("CSL_UNSAFE_PATH".into()); }
    let path = directory.join(name);
    managed_files::reject_reparse(&path).map_err(|_| "CSL_UNSAFE_PATH")?;
    let mut handle = OpenOptions::new().write(true).create_new(true).open(path).map_err(|e|
        if e.kind()==ErrorKind::AlreadyExists { "EEXIST" } else { "CSL_CREATE_FAILED" })?;
    handle.write_all(content).and_then(|_|handle.sync_all()).map_err(|_| "CSL_WRITE_FAILED")?;
    Ok(json!(true))
}
