//! Public Core operations against a separate GET-only synthetic Zotero for each test.
//! All PDF bytes and Workbench databases belong to the temporary test fixture.
use super::*;
use crate::attachment_tests::pdf;
use std::{
    fs,
    io::{Read, Write},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

const PAPER: &str = "ANNPAP01";
const A: &str = "ANNATTA1";
const B: &str = "ANNATTB1";
const ANNO: &str = "ANNOKEY1";
static INSTANCE: AtomicUsize = AtomicUsize::new(1);

#[derive(Clone)]
struct State {
    items: Vec<Value>,
    version: u64,
    server_id: String,
    fault: String,
    parent_version_drift: bool,
    parent_reads: usize,
    remote_gateway_404: bool,
}
struct FakeZotero {
    url: String,
    state: Arc<Mutex<State>>,
    requests: Arc<Mutex<Vec<String>>>,
}
impl FakeZotero {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            items: vec![
                json!({"key":PAPER,"version":10,"data":{"itemType":"journalArticle","title":"Synthetic annotation API study","creators":[],"collections":[],"tags":[]}}),
                attachment(A),
                attachment(B),
                annotation(ANNO, A, 10),
                annotation("ANNOKEYB", B, 10),
            ],
            version: 20,
            server_id: format!("ANNTEST{:08}", INSTANCE.fetch_add(1, Ordering::Relaxed)),
            fault: String::new(),
            parent_version_drift: false,
            parent_reads: 0,
            remote_gateway_404: false,
        }));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let shared = state.clone();
        let log = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 2048];
                while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => bytes.extend_from_slice(&chunk[..count]),
                    }
                }
                let head = String::from_utf8_lossy(&bytes);
                let mut words = head.split_whitespace();
                let method = words.next().unwrap_or("");
                let target = words.next().unwrap_or("/");
                log.lock().unwrap().push(format!("{method} {target}"));
                let named = head.lines().find_map(|line| {
                    line.split_once(':')
                        .filter(|(key, _)| key.eq_ignore_ascii_case("zotero-server-id"))
                        .map(|(_, value)| value.trim())
                });
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                let state = {
                    let mut state = shared.lock().unwrap();
                    if path == format!("/api/users/0/items/{A}") {
                        state.parent_reads += 1;
                    }
                    state.clone()
                };
                let parameter = |name: &str| {
                    query
                        .split('&')
                        .find_map(|part| part.strip_prefix(&format!("{name}=")))
                        .and_then(|value| value.parse::<usize>().ok())
                };
                let start = parameter("start").unwrap_or(0);
                let limit = parameter("limit").unwrap_or(25);
                let annotation_endpoint = path == "/api/users/0/items"
                    && query
                        .split('&')
                        .any(|parameter| parameter == "itemType=annotation");
                let mut total = None;
                let mut status = 200;
                let mut version = Some(state.version);
                let mut body = if method != "GET" {
                    status = 405;
                    json!({"error":"synthetic server accepts GET only"})
                } else if named.is_some_and(|id| id != state.server_id) {
                    status = 412;
                    Value::Null
                } else if path == "/api/" || path == "/api" {
                    json!({})
                } else if path == "/connector/ping" {
                    json!("ok")
                } else if path == "/api/users/0/items/top" || path == "/api/users/0/items" {
                    let items: Vec<Value> = state
                        .items
                        .iter()
                        .filter(|item| {
                            path.ends_with("/items") || item["data"]["parentItem"].is_null()
                        })
                        .filter(|item| {
                            !annotation_endpoint || item["data"]["itemType"] == "annotation"
                        })
                        .cloned()
                        .collect();
                    total = Some(items.len());
                    json!(items
                        .into_iter()
                        .skip(start)
                        .take(limit)
                        .collect::<Vec<_>>())
                } else if path == "/api/users/0/collections" {
                    total = Some(0);
                    json!([])
                } else if let Some(rest) = path.strip_prefix("/api/users/0/items/") {
                    if let Some(parent) = rest.strip_suffix("/children") {
                        let items: Vec<Value> = state
                            .items
                            .iter()
                            .filter(|item| item["data"]["parentItem"] == parent)
                            .cloned()
                            .collect();
                        total = Some(items.len());
                        json!(items
                            .into_iter()
                            .skip(start)
                            .take(limit)
                            .collect::<Vec<_>>())
                    } else if state.remote_gateway_404 && rest == ANNO {
                        status = 404;
                        Value::Null
                    } else {
                        match state.items.iter().find(|item| item["key"] == rest) {
                            Some(item) => item.clone(),
                            None => {
                                status = 404;
                                Value::Null
                            }
                        }
                    }
                } else {
                    status = 404;
                    Value::Null
                };
                if annotation_endpoint {
                    match state.fault.as_str() {
                        "offline" => {
                            status = 503;
                            body = Value::Null;
                            total = None;
                        }
                        "gateway-404" => {
                            status = 404;
                            body = Value::Null;
                            total = None;
                        }
                        "short" => body = json!([]),
                        "missing-total" => total = None,
                        "missing-version" => version = None,
                        "version-drift" if start > 0 => version = Some(state.version + 1),
                        "wrong-parent" => body[0]["data"]["parentItem"] = json!(B),
                        _ => {}
                    }
                }
                if state.parent_version_drift
                    && path == format!("/api/users/0/items/{A}")
                    && state.parent_reads % 2 == 0
                {
                    version = Some(state.version + 1);
                }
                let body = body.to_string();
                let mut headers=format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nZotero-API-Version: 3\r\nX-Zotero-Version: 10.0.8\r\nZotero-Server-ID: {}\r\nConnection: close\r\n",body.len(),state.server_id);
                if let Some(total) = total {
                    headers.push_str(&format!("Total-Results: {total}\r\n"));
                }
                if let Some(version) = version {
                    headers.push_str(&format!("Last-Modified-Version: {version}\r\n"));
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
fn attachment(key: &str) -> Value {
    json!({"key":key,"version":10,"data":{"itemType":"attachment","parentItem":PAPER,"filename":format!("{key}.pdf"),
        "title":key,"contentType":"application/pdf","linkMode":"imported_file"}})
}
fn annotation(key: &str, parent: &str, version: u64) -> Value {
    json!({"key":key,"version":version,"data":{"itemType":"annotation","parentItem":parent,"annotationType":"highlight",
        "annotationText":"Synthetic PDF selected line","annotationComment":"Remote original comment","annotationColor":"#ffd400",
        "annotationPosition":json!({"pageIndex":0,"rects":[[20,30,100,50]]}).to_string(),"annotationPageLabel":"iii","annotationSortIndex":"00000|000000",
        "dateModified":"2026-11-26T00:00:00Z","originalExtra":{"retained":true}}})
}
struct Fixture {
    temp: tempfile::TempDir,
    core: Core,
    server: FakeZotero,
    paper_id: String,
    data_dir: std::path::PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("synthetic-zotero");
        for key in [A, B] {
            fs::create_dir_all(data_dir.join("storage").join(key)).unwrap();
            fs::write(
                data_dir
                    .join("storage")
                    .join(key)
                    .join(format!("{key}.pdf")),
                pdf("Synthetic PDF selected line", 3),
            )
            .unwrap();
        }
        let server = FakeZotero::start();
        let core = Core::open(temp.path().join("synthetic-vault")).unwrap();
        core.put_setting("zoteroProfileDiscovery", &json!(false))
            .unwrap();
        core.put_setting("zoteroUrl", &json!(server.url)).unwrap();
        core.put_setting("zoteroDataDir", &json!(data_dir)).unwrap();
        core.put_setting("mineruRoot", &json!(temp.path().join("synthetic-mineru")))
            .unwrap();
        let papers = core.call("library.search", json!({"limit":10})).unwrap();
        let paper_id = text(&papers["items"][0], "id").to_string();
        assert_eq!(paper_id, format!("zotero-{PAPER}"));
        Self {
            temp,
            core,
            server,
            paper_id,
            data_dir,
        }
    }
    fn import(&self, key: &str) -> Value {
        self.core
            .call(
                "annotations.sync.import",
                json!({"paperId":self.paper_id,"attachmentKey":key}),
            )
            .unwrap()
    }
    fn status(&self, key: &str) -> Value {
        self.core
            .call(
                "annotations.sync.status",
                json!({"paperId":self.paper_id,"attachmentKey":key}),
            )
            .unwrap()
    }
    fn snapshot(&self, key: &str) -> Value {
        self.core
            .call(
                "reader.load",
                json!({"paperId":self.paper_id,"attachmentKey":key}),
            )
            .unwrap()["sourceSnapshot"]
            .clone()
    }
    fn stored(&self, id: &str) -> Value {
        let data: String = self
            .core
            .db
            .lock()
            .unwrap()
            .query_row("SELECT data FROM annotations WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .unwrap();
        serde_json::from_str(&data).unwrap()
    }
    fn assert_read_only(&self) {
        assert!(self
            .server
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|request| request.starts_with("GET ")));
    }
}
fn id(annotation: &Value) -> &str {
    text(annotation, "id")
}
fn anchor_args(annotation: &Value, snapshot: &Value) -> Value {
    json!({"annotationId":annotation["id"],"expectedRevision":annotation["revision"],"selection":{"snapshot":snapshot,
        "attachmentSha256":snapshot["contentSha256"],"page":1,"text":"Synthetic PDF selected line","rects":[{"x":0.1,"y":0.2,"w":0.3,"h":0.05}],
        "pdfPosition":{"pageIndex":0,"rects":[[20,30,100,50]]}}})
}

