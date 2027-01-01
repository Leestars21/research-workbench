//! Synthetic protocol and content-lifecycle tests. No real Zotero data or writes.

use super::*;
use crate::attachment_tests::pdf;
use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};

type RequestHook = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone)]
struct ServerState {
    items: Vec<Value>,
    collections: Vec<Value>,
    version: i64,
    server_id: String,
    deleted_status: u16,
    deleted: Vec<String>,
    short_page_at: Option<usize>,
    drift_page_at: Option<usize>,
    fail_status: Option<u16>,
    versions_supported: bool,
    hook: Option<RequestHook>,
}
struct FakeService {
    url: String,
    state: Arc<Mutex<ServerState>>,
    requests: Arc<Mutex<Vec<String>>>,
}
impl FakeService {
    fn start(items: Vec<Value>) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(ServerState {
            items,
            collections: vec![
                json!({"key":"COLL0001","version":10,"data":{"name":"Synthetic collection","parentCollection":false}}),
            ],
            version: 10,
            server_id: "TESTINSTANCEA".into(),
            deleted_status: 404,
            deleted: vec![],
            short_page_at: None,
            drift_page_at: None,
            fail_status: None,
            versions_supported: true,
            hook: None,
        }));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (shared, log) = (state.clone(), requests.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 2048];
                while !buffer.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                    }
                }
                let request = String::from_utf8_lossy(&buffer);
                let mut words = request.split_whitespace();
                let method = words.next().unwrap_or("");
                let target = words.next().unwrap_or("/");
                log.lock().unwrap().push(format!("{method} {target}"));
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                let param = |name: &str| {
                    query
                        .split('&')
                        .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
                        .and_then(|value| value.parse::<usize>().ok())
                };
                let start = param("start").unwrap_or(0);
                let limit = param("limit").unwrap_or(25);
                let mut snapshot = shared.lock().unwrap().clone();
                if path == "/api/users/0/items" && snapshot.drift_page_at == Some(start) {
                    snapshot.version += 1;
                    let mut state = shared.lock().unwrap();
                    state.version = snapshot.version;
                    state.drift_page_at = None;
                }
                if let Some(hook) = snapshot.hook.clone() {
                    hook(target);
                }
                let named = request.lines().find_map(|line| {
                    line.split_once(':')
                        .filter(|(name, _)| name.eq_ignore_ascii_case("zotero-server-id"))
                        .map(|(_, value)| value.trim())
                });
                let mut status = 200;
                let mut total = None;
                let mut allow = "GET";
                let body = if named.is_some_and(|name| name != snapshot.server_id) {
                    status = 412;
                    Value::Null
                } else if !matches!(method, "GET" | "OPTIONS") {
                    status = 405;
                    Value::Null
                } else if method == "OPTIONS" {
                    allow = if path == "/api/users/0/items" {
                        "GET, POST"
                    } else {
                        "GET, PUT, DELETE"
                    };
                    Value::Null
                } else if path == "/connector/ping" {
                    json!({"status":"ok"})
                } else if path == "/api/" {
                    json!({"writesEnabled":true,"supportsVersionChecking":true})
                } else if let Some(failed) = snapshot.fail_status {
                    status = failed;
                    Value::Null
                } else if path == "/api/users/0/deleted" {
                    status = snapshot.deleted_status;
                    json!({"items":snapshot.deleted,"collections":[]})
                } else if path == "/api/users/0/collections" {
                    total = Some(snapshot.collections.len());
                    json!(snapshot
                        .collections
                        .iter()
                        .skip(start)
                        .take(limit)
                        .cloned()
                        .collect::<Vec<_>>())
                } else if path == "/api/users/0/items" && query.contains("format=versions") {
                    if !snapshot.versions_supported {
                        status = 404;
                        Value::Null
                    } else {
                        total = Some(snapshot.items.len());
                        Value::Object(
                            snapshot
                                .items
                                .iter()
                                .map(|item| {
                                    (text(item, "key").to_string(), item["version"].clone())
                                })
                                .collect(),
                        )
                    }
                } else if path == "/api/users/0/items"
                    || path == "/api/users/0/items/top"
                    || path.ends_with("/children")
                {
                    let since = param("since").map(|value| value as i64);
                    let parent = path
                        .strip_prefix("/api/users/0/items/")
                        .and_then(|value| value.strip_suffix("/children"));
                    let found = snapshot
                        .items
                        .iter()
                        .filter(|item| {
                            (!path.ends_with("/top")
                                || text(&item["data"], "parentItem").is_empty())
                                && parent.is_none_or(|parent| item["data"]["parentItem"] == parent)
                                && since.is_none_or(|since| {
                                    item["version"].as_i64().unwrap_or(0) > since
                                })
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    total = Some(found.len());
                    let take =
                        if path == "/api/users/0/items" && snapshot.short_page_at == Some(start) {
                            10.min(limit)
                        } else {
                            limit
                        };
                    json!(found.into_iter().skip(start).take(take).collect::<Vec<_>>())
                } else if let Some(key) = path.strip_prefix("/api/users/0/items/").and_then(|rest| rest.strip_suffix("/file/view/url")) {
                    match snapshot.items.iter().find(|item| item["key"] == key).and_then(|item| item["testFileUrl"].as_str()) {
                        Some(value) => json!(value),
                        None => { status = 404; Value::Null }
                    }
                } else if let Some(key) = path.strip_prefix("/api/users/0/items/") {
                    match snapshot.items.iter().find(|item| item["key"] == key) {
                        Some(item) => item.clone(),
                        None => {
                            status = 404;
                            Value::Null
                        }
                    }
                } else {
                    status = 404;
                    Value::Null
                };
                let response_version = if body["key"].is_string() {
                    body["version"].as_i64().unwrap_or(snapshot.version)
                } else {
                    snapshot.version
                };
                let body = body.to_string();
                let mut headers=format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nZotero-API-Version: 3\r\nX-Zotero-Version: 10.0.8\r\nZotero-Server-ID: {}\r\nLast-Modified-Version: {}\r\nAllow: {allow}\r\n",body.len(),snapshot.server_id,response_version);
                if let Some(total) = total {
                    headers.push_str(&format!("Total-Results: {total}\r\n"));
                }
                headers.push_str("\r\n");
                let _ = stream.write_all(headers.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        });
        Self {
            url,
            state,
            requests,
        }
    }
}

struct Fixture {
    temp: tempfile::TempDir,
    core: Arc<Core>,
    server: FakeService,
    paper_id: String,
    data: PathBuf,
    caches: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        let caches = temp.path().join("caches");
        fs::create_dir_all(data.join("storage/ATTACHA1")).unwrap();
        fs::create_dir_all(&caches).unwrap();
        fs::write(
            data.join("storage/ATTACHA1/paper.pdf"),
            pdf("Synthetic original source paragraph", 2),
        )
        .unwrap();
        let server = FakeService::start(vec![
            article("PAPER001", 10),
            attachment("ATTACHA1", "PAPER001", "paper.pdf", 10),
            json!({"key":"NOTEA001","version":10,"data":{"itemType":"note","parentItem":"PAPER001","note":"<h1>Synthetic user note</h1><p>Preserve this</p>"}}),
        ]);
        let core = Arc::new(Core::open(temp.path().join("workspace")).unwrap());
        core.put_setting("zoteroProfileDiscovery", &json!(false))
            .unwrap();
        core.put_setting("zoteroDataDir", &json!(data)).unwrap();
        core.put_setting("mineruRoot", &json!(caches)).unwrap();
        core.put_setting("zoteroUrl", &json!(server.url)).unwrap();
        let paper = core.call("library.search", json!({"limit":25})).unwrap()["items"][0].clone();
        Self {
            temp,
            core,
            server,
            paper_id: text(&paper, "id").to_string(),
            data,
            caches,
        }
    }
    fn check(&self, expected: Option<&str>) -> Value {
        self.core.call("sources.check",json!({"paperId":self.paper_id,"attachmentKey":"ATTACHA1","expectedSha256":expected,"forceHash":true})).unwrap()
    }
    fn sync(&self) -> Value {
        self.core
            .call("zotero.sync", json!({"force":true,"reconcile":true}))
            .unwrap()
    }
    fn source_file(&self) -> PathBuf {
        self.data.join("storage/ATTACHA1/paper.pdf")
    }
}
fn article(key: &str, version: i64) -> Value {
    json!({"key":key,"version":version,"data":{"itemType":"journalArticle","title":format!("Synthetic article {key}"),"abstractNote":"Synthetic abstract","tags":[{"tag":"initial"}],"collections":["COLL0001"]}})
}
fn attachment(key: &str, parent: &str, file: &str, version: i64) -> Value {
    json!({"key":key,"version":version,"data":{"itemType":"attachment","parentItem":parent,"title":file,"filename":file,"contentType":"application/pdf","linkMode":"imported_file"}})
}

#[test]
fn linked_pdf_incremental_sync_keeps_external_location_and_note_identity() {
    let f = Fixture::new();
    let directory = f.temp.path().join("linked base");
    fs::create_dir_all(&directory).unwrap();
    let file = directory.join("linked original.pdf");
    fs::write(&file, pdf("External linked source", 3)).unwrap();
    {
        let mut state = f.server.state.lock().unwrap();
        let item = state.items.iter_mut().find(|item| item["key"] == "ATTACHA1").unwrap();
        item["data"]["linkMode"] = json!("linked_file");
        item["data"]["filename"] = Value::Null;
        item["data"]["path"] = json!("attachments:linked original.pdf");
        item["testFileUrl"] = json!(url::Url::from_file_path(&file).unwrap().to_string());
    }
    let result = f.sync();
    assert_eq!(result["status"], "synced");
    let cached = f.core.json_records("SELECT data FROM attachments WHERE paper_id=?1", &f.paper_id).unwrap();
    let attachment = cached["items"].as_array().unwrap().iter().find(|item| item["key"] == "ATTACHA1").unwrap();
    assert_eq!(attachment["path"], json!(file));
    assert_eq!(attachment["available"], true);
    let read = f.core.call("reader.load", json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"})).unwrap();
    assert_eq!(read["sha256"], hash(&fs::read(file).unwrap()));
    assert!(cached["items"].as_array().unwrap().iter().any(|item| item["key"] == "NOTEA001" && item["readOnly"] == true));
    assert!(f.server.requests.lock().unwrap().iter().all(|request| request.starts_with("GET ") || request.starts_with("OPTIONS ")));
}

#[test]
fn same_size_and_mtime_replacement_is_detected_before_generation() {
    let f = Fixture::new();
    let first = f.check(None);
    let sha = text(&first["snapshot"], "contentSha256").to_string();
    let modified = fs::metadata(f.source_file()).unwrap().modified().unwrap();
    let bytes = fs::read(f.source_file()).unwrap();
    let changed = String::from_utf8(bytes.clone())
        .unwrap()
        .replace("original", "replaced");
    assert_eq!(bytes.len(), changed.len());
    fs::write(f.source_file(), changed).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(f.source_file())
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    let result = f.check(Some(&sha));
    assert_eq!(result["changed"], true);
    assert_eq!(result["usable"], false);
    assert_eq!(result["snapshot"]["contentStatus"], "replaced");
    let history = f
        .core
        .call(
            "sources.snapshot",
            json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1","contentSha256":sha}),
        )
        .unwrap();
    assert_eq!(history["snapshot"], first["snapshot"]);
    assert_eq!(history["items"][0]["status"], "replaced");
}

#[test]
fn renaming_preserves_content_version_and_original_locator_snapshot() {
    let f = Fixture::new();
    let original = f.check(None);
    let renamed = f.data.join("storage/ATTACHA1/renamed.pdf");
    fs::rename(f.source_file(), &renamed).unwrap();
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 11;
        state.items[1] = attachment("ATTACHA1", "PAPER001", "renamed.pdf", 11);
    }
    let current = f.check(Some(text(&original["snapshot"], "contentSha256")));
    assert_eq!(current["usable"], true);
    assert_eq!(current["changed"], false);
    assert_eq!(
        text(&current["snapshot"], "path").replace('\\', "/"),
        renamed.to_string_lossy().replace('\\', "/")
    );
    let history = f
        .core
        .call(
            "sources.snapshot",
            json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"}),
        )
        .unwrap();
    assert_eq!(history["items"].as_array().unwrap().len(), 1);
    assert_eq!(history["items"][0]["snapshot"], original["snapshot"]);
}