#[test]
fn public_import_uses_live_raw_parent_and_keeps_creation_sha_unknown() {
    let f = Fixture::new();
    let result = f.import(A);
    let item = &result["items"][0];
    assert_eq!(result["source"], "zotero-local-api");
    assert_eq!(result["completeness"]["complete"], true);
    assert_eq!(result["observedSourceSnapshotMeaning"], "observed-at-pull");
    assert_eq!(
        result["observedSourceSnapshot"]["contentSha256"],
        item["sourceSnapshot"]["contentSha256"]
    );
    assert_eq!(item["parentAttachmentKey"], A);
    assert_eq!(item["remoteOriginal"]["raw"]["data"]["parentItem"], A);
    assert_eq!(
        item["remoteOriginal"]["raw"]["raw"]["data"]["originalExtra"]["retained"],
        true
    );
    assert_eq!(item["associationVerification"], "verified");
    assert_eq!(item["anchorVerification"], "pending");
    assert!(item["attachmentSha256"].is_null());
    assert_eq!(item["sourceSnapshotMeaning"], "observed-at-import");
    let second = f.import(A);
    assert_eq!(second["reused"], 1);
    assert_eq!(second["items"][0]["id"], item["id"]);
    f.assert_read_only();
}

#[test]
fn public_import_rejects_client_provided_trusted_list_snapshot_and_deletion_evidence() {
    let f = Fixture::new();
    let before = f.server.requests.lock().unwrap().len();
    for field in [
        "listing",
        "snapshot",
        "sourceSnapshot",
        "freshSource",
        "deletionEvidence",
        "libraryIdentity",
    ] {
        let mut args = json!({"paperId":f.paper_id,"attachmentKey":A});
        args[field] = json!({"confirmed":true,"complete":true,"writeEnabled":true});
        assert!(
            f.core.call("annotations.sync.import", args).is_err(),
            "{field}"
        );
    }
    assert_eq!(f.server.requests.lock().unwrap().len(), before);
    assert_eq!(f.status(A)["counts"]["annotations"], 0);
    f.assert_read_only();
}