#[test]
fn equal_pdf_bytes_keep_separate_attachment_identities_and_positions() {
    let f = Fixture::new();
    let a = f.check(None);
    fs::create_dir_all(f.data.join("storage/ATTACHB1")).unwrap();
    fs::copy(f.source_file(), f.data.join("storage/ATTACHB1/copy.pdf")).unwrap();
    f.server
        .state
        .lock()
        .unwrap()
        .items
        .push(attachment("ATTACHB1", "PAPER001", "copy.pdf", 10));
    let b = f
        .core
        .call(
            "sources.check",
            json!({"paperId":f.paper_id,"attachmentKey":"ATTACHB1"}),
        )
        .unwrap();
    assert_eq!(
        a["snapshot"]["contentSha256"],
        b["snapshot"]["contentSha256"]
    );
    assert_ne!(
        a["snapshot"]["attachmentKey"],
        b["snapshot"]["attachmentKey"]
    );
    f.core
        .merge_attachment_state(&f.paper_id, "ATTACHA1", &json!({"readingPage":2}))
        .unwrap();
    assert!(f.core.attachment_state(&f.paper_id, "ATTACHB1").unwrap()["readingPage"].is_null());
}

#[test]
fn missing_file_and_failed_api_are_unavailable_not_deletion_evidence() {
    let f = Fixture::new();
    let first = f.check(None);
    f.server.state.lock().unwrap().fail_status = Some(503);
    fs::remove_file(f.source_file()).unwrap();
    let result = f.check(None);
    assert_eq!(result["usable"], false);
    assert_eq!(result["snapshot"]["contentStatus"], "unavailable");
    let history = f
        .core
        .call(
            "sources.snapshot",
            json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"}),
        )
        .unwrap();
    assert_eq!(history["items"][0]["snapshot"], first["snapshot"]);
    assert_ne!(history["items"][0]["status"], "deleted");
}

#[test]
fn complete_live_child_removal_preserves_history_and_local_note() {
    let f = Fixture::new();
    let first = f.check(None);
    let note = f
        .core
        .call(
            "notes.save",
            json!({"paperId":f.paper_id,"title":"Keep","content":"Local human content"}),
        )
        .unwrap();
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 11;
        state.items.retain(|item| item["key"] != "ATTACHA1");
    }
    let result = f.check(None);
    assert_eq!(result["snapshot"]["contentStatus"], "deleted");
    assert_eq!(result["usable"], false);
    assert_eq!(
        f.core
            .call(
                "sources.snapshot",
                json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"})
            )
            .unwrap()["items"][0]["snapshot"],
        first["snapshot"]
    );
    assert_eq!(
        f.core.notes(&f.paper_id).unwrap()["items"][0]["id"],
        note["note"]["id"]
    );
}

#[test]
fn old_selection_hash_is_rejected_even_when_attachment_key_is_unchanged() {
    let f = Fixture::new();
    let old = f.check(None);
    fs::write(f.source_file(), pdf("New synthetic version", 2)).unwrap();
    let result=f.core.call("context.build",json!({"question":"Explain","scope":{"kind":"selection"},"selection":{"paperId":f.paper_id,"attachmentKey":"ATTACHA1","attachmentSha256":old["snapshot"]["contentSha256"],"page":1,"quote":"Old paragraph"}}));
    assert!(result.unwrap_err().contains("旧 PDF"));
}

#[test]
fn a_pdf_selection_without_its_old_hash_cannot_borrow_current_file_state() {
    let f = Fixture::new();
    let original = f.check(None);
    fs::write(f.source_file(), pdf("Replacement source", 2)).unwrap();
    let before = f.server.requests.lock().unwrap().len();
    for selection in [
        json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1","page":1,"quote":"Old paragraph"}),
        json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1","page":1,"quote":"Old paragraph","sourceSnapshot":{"libraryIdentity":original["snapshot"]["libraryIdentity"],"currentPdfSha256":original["snapshot"]["contentSha256"],"contentStatus":"unverified"}}),
    ] {
        let error = f.core.call("context.build",json!({"question":"Explain","scope":{"kind":"selection"},"selection":selection})).unwrap_err();
        assert!(error.contains("旧内容版本") && error.contains("重新选择"),"{error}");
    }
    assert_eq!(f.server.requests.lock().unwrap().len(),before,"missing old identity is refused before a new source read");
    assert_eq!(f.core.attachment_state(&f.paper_id,"ATTACHA1").unwrap()["sha256"],original["snapshot"]["contentSha256"]);
}

#[test]
fn a_selection_uses_its_snapshot_hash_and_retains_the_reading_snapshot() {
    let f = Fixture::new();
    let original = f.check(None)["snapshot"].clone();
    let result = f.core.call("context.build",json!({"question":"Explain","scope":{"kind":"selection"},"selection":{"paperId":f.paper_id,"attachmentKey":"ATTACHA1","sourceSnapshot":original,"page":1,"quote":"Selected paragraph"}})).unwrap();
    let item = &result["items"][0];
    assert_eq!(item["attachmentSha256"],original["contentSha256"]);
    assert_eq!(item["libraryIdentity"],original["libraryIdentity"]);
    assert_eq!(item["selectionSnapshot"],original);
    assert_eq!(item["snapshot"],item["sourceSnapshot"]);
    assert_eq!(item["pageLinkable"],true);
    assert_eq!(result["sources"][0]["sourceSnapshot"],item["sourceSnapshot"]);
    assert_eq!(result["sources"][0]["selectionSnapshot"],original);
}

#[test]
fn a_snapshot_only_selection_is_rejected_after_its_pdf_is_replaced() {
    let f = Fixture::new();
    let original = f.check(None)["snapshot"].clone();
    fs::write(f.source_file(), pdf("Replacement paragraph", 2)).unwrap();
    let error = f.core.call("context.build",json!({"question":"Explain","scope":{"kind":"selection"},"selection":{"paperId":f.paper_id,"attachmentKey":"ATTACHA1","sourceSnapshot":original,"page":1,"quote":"Old paragraph"}})).unwrap_err();
    assert!(error.contains("重新选择"),"{error}");
}

#[test]
fn selection_library_and_snapshot_attachment_identity_are_checked() {
    let f = Fixture::new();
    let original = f.check(None)["snapshot"].clone();
    let base = json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1","attachmentSha256":original["contentSha256"],"sourceSnapshot":original,"page":1,"quote":"Selected paragraph"});
    for field in ["top-library","snapshot-library","snapshot-attachment","snapshot-paper"] {
        let mut selection = base.clone();
        match field {
            "top-library" => selection["libraryIdentity"] = json!("zotero:OTHER-INSTANCE:user"),
            "snapshot-library" => selection["sourceSnapshot"]["libraryIdentity"] = json!("zotero:OTHER-INSTANCE:user"),
            "snapshot-attachment" => selection["sourceSnapshot"]["attachmentKey"] = json!("ATTACHB1"),
            _ => selection["sourceSnapshot"]["paperId"] = json!("zotero-PAPER002"),
        }
        let error = f.core.call("context.build",json!({"question":"Explain","scope":{"kind":"selection"},"selection":selection})).unwrap_err();
        assert!(error.contains("另一个文献库") || error.contains("身份与选文不一致"),"{field}: {error}");
    }
}

#[test]
fn conflicting_selection_hashes_do_not_choose_one_as_current() {
    let f = Fixture::new();
    let original = f.check(None)["snapshot"].clone();
    let error = f.core.call("context.build",json!({"question":"Explain","scope":{"kind":"selection"},"selection":{"paperId":f.paper_id,"attachmentKey":"ATTACHA1","attachmentSha256":hash(&pdf("Other source",2)),"sourceSnapshot":original,"page":1,"quote":"Selected paragraph"}})).unwrap_err();
    assert!(error.contains("不一致"),"{error}");
}

#[test]
fn user_text_without_attachment_identity_has_unknown_source_and_no_pdf_link() {
    let f = Fixture::new();
    let original = f.check(None)["snapshot"].clone();
    let before = f.server.requests.lock().unwrap().len();
    for media in ["text/plain","text/html"] {
        let result = f.core.call("context.build",json!({"question":"Explain","scope":{"kind":"selection"},"selection":{"paperId":f.paper_id,"page":2,"quote":"User supplied wording","mediaType":media,"sourceSnapshot":original}})).unwrap();
        let item = &result["items"][0];
        assert_eq!(item["page"],2);
        assert_eq!(item["pageLinkable"],false);
        assert_eq!(item["pageStatus"],"unknown");
        assert!(item["sourceSnapshot"].is_null() && item["attachmentSha256"].is_null() && item["libraryIdentity"].is_null());
        assert_eq!(item["selectionSnapshot"],original,"claims remain separate from verified sources");
        assert_eq!(result["partialCoverage"],true);
        assert_eq!(result["sources"][0]["cause"],"selection-source-unverified");
    }
    assert_eq!(f.server.requests.lock().unwrap().len(),before);
}