#[test]
fn verified_local_save_retains_original_selection_and_uses_revision_one() {
    let f = Fixture::new();
    let snapshot = f.snapshot(A);
    let saved=f.core.call("reader.annotation.save",json!({"paperId":f.paper_id,"attachmentKey":A,"page":1,
        "text":"Synthetic PDF selected line","sourceSnapshot":snapshot,"expectedSha256":snapshot["contentSha256"],
        "rects":[{"x":0.1,"y":0.2,"w":0.3,"h":0.05}],"color":"#00ff00"})).unwrap();
    assert_eq!(saved["origin"], "workbench");
    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["anchorVerification"], "user-selected");
    assert_eq!(saved["libraryIdentity"], snapshot["libraryIdentity"]);
    assert_eq!(saved["anchorSnapshot"], snapshot);
    assert_eq!(saved["sourceSnapshot"], snapshot);
    assert_eq!(saved["attachmentSha256"], snapshot["contentSha256"]);
    assert_eq!(saved["sync"]["writeEnabled"], false);
    f.assert_read_only();
}

#[test]
fn missing_selection_proof_does_not_borrow_the_current_cached_pdf_sha() {
    let f = Fixture::new();
    f.snapshot(A);
    let saved = f
        .core
        .call(
            "reader.annotation.save",
            json!({"paperId":f.paper_id,"attachmentKey":A,"page":1,"text":"Unverified input"}),
        )
        .unwrap();
    assert_eq!(saved["anchorVerification"], "legacy-unverified");
    assert!(saved["attachmentSha256"].is_null());
    assert!(saved["anchorSnapshot"].is_null());
    assert_eq!(saved["pageLinkable"], false);
    f.assert_read_only();
}