#[test]
fn an_empty_residual_selection_does_not_check_a_missing_pdf() {
    let f = Fixture::new();
    let result = f.core.call("context.build",json!({"question":"Explain","scope":{"kind":"attachment","paperId":f.paper_id,"attachmentKey":"ATTACHA1"},"sourcesOnly":true,"selection":{"paperId":f.paper_id,"attachmentKey":"MISSING1","page":1,"quote":" "}})).unwrap();
    assert_eq!(result["coverage"]["selection"],0);
    assert!(result["items"].as_array().unwrap().is_empty());
}

#[test]
fn changed_parent_is_not_a_deleted_attachment_or_a_new_content_version() {
    let f = Fixture::new();
    f.server.state.lock().unwrap().items[1]["version"] = json!(1);
    let original = f.check(None);
    let session = json!({"id":"stable-session","paperId":f.paper_id,"sources":[original["snapshot"]],"messages":[{"question":"Original association"}]});
    f.core
        .db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO agent_sessions(id,data,updated_at) VALUES('stable-session',?1,?2)",
            params![session.to_string(), now()],
        )
        .unwrap();
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 11;
        state.items.push(article("PAPER002", 11));
        state.items[1]["version"] = json!(2);
        state.items[1]["data"]["parentItem"] = json!("PAPER002");
    }
    let old = f.check(None);
    assert_eq!(old["usable"], false);
    assert_eq!(old["snapshot"]["contentStatus"], "unavailable");
    assert_eq!(old["associationStatus"], "mapping-changed");
    assert_eq!(old["movedToParentKey"], "PAPER002");
    assert_eq!(
        old["snapshot"]["contentSha256"],
        original["snapshot"]["contentSha256"]
    );
    let history = f
        .core
        .call(
            "sources.snapshot",
            json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"}),
        )
        .unwrap();
    assert_eq!(history["items"][0]["status"], "mapping-changed");
    assert_eq!(history["items"][0]["snapshot"], original["snapshot"]);
    f.core.call("library.search", json!({})).unwrap();
    let selected=f.core.call("sources.check",json!({"paperId":"zotero-PAPER002","attachmentKey":"ATTACHA1","expectedSha256":original["snapshot"]["contentSha256"]})).unwrap();
    assert_eq!(selected["usable"], true);
    assert_eq!(
        selected["snapshot"]["contentVersionId"],
        original["snapshot"]["contentVersionId"]
    );
    assert_eq!(selected["snapshot"]["itemKey"], "PAPER002");
    let kept: String = f
        .core
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT data FROM agent_sessions WHERE id='stable-session'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&kept).unwrap(), session);
    assert_eq!(
        f.core
            .call(
                "sources.status",
                json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"})
            )
            .unwrap()["snapshot"]["associationStatus"],
        "mapping-changed"
    );
}

#[test]
fn incremental_parent_change_marks_old_association_without_global_deletion() {
    let f = Fixture::new();
    let original = f.check(None);
    f.sync();
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 11;
        state.items.push(article("PAPER002", 11));
        state.items[1]["version"] = json!(11);
        state.items[1]["data"]["parentItem"] = json!("PAPER002");
    }
    let synced = f.sync();
    assert_eq!(synced["status"], "synced");
    assert!(!synced["removedKeys"]
        .as_array()
        .unwrap()
        .contains(&json!("ATTACHA1")));
    let old = f
        .core
        .call(
            "sources.status",
            json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"}),
        )
        .unwrap();
    assert_eq!(old["snapshot"]["contentStatus"], "unavailable");
    assert_eq!(old["snapshot"]["associationStatus"], "mapping-changed");
    let selected = f
        .core
        .call(
            "sources.check",
            json!({"paperId":"zotero-PAPER002","attachmentKey":"ATTACHA1"}),
        )
        .unwrap();
    assert_eq!(
        selected["snapshot"]["contentVersionId"],
        original["snapshot"]["contentVersionId"]
    );
    assert_eq!(
        selected["snapshot"]["contentSha256"],
        original["snapshot"]["contentSha256"]
    );
}

#[test]
fn current_pdf_text_wins_over_unverified_parser_cache_and_has_snapshot() {
    let f = Fixture::new();
    let current = f.check(None);
    let sha = current["snapshot"]["contentSha256"].clone();
    f.core.call("fulltext.index.pages",json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1","sha256":sha,"pageCount":2,"pages":[{"page":1,"text":"Synthetic original source paragraph contains calibration evidence."},{"page":2,"text":"Independent second passage."}]})).unwrap();
    crate::attachment_tests::cache(
        &f.caches,
        "101",
        "ATTACHA1",
        "PAPER001",
        &vec!["Unverified unrelated parser calibration words.".into()],
        2,
        "2030-01-01T00:00:00Z",
    );
    let context=f.core.call("context.build",json!({"question":"calibration","scope":{"kind":"attachment","paperId":f.paper_id,"attachmentKey":"ATTACHA1"}})).unwrap();
    assert_eq!(context["sources"][0]["level"], "fulltext-pdf-text");
    assert_eq!(context["items"][0]["sourceSnapshot"]["contentSha256"], sha);
    assert_eq!(context["items"][0]["pageLinkable"], true);
    assert!(text(&context["items"][0], "quote").contains("original"));
}

#[test]
fn unknown_parser_is_withheld_by_default_and_explicit_preview_stays_unverified() {
    let f = Fixture::new();
    f.check(None);
    crate::attachment_tests::cache(
        &f.caches,
        "101",
        "ATTACHA1",
        "PAPER001",
        &vec!["Unverified parser calibration words.".into()],
        2,
        "2030-01-01T00:00:00Z",
    );
    let args = json!({"question":"calibration","scope":{"kind":"attachment","paperId":f.paper_id,"attachmentKey":"ATTACHA1"}});
    let context = f.core.call("context.build", args.clone()).unwrap();
    assert_ne!(context["sources"][0]["level"], "fulltext-mineru");
    assert_eq!(context["sources"][0]["cause"], "mineru-content-unverified");
    let mut preview = args;
    preview["allowUnverifiedParse"] = json!(true);
    let preview = f.core.call("context.build", preview).unwrap();
    assert_eq!(
        preview["sources"][0]["sourceSnapshot"]["contentStatus"],
        "unverified"
    );
    assert_eq!(preview["items"][0]["pageLinkable"], false);
    assert_eq!(preview["items"][0]["sourceSnapshot"]["contentSha256"], "");
}

#[test]
fn parser_declared_wrong_library_or_content_hash_is_not_used() {
    let f = Fixture::new();
    f.check(None);
    let cache = crate::attachment_tests::cache(
        &f.caches,
        "101",
        "ATTACHA1",
        "PAPER001",
        &vec!["Parser calibration words.".into()],
        2,
        "2030-01-01T00:00:00Z",
    );
    let mapping_path = cache.join("_llm_source.json");
    let mut mapping: Value = serde_json::from_slice(&fs::read(&mapping_path).unwrap()).unwrap();
    mapping["contentSha256"] = json!("a".repeat(64));
    fs::write(&mapping_path, mapping.to_string()).unwrap();
    assert_eq!(
        f.core
            .call(
                "mineru.resolve",
                json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"})
            )
            .unwrap()["status"],
        "content-mismatch"
    );
    mapping["contentSha256"] = Value::Null;
    mapping["libraryIdentity"] = json!("other-library");
    fs::write(mapping_path, mapping.to_string()).unwrap();
    f.core.mineru_invalidate();
    assert_eq!(
        f.core
            .call(
                "mineru.resolve",
                json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"})
            )
            .unwrap()["status"],
        "library-mismatch"
    );
}

#[test]
fn full_and_incremental_commits_keep_human_state_and_authoritative_empty_memberships() {
    let f = Fixture::new();
    assert_eq!(f.sync()["checkpoint"], 10);
    f.core.call("attachments.set",json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1","role":"original","preferred":true})).unwrap();
    f.core
        .call(
            "workspace.set",
            json!({"agentInput":"Unsubmitted question","selectedPage":2}),
        )
        .unwrap();
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 11;
        state.items[0]["version"] = json!(11);
        state.items[0]["data"]["tags"] = json!([]);
        state.items[0]["data"]["collections"] = json!([]);
        state.items[1]["version"] = json!(11);
        state.items[1]["data"]["title"] = json!("Renamed title");
    }
    let result = f.sync();
    assert_eq!(result["status"], "synced");
    assert_eq!(result["checkpoint"], 11);
    assert_eq!(result["state"]["incremental"], true);
    assert_eq!(f.core.paper(&f.paper_id).unwrap()["tags"], json!([]));
    assert_eq!(f.core.paper(&f.paper_id).unwrap()["collections"], json!([]));
    assert_eq!(
        f.core.attachment_state(&f.paper_id, "ATTACHA1").unwrap()["role"],
        "original"
    );
    assert_eq!(
        f.core.paper_state(&f.paper_id).unwrap()["preferredAttachmentKey"],
        "ATTACHA1"
    );
    assert_eq!(
        f.core.call("workspace.get", json!({})).unwrap()["agentInput"],
        "Unsubmitted question"
    );
    assert!(f
        .server
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|request| request.contains("since=10")));
}

#[test]
fn refresh_counts_existing_changes_and_leaves_unchanged_cache_untouched() {
    let f = Fixture::new();
    let initial = f.sync();
    assert_eq!(initial["counts"]["added"], 0);
    assert_eq!(initial["counts"]["updated"], 0);
    assert_eq!(initial["journalPaperIds"], json!([]));
    let cached = f.core.paper(&f.paper_id).unwrap();
    f.core.db.lock().unwrap().execute("UPDATE zotero_sync_state SET version=0", []).unwrap();
    let full = f.sync();
    assert_eq!(full["counts"], json!({"added":0,"updated":0,"removed":0,"attachments":0,"notes":0,"collections":0}));
    assert_eq!(f.core.paper(&f.paper_id).unwrap(), cached);
    {
        let mut state=f.server.state.lock().unwrap();
        state.version=11;
        state.items[0]["version"]=json!(11);
        state.items[0]["data"]["ISSN"]=json!("0036-8075");
        state.items[0]["data"]["creators"]=json!([{"firstName":"New","lastName":"Author","creatorType":"author"}]);
        state.items.push(article("PAPER002",11));
    }
    let changed=f.sync();
    assert_eq!(changed["counts"]["added"],1);
    assert_eq!(changed["counts"]["updated"],1);
    assert_eq!(changed["journalPaperIds"].as_array().unwrap().len(),2);
    assert_eq!(f.core.paper(&f.paper_id).unwrap()["issn"],"0036-8075");
    assert!(f.core.paper(&f.paper_id).unwrap()["authors"].to_string().contains("Author"));
    let current=f.sync();
    assert_eq!(current["counts"]["added"],0);
    assert_eq!(current["counts"]["updated"],0);
    assert_eq!(current["journalPaperIds"],json!([]));
}