#[test]
fn declared_sha_cannot_override_the_original_selection_snapshot() {
    let f = Fixture::new();
    let snapshot = f.snapshot(A);
    assert!(f
        .core
        .call(
            "reader.annotation.save",
            json!({"paperId":f.paper_id,"attachmentKey":A,"page":1,
        "sourceSnapshot":snapshot,"expectedSha256":"b".repeat(64)})
        )
        .unwrap_err()
        .contains("不一致"));
    assert_eq!(f.status(A)["counts"]["annotations"], 0);
}

#[test]
fn legacy_list_hook_preserves_counts_owner_sha_and_database_json() {
    let f = Fixture::new();
    let snapshot = f.snapshot(A);
    let legacy = json!({"id":"legacy-api-record","paperId":f.paper_id,"attachmentKey":A,"attachmentSha256":snapshot["contentSha256"],
        "page":2,"text":"Legacy original","rects":[{"x":0.1,"y":0.2,"w":0.3,"h":0.1}]});
    f.core
        .db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO annotations(id,paper_id,data) VALUES(?1,?2,?3)",
            params![id(&legacy), f.paper_id, legacy.to_string()],
        )
        .unwrap();
    let listed = f
        .core
        .call(
            "reader.annotation.list",
            json!({"paperId":f.paper_id,"attachmentKey":A}),
        )
        .unwrap();
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        listed["items"][0]["attachmentSha256"],
        legacy["attachmentSha256"]
    );
    assert_eq!(listed["items"][0]["attachmentKey"], A);
    assert_eq!(
        listed["items"][0]["anchorVerification"],
        "legacy-unverified"
    );
    assert_eq!(f.stored(id(&legacy)), legacy);
}

#[test]
fn same_pdf_bytes_on_two_attachments_remain_separate_in_public_ops() {
    let f = Fixture::new();
    let left = f.import(A);
    let right = f.import(B);
    assert_eq!(
        left["items"][0]["sourceSnapshot"]["contentSha256"],
        right["items"][0]["sourceSnapshot"]["contentSha256"]
    );
    assert_ne!(left["items"][0]["id"], right["items"][0]["id"]);
    assert_eq!(left["items"][0]["attachmentKey"], A);
    assert_eq!(right["items"][0]["attachmentKey"], B);
    f.assert_read_only();
}

#[test]
fn reanchor_cannot_use_another_attachment_snapshot_even_with_identical_sha() {
    let f = Fixture::new();
    let imported = f.import(A)["items"][0].clone();
    let other = f.snapshot(B);
    assert!(f
        .core
        .call("reader.annotation.reanchor", anchor_args(&imported, &other))
        .is_err());
    assert_eq!(f.stored(id(&imported))["attachmentKey"], A);
    assert!(f.stored(id(&imported))["attachmentSha256"].is_null());
}

#[test]
fn remote_reanchor_verifies_current_real_parent_and_does_not_treat_gateway_404_as_deletion() {
    for gateway in [false, true] {
        let f = Fixture::new();
        let imported = f.import(A)["items"][0].clone();
        let snapshot = f.snapshot(A);
        if gateway {
            f.server.state.lock().unwrap().remote_gateway_404 = true;
        } else {
            f.server
                .state
                .lock()
                .unwrap()
                .items
                .iter_mut()
                .find(|item| item["key"] == ANNO)
                .unwrap()["data"]["parentItem"] = json!(B);
        }
        assert!(f
            .core
            .call(
                "reader.annotation.reanchor",
                anchor_args(&imported, &snapshot)
            )
            .unwrap_err()
            .contains("真实远端父关联"));
        let saved = f.stored(id(&imported));
        assert_eq!(saved["remoteState"], "present");
        assert!(saved["attachmentSha256"].is_null());
    }
}

#[test]
fn replaced_synthetic_pdf_rejects_old_save_update_and_reanchor_proof() {
    let f = Fixture::new();
    let imported = f.import(A)["items"][0].clone();
    let old = f.snapshot(A);
    let anchored = f
        .core
        .call("reader.annotation.reanchor", anchor_args(&imported, &old))
        .unwrap()["annotation"]
        .clone();
    fs::write(
        f.data_dir.join("storage").join(A).join(format!("{A}.pdf")),
        pdf("Replacement inside the synthetic fixture only", 3),
    )
    .unwrap();
    assert!(f
        .core
        .call(
            "reader.annotation.save",
            json!({"paperId":f.paper_id,"attachmentKey":A,"page":1,"sourceSnapshot":old})
        )
        .is_err());
    assert!(f
        .core
        .call("reader.annotation.reanchor", anchor_args(&anchored, &old))
        .is_err());
    assert!(f
        .core
        .call(
            "reader.annotation.update",
            json!({"annotationId":anchored["id"],"expectedRevision":anchored["revision"],
        "expectedSourceSnapshot":old,"patch":{"comment":"Keep original proof"}})
        )
        .is_err());
    assert_eq!(
        f.stored(id(&anchored))["attachmentSha256"],
        old["contentSha256"]
    );
    f.assert_read_only();
}

#[test]
fn short_offline_and_gateway_annotation_lists_do_not_remove_saved_records() {
    for fault in ["short", "offline", "gateway-404"] {
        let f = Fixture::new();
        let first = f.import(A)["items"][0].clone();
        f.server.state.lock().unwrap().fault = fault.into();
        let result = f.import(A);
        assert_eq!(result["completeness"]["complete"], false, "{fault}");
        assert_eq!(result["remoteDeleted"], 0);
        assert_eq!(result["remoteMissing"], 0);
        assert_eq!(result["items"][0]["id"], first["id"]);
        assert_eq!(result["items"][0]["remoteState"], "present");
        assert!(!result["warning"].is_null());
        f.assert_read_only();
    }
}

#[test]
fn missing_total_version_or_unstable_parent_proof_prevents_missing_marks() {
    for fault in ["missing-total", "missing-version", "parent-version"] {
        let f = Fixture::new();
        let first = f.import(A)["items"][0].clone();
        {
            let mut state = f.server.state.lock().unwrap();
            state.items.retain(|item| item["key"] != ANNO);
            if fault == "parent-version" {
                state.parent_version_drift = true;
            } else {
                state.fault = fault.into();
            }
        }
        let result = f.import(A);
        assert_eq!(result["completeness"]["complete"], false, "{fault}");
        assert_eq!(result["remoteMissing"], 0);
        assert_eq!(f.stored(id(&first))["remoteState"], "present");
        f.assert_read_only();
    }
}