#[test]
fn attachment_only_sync_does_not_refresh_journals() {
    let f=Fixture::new();f.sync();
    {
        let mut state=f.server.state.lock().unwrap();state.version=11;
        state.items[1]["version"]=json!(11);state.items[1]["data"]["title"]=json!("Changed attachment title");
    }
    let result=f.sync();
    assert_eq!(result["counts"]["attachments"],1);
    assert!(!result["changedPaperIds"].as_array().unwrap().is_empty());
    assert_eq!(result["journalPaperIds"],json!([]));
}

#[test]
fn full_refresh_detects_author_and_issn_changes_without_item_versions() {
    let f=Fixture::new();
    {
        let mut state=f.server.state.lock().unwrap();
        state.items[0]["version"]=Value::Null;
    }
    f.sync();
    {
        let mut state=f.server.state.lock().unwrap();
        state.items[0]["data"]["ISSN"]=json!("2049-3630");
        state.items[0]["data"]["creators"]=json!([{"name":"Synthetic Author","creatorType":"author"}]);
        state.items[0]["data"]["tags"]=json!([]);
    }
    f.core.db.lock().unwrap().execute("UPDATE zotero_sync_state SET version=0", []).unwrap();
    let changed=f.sync();
    assert_eq!(changed["counts"]["added"],0);
    assert_eq!(changed["counts"]["updated"],1);
    let paper=f.core.paper(&f.paper_id).unwrap();
    assert_eq!(paper["issn"],"2049-3630");
    assert_eq!(paper["tags"],json!([]));
    f.core.db.lock().unwrap().execute("UPDATE zotero_sync_state SET version=0", []).unwrap();
    assert_eq!(f.sync()["counts"]["updated"],0);
}

#[test]
fn manual_refresh_updates_without_resuming_paused_automatic_sync() {
    let f=Fixture::new();
    f.sync();
    f.core.call("zotero.sync.pause",json!({})).unwrap();
    {
        let mut state=f.server.state.lock().unwrap();
        state.version=11;
        state.items[0]["version"]=json!(11);
        state.items[0]["data"]["title"]=json!("Updated while automatic sync is paused");
    }
    let result=f.core.call("zotero.sync",json!({"force":true,"manual":true})).unwrap();
    assert_eq!(result["status"],"synced");
    assert_eq!(result["counts"]["updated"],1);
    assert_eq!(f.core.call("zotero.sync.status",json!({})).unwrap()["paused"],true);
    assert_eq!(f.core.call("zotero.sync",json!({})).unwrap()["status"],"paused");
}

#[test]
fn deletion_404_uses_complete_keys_and_never_deletes_local_notes() {
    let f = Fixture::new();
    let snapshot = f.check(None);
    assert_eq!(f.sync()["checkpoint"], 10);
    f.core
        .call(
            "notes.save",
            json!({"paperId":f.paper_id,"title":"Keep","content":"Persisted independently"}),
        )
        .unwrap();
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 11;
        state.items.retain(|item| item["key"] != "ATTACHA1");
    }
    let result = f.sync();
    assert_eq!(result["status"], "synced");
    assert_eq!(
        result["state"]["deletionMethod"],
        "complete-key-reconciliation"
    );
    assert!(result["removedKeys"]
        .as_array()
        .unwrap()
        .contains(&json!("ATTACHA1")));
    assert_eq!(
        f.core
            .call(
                "sources.status",
                json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"})
            )
            .unwrap()["snapshot"]["contentStatus"],
        "deleted"
    );
    assert_eq!(
        f.core
            .call(
                "sources.snapshot",
                json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"})
            )
            .unwrap()["items"][0]["snapshot"],
        snapshot["snapshot"]
    );
    assert_eq!(
        f.core.notes(&f.paper_id).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn short_page_cannot_advance_checkpoint_or_partially_overwrite_cache() {
    let f = Fixture::new();
    f.sync();
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 11;
        state.items = (0..250)
            .map(|index| article(&format!("P{index:07}"), 11))
            .collect();
        state.short_page_at = Some(100);
    }
    let result = f.sync();
    assert_eq!(result["status"], "failed");
    assert_eq!(result["checkpoint"], 10);
    assert!(text(&result, "error").contains("短页"));
    assert!(f.core.paper("zotero-P0000000").is_err());
    assert_eq!(f.core.paper(&f.paper_id).unwrap()["version"], 10);
    f.server.state.lock().unwrap().short_page_at = None;
    assert_eq!(f.sync()["checkpoint"], 11);
}

#[test]
fn library_version_drift_during_paging_keeps_old_checkpoint_and_rows() {
    let f = Fixture::new();
    f.sync();
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 11;
        state.items = (0..250)
            .map(|index| article(&format!("P{index:07}"), 11))
            .collect();
        state.drift_page_at = Some(100);
    }
    let result = f.sync();
    assert_eq!(result["status"], "failed");
    assert_eq!(result["checkpoint"], 10);
    assert!(f.core.paper("zotero-P0000000").is_err());
    assert!(text(&result, "error").contains("库版本"));
}