#[test]
fn complete_scoped_absence_only_means_missing_from_attachment() {
    let f = Fixture::new();
    let first = f.import(A)["items"][0].clone();
    f.server
        .state
        .lock()
        .unwrap()
        .items
        .retain(|item| item["key"] != ANNO);
    let result = f.import(A);
    assert_eq!(result["completeness"]["complete"], true);
    assert_eq!(result["remoteMissing"], 1);
    assert_eq!(result["remoteDeleted"], 0);
    assert_eq!(
        f.stored(id(&first))["remoteState"],
        "missing-from-attachment"
    );
    assert_eq!(
        f.stored(id(&first))["remoteOriginal"],
        first["remoteOriginal"]
    );
    f.assert_read_only();
}

#[test]
fn changed_version_between_annotation_pages_keeps_the_previous_complete_state() {
    let f = Fixture::new();
    let first = f.import(A)["items"][0].clone();
    {
        let mut state = f.server.state.lock().unwrap();
        state.fault = "version-drift".into();
        for number in 0..110 {
            state
                .items
                .push(annotation(&format!("ANN{number:05}"), A, 10));
        }
    }
    let result = f.import(A);
    assert_eq!(result["completeness"]["complete"], false);
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    assert_eq!(result["items"][0]["id"], first["id"]);
    assert_eq!(result["state"]["lastCompleteLibraryVersion"], 20);
    assert!(f
        .server
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|request| request.contains("start=100")));
    f.assert_read_only();
}

#[test]
fn actual_parent_mismatch_is_not_rewritten_to_the_requested_key() {
    let f = Fixture::new();
    f.server.state.lock().unwrap().fault = "wrong-parent".into();
    let result = f.import(A);
    assert_eq!(result["items"], json!([]));
    assert_eq!(result["imported"], 0);
    assert_eq!(f.status(A)["counts"]["annotations"], 0);
    let other = f
        .core
        .call(
            "library.annotations",
            json!({"paperId":f.paper_id,"attachmentKey":B}),
        )
        .unwrap();
    let moved = other["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["key"] == ANNO)
        .unwrap();
    assert_eq!(moved["parentAttachmentKey"], B);
    assert_eq!(moved["raw"]["data"]["parentItem"], B);
    {
        let mut state = f.server.state.lock().unwrap();
        state.fault.clear();
        state
            .items
            .iter_mut()
            .find(|item| item["key"] == A)
            .unwrap()["data"]["parentItem"] = json!("OTHERPAP");
    }
    assert!(f
        .core
        .call(
            "library.annotations",
            json!({"paperId":f.paper_id,"attachmentKey":A}),
        )
        .unwrap_err()
        .contains("真实父关联"));
    assert_eq!(f.status(A)["counts"]["annotations"], 0);
    f.assert_read_only();
}

#[test]
fn another_server_instance_cannot_be_read_as_the_previous_library_cache() {
    let f = Fixture::new();
    let first = f.import(A)["items"][0].clone();
    f.server.state.lock().unwrap().server_id = "ANNOTHERINSTANCE".into();
    assert!(f
        .core
        .call(
            "annotations.sync.import",
            json!({"paperId":f.paper_id,"attachmentKey":A})
        )
        .is_err());
    assert_eq!(
        f.stored(id(&first))["remoteOriginal"],
        first["remoteOriginal"]
    );
    f.assert_read_only();
}

#[test]
fn public_update_uses_revision_and_keeps_three_way_remote_conflicts() {
    let f = Fixture::new();
    let imported = f.import(A)["items"][0].clone();
    let snapshot = f.snapshot(A);
    let update_args = json!({"annotationId":imported["id"],"expectedRevision":imported["revision"],"expectedSourceSnapshot":snapshot,
        "patch":{"comment":"Local pending comment","color":"#00ff00"}});
    let edited = f
        .core
        .call("reader.annotation.update", update_args.clone())
        .unwrap()["annotation"]
        .clone();
    assert!(f
        .core
        .call("reader.annotation.update", update_args)
        .is_err());
    {
        let mut state = f.server.state.lock().unwrap();
        state.version = 21;
        let remote = state
            .items
            .iter_mut()
            .find(|item| item["key"] == ANNO)
            .unwrap();
        remote["version"] = json!(11);
        remote["data"]["annotationComment"] = json!("New remote comment");
    }
    let result = f.import(A);
    let saved = &result["items"][0];
    assert_eq!(saved["comment"], "Local pending comment");
    assert_eq!(saved["color"], "#00ff00");
    assert_eq!(
        saved["conflicts"][0]["base"]["comment"],
        "Remote original comment"
    );
    assert_eq!(saved["conflicts"][0]["local"]["comment"], edited["comment"]);
    assert_eq!(
        saved["conflicts"][0]["remote"]["comment"],
        "New remote comment"
    );
    f.assert_read_only();
}

#[test]
fn public_pause_run_resume_and_reopen_are_local_and_never_unlock_writes() {
    let f = Fixture::new();
    let imported = f.import(A)["items"][0].clone();
    let snapshot = f.snapshot(A);
    f.core
        .call(
            "reader.annotation.reanchor",
            anchor_args(&imported, &snapshot),
        )
        .unwrap();
    let before = f.server.requests.lock().unwrap().len();
    let args = json!({"paperId":f.paper_id,"attachmentKey":A,"force":true,"confirmed":true,"writeEnabled":true,"capabilities":{"atomic":true}});
    f.core.call("annotations.sync.pause", args.clone()).unwrap();
    let queued = f.core.call("annotations.sync.run", args.clone()).unwrap();
    assert_eq!(queued["status"], "paused");
    assert_eq!(queued["networkAttempts"], 0);
    let reopened = Core::open(f.temp.path().join("synthetic-vault")).unwrap();
    let state = reopened
        .call("annotations.sync.status", args.clone())
        .unwrap();
    assert_eq!(state["paused"], true);
    assert_eq!(state["queue"].as_array().unwrap().len(), 1);
    let resumed = reopened.call("annotations.sync.resume", args).unwrap();
    assert_eq!(resumed["writeEnabled"], false);
    assert_eq!(resumed["queue"][0]["networkAttempts"], 0);
    assert_eq!(f.server.requests.lock().unwrap().len(), before);
    f.assert_read_only();
}

#[test]
fn public_preview_uses_saved_target_and_stays_write_disabled() {
    let f = Fixture::new();
    let imported = f.import(A)["items"][0].clone();
    let snapshot = f.snapshot(A);
    let saved = f
        .core
        .call(
            "reader.annotation.reanchor",
            anchor_args(&imported, &snapshot),
        )
        .unwrap()["annotation"]
        .clone();
    let result=f.core.call("annotations.sync.preview",json!({"annotationId":saved["id"],"expectedRevision":saved["revision"],
        "target":{"remoteKey":"OTHER001","parentAttachmentKey":B},"force":true,"confirmed":true,"writeEnabled":true})).unwrap();
    assert_eq!(result["target"]["remoteKey"], ANNO);
    assert_eq!(result["target"]["parentAttachmentKey"], A);
    assert_eq!(result["operation"], "update");
    assert_eq!(result["writeEnabled"], false);
    assert_eq!(result["status"], "capability-unverified");
    assert_eq!(result["networkAttempts"], 0);
    f.assert_read_only();
}

#[test]
fn old_unassigned_annotation_can_receive_a_local_comment_without_any_source_lookup() {
    let f = Fixture::new();
    let saved = f
        .core
        .call(
            "reader.annotation.save",
            json!({"paperId":f.paper_id,"page":1,"text":"Unassigned old input"}),
        )
        .unwrap();
    let before = f.server.requests.lock().unwrap().len();
    let edited=f.core.call("reader.annotation.update",json!({"annotationId":saved["id"],"expectedRevision":1,"patch":{"comment":"Local historic comment"}})).unwrap();
    assert!(edited["annotation"]["attachmentSha256"].is_null());
    assert_eq!(
        edited["annotation"]["anchorVerification"],
        "legacy-unverified"
    );
    assert_eq!(f.server.requests.lock().unwrap().len(), before);
    f.assert_read_only();
}

#[test]
fn freshly_saved_local_annotation_can_be_explicitly_queued_without_remote_creation() {
    let f = Fixture::new();
    let snapshot = f.snapshot(A);
    let saved=f.core.call("reader.annotation.save",json!({"paperId":f.paper_id,"attachmentKey":A,"page":1,
        "sourceSnapshot":snapshot,"text":"Synthetic PDF selected line","rects":[{"x":0.1,"y":0.2,"w":0.3,"h":0.05}]})).unwrap();
    let before = f.server.requests.lock().unwrap().len();
    let result = f
        .core
        .call(
            "annotations.sync.run",
            json!({"paperId":f.paper_id,"attachmentKey":A}),
        )
        .unwrap();
    assert_eq!(result["queued"], 1);
    assert_eq!(result["state"]["queue"][0]["operation"], "create");
    assert_eq!(result["state"]["queue"][0]["annotationId"], saved["id"]);
    assert_eq!(result["networkAttempts"], 0);
    assert_eq!(result["state"]["queue"][0]["writeEnabled"], false);
    assert_eq!(f.server.requests.lock().unwrap().len(), before);
    f.assert_read_only();
}

#[test]
fn remote_reanchor_rejects_missing_or_older_current_item_versions() {
    for version in [Value::Null, json!(9)] {
        let f = Fixture::new();
        let imported = f.import(A)["items"][0].clone();
        let snapshot = f.snapshot(A);
        f.server
            .state
            .lock()
            .unwrap()
            .items
            .iter_mut()
            .find(|item| item["key"] == ANNO)
            .unwrap()["version"] = version;
        assert!(f
            .core
            .call(
                "reader.annotation.reanchor",
                anchor_args(&imported, &snapshot)
            )
            .is_err());
        assert_eq!(f.stored(id(&imported)), imported);
        f.assert_read_only();
    }
}

#[test]
fn group_namespace_arguments_are_rejected_before_personal_library_reads() {
    let f = Fixture::new();
    let before = f.server.requests.lock().unwrap().len();
    for extra in [
        json!({"groupId":"123"}),
        json!({"libraryScope":"group"}),
        json!({"libraryId":2}),
        json!({"libraryId":"2"}),
    ] {
        let mut args = json!({"paperId":f.paper_id,"attachmentKey":A});
        for (key, value) in extra.as_object().unwrap() {
            args[key] = value.clone();
        }
        assert!(f
            .core
            .call("annotations.sync.import", args)
            .unwrap_err()
            .contains("群组"));
    }
    assert_eq!(f.server.requests.lock().unwrap().len(), before);
    assert_eq!(f.status(A)["counts"]["annotations"], 0);
}

#[test]
fn unavailable_fixture_pdf_is_not_reported_as_a_current_hash_proof() {
    let f = Fixture::new();
    let imported = f.import(A)["items"][0].clone();
    let snapshot = f.snapshot(A);
    let saved = f
        .core
        .call(
            "reader.annotation.reanchor",
            anchor_args(&imported, &snapshot),
        )
        .unwrap()["annotation"]
        .clone();
    let folder = f.data_dir.join("storage").join(A);
    // The synthetic bytes are retained; no real source PDF is opened or modified.
    let retained = f.temp.path().join("retained-synthetic-folder");
    assert!(folder.starts_with(f.temp.path()) && retained.starts_with(f.temp.path()));
    fs::rename(folder, retained).unwrap();
    let result = f.import(A);
    assert_eq!(result["sourceCheck"]["currentHashVerified"], false);
    assert_eq!(
        result["observedSourceSnapshotMeaning"],
        "last-known-source-state"
    );
    assert_eq!(
        result["items"][0]["attachmentSha256"],
        saved["attachmentSha256"]
    );
    assert_eq!(result["items"][0]["anchorVerification"], "pending");
    f.assert_read_only();
}