#[test]
fn cancellation_between_pages_keeps_checkpoint_and_can_retry() {
    let f = Fixture::new();
    f.sync();
    let core = f.core.clone();
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 11;
        state.items = (0..250)
            .map(|index| article(&format!("P{index:07}"), 11))
            .collect();
        state.hook = Some(Arc::new(move |path| {
            if path.contains("start=100") {
                core.call("request.cancel", json!({"requestId":"cancel-sync"}))
                    .unwrap();
            }
        }));
    }
    let result = f
        .core
        .call(
            "zotero.sync",
            json!({"force":true,"reconcile":true,"requestId":"cancel-sync"}),
        )
        .unwrap();
    assert_eq!(result["status"], "cancelled");
    assert_eq!(result["checkpoint"], 10);
    assert!(f.core.paper("zotero-P0000000").is_err());
    f.server.state.lock().unwrap().hook = None;
    assert_eq!(f.sync()["checkpoint"], 11);
}

#[test]
fn a_newer_completed_sync_prevents_an_older_response_from_committing() {
    let f = Fixture::new();
    f.sync();
    let core = f.core.clone();
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 11;
        state.items[0]["version"] = json!(11);
        state.items[0]["data"]["title"] = json!("Older response title");
        state.hook = Some(Arc::new(move |path| {
            if path.contains("limit=100&start=0") && path.contains("since=10") {
                let library = core.ensure_library_binding().unwrap();
                let mut db = core.db.lock().unwrap();
                let tx = db.transaction().unwrap();
                let state = json!({"status":"synced","paused":false,"checkpoint":12,"operationId":"newer-completed-operation"});
                tx.execute(
                    "UPDATE zotero_sync_state SET version=12,data=?1 WHERE library_identity=?2",
                    params![state.to_string(), library],
                )
                .unwrap();
                let mut paper: Value = serde_json::from_str(
                    &tx.query_row(
                        "SELECT metadata FROM papers WHERE zotero_key='PAPER001'",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                    .unwrap(),
                )
                .unwrap();
                paper["title"] = json!("Newer committed title");
                paper["version"] = json!(12);
                tx.execute("UPDATE papers SET metadata=?1,title='Newer committed title' WHERE zotero_key='PAPER001'",[paper.to_string()]).unwrap();
                tx.commit().unwrap();
            }
        }));
    }
    let result = f.sync();
    assert_eq!(result["status"], "superseded");
    assert_eq!(result["checkpoint"], 12);
    assert_eq!(
        f.core.paper(&f.paper_id).unwrap()["title"],
        "Newer committed title"
    );
}

#[test]
fn paused_sync_and_checkpoint_survive_reopening_without_http() {
    let f = Fixture::new();
    f.sync();
    f.core.call("zotero.sync.pause", json!({})).unwrap();
    let reopened = Core::open(f.temp.path().join("workspace")).unwrap();
    let requests = f.server.requests.lock().unwrap().len();
    assert_eq!(
        reopened.call("zotero.sync", json!({})).unwrap()["status"],
        "paused"
    );
    assert_eq!(f.server.requests.lock().unwrap().len(), requests);
    assert_eq!(
        reopened.call("zotero.sync.status", json!({})).unwrap()["checkpoint"],
        10
    );
    assert_eq!(
        reopened.call("zotero.sync.status", json!({})).unwrap()["paused"],
        true
    );
    reopened.call("zotero.sync.resume", json!({})).unwrap();
    assert_eq!(
        reopened.call("zotero.sync", json!({"force":true})).unwrap()["status"],
        "synced"
    );
}

#[test]
fn older_object_responses_cannot_replace_newer_metadata_or_attachment_rows() {
    let f = Fixture::new();
    f.sync();
    f.core.call("triage.set", json!({"paperId":f.paper_id,"status":"Reading"})).unwrap();
    {
        let mut state = f.server.state.lock().unwrap();
        state.items[0]["version"] = json!(9);
        state.items[0]["data"]["title"] = json!("Older title");
        state.items[1]["version"] = json!(9);
        state.items[1]["data"]["filename"] = json!("old.pdf");
    }
    let refreshed = f
        .core
        .call("paper.detail", json!({"paperId":f.paper_id}))
        .unwrap();
    assert_ne!(refreshed["paper"]["title"], "Older title");
    assert_eq!(refreshed["attachments"][0]["filename"], "paper.pdf");
    assert_eq!(refreshed["paper"]["status"], "Reading");
}

#[test]
fn different_library_server_never_reuses_identical_keys() {
    let f = Fixture::new();
    f.check(None);
    f.server.state.lock().unwrap().server_id = "TESTINSTANCEB".into();
    let result = f.core.call(
        "sources.check",
        json!({"paperId":f.paper_id,"attachmentKey":"ATTACHA1"}),
    );
    assert!(result.is_err() || result.as_ref().unwrap()["usable"] == false);
    assert_eq!(
        f.core.paper(&f.paper_id).unwrap()["title"],
        "Synthetic article PAPER001"
    );
}

#[test]
fn capability_probe_reports_advertised_writes_without_performing_them() {
    let f = Fixture::new();
    let result = f.core.call("zotero.capabilities", json!({})).unwrap();
    assert_eq!(result["incrementalRead"]["status"], "supported");
    assert_eq!(result["deletionsRead"]["status"], "not-supported");
    assert_eq!(result["notes"]["create"]["status"], "advertised");
    assert_eq!(result["notes"]["update"]["status"], "advertised");
    assert_eq!(result["writeAuthorization"]["authorized"], false);
    assert_eq!(result["serverVersion"], 10);
    assert!(f
        .server
        .requests
        .lock()
        .unwrap()
        .iter()
        .all(|request| request.starts_with("GET ") || request.starts_with("OPTIONS ")));
}
