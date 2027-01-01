use super::*;
use std::{
    io::{Read, Write},
    sync::{Arc, Mutex},
};

const MANUAL_NOTE: &str = "<p>A handwritten note that must remain unchanged.</p>";
struct State {
    items: Vec<Value>,
    mode: String,
    requests: Vec<String>,
    created: usize,
    auth: usize,
    truncated: bool,
}
struct Server {
    url: String,
    state: Arc<Mutex<State>>,
}
impl Server {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            items: vec![
                json!({"key":"PAPER001","version":2,"data":{"itemType":"journalArticle","title":"Neutral fixture A","creators":[]}}),
                json!({"key":"PAPER002","version":3,"data":{"itemType":"journalArticle","title":"Neutral fixture B","creators":[]}}),
                json!({"key":"USERNOTE","version":1,"data":{"itemType":"note","parentItem":"PAPER001","note":MANUAL_NOTE,"tags":[]}}),
            ],
            mode: "ok".into(),
            requests: Vec::new(),
            created: 0,
            auth: 0,
            truncated: false,
        }));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => bytes.extend_from_slice(&chunk[..n]),
                    }
                    let raw = String::from_utf8_lossy(&bytes);
                    if let Some(end) = raw.find("\r\n\r\n") {
                        let length = raw
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                let raw = String::from_utf8_lossy(&bytes).to_string();
                let request_line = raw.lines().next().unwrap_or("");
                let mut words = request_line.split_whitespace();
                let method = words.next().unwrap_or("");
                let target = words.next().unwrap_or("");
                let path = target.split('?').next().unwrap_or("");
                let body: Value = raw
                    .split_once("\r\n\r\n")
                    .and_then(|(_, body)| serde_json::from_str(body).ok())
                    .unwrap_or(Value::Null);
                let mut state = shared.lock().unwrap();
                state.requests.push(request_line.to_string());
                let mut total = None;
                let (status, answer) = match (method, path) {
                    ("GET", "/api/") => (200, json!({})),
                    ("GET", "/api/users/0/items/top") => {
                        let items = state
                            .items
                            .iter()
                            .filter(|item| item["data"]["parentItem"].is_null())
                            .cloned()
                            .collect::<Vec<_>>();
                        total = Some(items.len());
                        (200, json!(items))
                    }
                    ("GET", path) if path.starts_with("/api/users/0/items/") => {
                        let rest = path.trim_start_matches("/api/users/0/items/");
                        if let Some(parent) = rest.strip_suffix("/children") {
                            let children = state
                                .items
                                .iter()
                                .filter(|item| item["data"]["parentItem"] == parent)
                                .cloned()
                                .collect::<Vec<_>>();
                            total = Some(if state.truncated { 800 } else { children.len() });
                            let url = url::Url::parse(&format!("http://fixture{target}")).unwrap();
                            let start = url
                                .query_pairs()
                                .find(|(k, _)| k == "start")
                                .and_then(|(_, v)| v.parse::<usize>().ok())
                                .unwrap_or(0);
                            let limit = url
                                .query_pairs()
                                .find(|(k, _)| k == "limit")
                                .and_then(|(_, v)| v.parse::<usize>().ok())
                                .unwrap_or(25);
                            (
                                200,
                                json!(children
                                    .into_iter()
                                    .skip(start)
                                    .take(limit)
                                    .collect::<Vec<_>>()),
                            )
                        } else {
                            state
                                .items
                                .iter()
                                .find(|item| item["key"] == rest)
                                .cloned()
                                .map(|item| (200, item))
                                .unwrap_or((404, json!({})))
                        }
                    }
                    ("POST", "/api/local/authorize") => {
                        state.auth += 1;
                        if state.mode == "denied" {
                            (403, json!({}))
                        } else {
                            (200, json!({"key":"synthetic-once-key","remember":false}))
                        }
                    }
                    ("POST", "/api/users/0/items") => {
                        assert_eq!(body.as_array().map(Vec::len), Some(1));
                        let wanted = &body[0];
                        assert_eq!(wanted["itemType"], "note");
                        assert!(wanted.get("key").is_none() && wanted.get("version").is_none());
                        assert!(raw.contains("synthetic-once-key"));
                        if state.mode == "rejected" {
                            (
                                200,
                                json!({"successful":{},"failed":{"0":{"code":400,"message":"synthetic refusal"}}}),
                            )
                        } else if state.mode == "unknown-absent" {
                            (500, json!({"message":"synthetic lost response"}))
                        } else {
                            state.created += 1;
                            let key = format!("NOTE{:04}", state.created);
                            let item = json!({"key":key,"version":1,"data":wanted});
                            state.items.push(item.clone());
                            if state.mode == "unknown-created" {
                                (500, json!({"message":"synthetic lost response"}))
                            } else {
                                (200, json!({"successful":{"0":item},"failed":{}}))
                            }
                        }
                    }
                    _ => (404, json!({})),
                };
                let answer = answer.to_string();
                let count = total
                    .map(|count| format!("Total-Results: {count}\r\n"))
                    .unwrap_or_default();
                let response = format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nX-Zotero-Version: 10.0.8\r\nZotero-API-Version: 3\r\nZotero-Server-ID: RWBTEST01\r\nLast-Modified-Version: 3\r\n{count}\r\n{answer}",answer.len());
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self { url, state }
    }
    fn posts(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|line| line.starts_with("POST "))
            .cloned()
            .collect()
    }
}
struct Fixture {
    temp: tempfile::TempDir,
    core: Core,
    server: Server,
    paper_a: String,
    paper_b: String,
    args: Value,
}
fn fixture() -> Fixture {
    let server = Server::start();
    let (temp, core) = crate::test_support::core();
    core.put_setting("zoteroUrl", &json!(server.url)).unwrap();
    let paper_a = text(
        &core
            .save_paper(
                json!({"key":"PAPER001","title":"Neutral fixture A","source":"zotero-local-api"}),
            )
            .unwrap(),
        "id",
    )
    .to_string();
    let paper_b = text(
        &core
            .save_paper(
                json!({"key":"PAPER002","title":"Neutral fixture B","source":"zotero-local-api"}),
            )
            .unwrap(),
        "id",
    )
    .to_string();
    core.call("library.attachments", json!({"paperId":paper_a}))
        .unwrap();
    core.call(
        "reading.create",
        json!({"id":"save-fixture","paperId":paper_a,"title":"Synthetic saved turn"}),
    )
    .unwrap();
    let library = text(&core.zotero_library_identity(), "identity").to_string();
    let begun = core.call("reading.begin",json!({"sessionId":"save-fixture","attemptId":"fixture-attempt",
        "question":"What does this synthetic source establish?",
        "context":{"items":[{"reference":"E1","paperId":paper_a,"attachmentKey":"ATTACH01","page":2,
            "pageLinkable":true,"quote":"A neutral fixture demonstrates persistence only.","quoteSource":"pdf-text"}]},
        "sources":[{"paperId":paper_a,"attachmentKey":"ATTACH01","itemKey":"PAPER001","libraryIdentity":library,
            "contentSha256":"fixture-pdf-sha","contentStatus":"current","extractionMethod":"pdf-text"}],
        "generation":{"requested":{"model":"chosen-model","reasoningEffort":"high"}}})).unwrap();
    core.call(
        "reading.event",
        json!({"sessionId":"save-fixture","attemptId":"fixture-attempt","sequence":1,
        "status":"completed","text":"The synthetic passage demonstrates persistence (E1).",
        "generation":{"sent":{"model":"sent-model","reasoningEffort":"low"}}}),
    )
    .unwrap();
    let args = json!({"sessionId":"save-fixture","messageId":begun["assistantMessageId"],
        "attemptId":"fixture-attempt","targetPaperId":paper_a});
    Fixture {
        temp,
        core,
        server,
        paper_a,
        paper_b,
        args,
    }
}
impl Fixture {
    fn enable(&self) {
        self.core
            .put_setting("summaryZoteroWriteEnabled", &json!(true))
            .unwrap();
    }
    fn preview(&self) -> Value {
        self.core
            .call("reading.zotero.preview", self.args.clone())
            .unwrap()
    }
    fn write_args(&self) -> Value {
        let mut args = self.args.clone();
        args["confirmed"] = json!(true);
        args["fingerprint"] = self.preview()["fingerprint"].clone();
        args
    }
    fn write(&self) -> Value {
        self.core
            .call("reading.zotero.write", self.write_args())
            .unwrap()
    }
    fn history(&self) -> Value {
        let value = self
            .core
            .call("reading.get", json!({"sessionId":"save-fixture"}))
            .unwrap();
        json!({"messages":value["messages"],"attempts":value["attempts"],"humanContent":value["note"]["humanContent"]})
    }
}

#[test]
fn preview_is_read_only_and_reuses_disabled_summary_setting() {
    let f = fixture();
    let before = f.history();
    let status = f.core.call("reading.zotero.status", json!({})).unwrap();
    assert_eq!(status["enabled"], false);
    assert_eq!(status["mode"], "manual-create-only");
    let preview = f.preview();
    assert_eq!(preview["target"]["parentKey"], "PAPER001");
    assert_eq!(preview["target"]["confirmedInZotero"], true);
    assert_eq!(preview["canWrite"], false);
    assert!(preview["blockedReasons"].to_string().contains("默认关闭"));
    assert!(f.server.posts().is_empty());
    assert_eq!(f.history(), before);
}

#[test]
fn exact_turn_provenance_keeps_unknown_confirmation_and_verified_page() {
    let f = fixture();
    let preview = f.preview();
    let document = text(&preview["note"], "markdown");
    assert!(document.contains("What does this synthetic source establish?"));
    assert!(document.contains("The synthetic passage demonstrates persistence (E1)."));
    assert!(document.contains("fixture-pdf-sha") && document.contains("ATTACH01"));
    assert!(
        document.contains("chosen-model")
            && document.contains("sent-model")
    );
    assert!(document.contains("\"confirmed\"") && document.contains("\"model\": null"));
    assert!(document.contains("生成开始：") && !document.contains("生成结束：未知"));
    assert_eq!(preview["note"]["tag"], "RWB-Agent-QA");
    let draft = f
        .core
        .reading_zotero_draft(f.core.reading_zotero_turn(&f.args).unwrap(), &f.paper_a)
        .unwrap();
    let evidence = &draft.turn.attempt["context"]["items"][0];
    assert_eq!(evidence["reference"], "E1");
    assert_eq!(evidence["page"], 2);
    assert_eq!(evidence["pageLinkable"], true);
    assert_eq!(evidence["quoteSource"], "pdf-text");
    assert_eq!(evidence["quote"], "A neutral fixture demonstrates persistence only.");
    assert_eq!(draft.turn.attempt["sources"][0]["contentSha256"], "fixture-pdf-sha");
    assert!(!document.contains("**对应证据**"));
    assert!(draft.html.contains("ATTACH01") && draft.html.contains("fixture-pdf-sha"));
    assert!(!draft.html.contains("zotero://open-pdf"));
}

#[test]
fn generating_empty_or_unrelated_answers_cannot_create_a_note() {
    let f = fixture();
    for patch in [
        json!({"messageId":"not-a-message"}),
        json!({"attemptId":"not-an-attempt"}),
        json!({"sessionId":"not-a-session"}),
    ] {
        let mut args = f.args.clone();
        for (k, v) in patch.as_object().unwrap() {
            args[k] = v.clone();
        }
        assert!(f.core.call("reading.zotero.preview", args).is_err());
    }
    let read = f
        .core
        .call("reading.get", json!({"sessionId":"save-fixture"}))
        .unwrap();
    let mut args = f.args.clone();
    args["messageId"] = read["messages"][0]["id"].clone();
    assert!(f.core.call("reading.zotero.preview", args).is_err());
    f.core.call("reading.begin",json!({"sessionId":"save-fixture","attemptId":"second-attempt","question":"An unfinished second question"})).unwrap();
    let second = f
        .core
        .call("reading.get", json!({"sessionId":"save-fixture"}))
        .unwrap();
    let args = json!({"sessionId":"save-fixture","messageId":second["messages"][3]["id"],"attemptId":"second-attempt"});
    assert!(f
        .core
        .call("reading.zotero.preview", args)
        .unwrap_err()
        .contains("等待回答结束"));
    assert!(f.server.posts().is_empty());
}

#[test]
fn no_confirm_off_changed_target_or_changed_fingerprint_send_no_post() {
    let f = fixture();
    let mut args = f.write_args();
    assert!(f
        .core
        .call("reading.zotero.write", args.clone())
        .unwrap_err()
        .contains("默认关闭"));
    f.enable();
    args["confirmed"] = json!(false);
    assert!(f.core.call("reading.zotero.write", args.clone()).is_err());
    args["confirmed"] = json!(true);
    args["fingerprint"] = json!("not-the-preview");
    assert!(f
        .core
        .call("reading.zotero.write", args.clone())
        .unwrap_err()
        .contains("预览不同"));
    args = f.write_args();
    args["targetPaperId"] = json!(f.paper_b);
    assert!(f.core.call("reading.zotero.write", args).is_err());
    assert!(f.server.posts().is_empty());
}

#[test]
fn create_is_once_durable_and_keeps_local_question_answer_and_manual_note() {
    let f = fixture();
    f.enable();
    let history = f.history();
    let saved = f.write();
    assert_eq!(saved["status"], "written");
    assert_eq!(saved["verified"], true);
    assert_eq!(saved["recorded"], true);
    assert_eq!(saved["localKept"], true);
    assert_eq!(f.history(), history);
    assert_eq!(f.write()["status"], "duplicate");
    assert_eq!(f.server.posts().len(), 2);
    assert_eq!(f.server.state.lock().unwrap().created, 1);
    let notes = f.server.state.lock().unwrap().items.clone();
    assert_eq!(
        notes.iter().find(|note| note["key"] == "USERNOTE").unwrap()["data"]["note"],
        MANUAL_NOTE
    );
    let restored = Core::open(f.temp.path()).unwrap();
    let preview = restored
        .call("reading.zotero.preview", f.args.clone())
        .unwrap();
    assert_eq!(preview["duplicate"], true);
    assert_eq!(preview["canWrite"], false);
    assert_eq!(preview["operation"]["state"], "written");
}

#[test]
fn remote_marker_prevents_duplicate_when_local_operation_is_missing() {
    let f = fixture();
    f.enable();
    assert_eq!(f.write()["status"], "written");
    {
        let db = f.core.db.lock().unwrap();
        let mut session = reading::session_row(&db, "save-fixture").unwrap();
        session["zoteroExports"] = json!([]);
        reading::store_session(&db, &mut session).unwrap();
    }
    let before = f.server.posts().len();
    assert_eq!(f.preview()["duplicate"], true);
    assert_eq!(f.write()["status"], "duplicate");
    assert_eq!(f.server.posts().len(), before);
}

#[test]
fn uncertain_create_is_read_back_without_resending() {
    let f = fixture();
    f.enable();
    f.server.state.lock().unwrap().mode = "unknown-created".into();
    let saved = f.write();
    assert_eq!(saved["status"], "written");
    assert_eq!(saved["verified"], true);
    assert_eq!(f.server.state.lock().unwrap().created, 1);
    let before = f.server.posts().len();
    assert_eq!(
        f.core
            .call("reading.zotero.reconcile", f.args.clone())
            .unwrap()["status"],
        "written"
    );
    assert_eq!(f.write()["status"], "duplicate");
    assert_eq!(f.server.posts().len(), before);
}

#[test]
fn missing_marker_after_uncertain_response_stays_blocked_across_restart() {
    let f = fixture();
    f.enable();
    f.server.state.lock().unwrap().mode = "unknown-absent".into();
    let history = f.history();
    assert_eq!(f.write()["status"], "unknown");
    assert_eq!(f.preview()["needsVerification"], true);
    let count = f.server.posts().len();
    assert_eq!(f.write()["status"], "unknown");
    let restored = Core::open(f.temp.path()).unwrap();
    let reconciled = restored
        .call("reading.zotero.reconcile", f.args.clone())
        .unwrap();
    assert_eq!(reconciled["status"], "unknown");
    assert_eq!(reconciled["needsVerification"], true);
    let mut args = f.args.clone();
    args["confirmed"] = json!(true);
    args["fingerprint"] = f.preview()["fingerprint"].clone();
    assert_eq!(
        restored.call("reading.zotero.write", args).unwrap()["status"],
        "unknown"
    );
    assert_eq!(f.server.posts().len(), count);
    assert_eq!(f.history(), history);
}

#[test]
fn denied_and_rejected_results_leave_no_note_and_require_new_confirmation() {
    let f = fixture();
    f.enable();
    let history = f.history();
    f.server.state.lock().unwrap().mode = "denied".into();
    assert_eq!(f.write()["status"], "denied");
    assert_eq!(f.server.state.lock().unwrap().created, 0);
    f.server.state.lock().unwrap().mode = "rejected".into();
    assert_eq!(f.write()["status"], "failed");
    assert_eq!(f.server.state.lock().unwrap().created, 0);
    assert_eq!(f.history(), history);
    assert_eq!(f.preview()["needsVerification"], false);
}

#[test]
fn multi_paper_and_no_evidence_turns_require_explicit_parent_selection() {
    let f = fixture();
    f.core.call("reading.begin",json!({"sessionId":"save-fixture","attemptId":"multi-attempt","question":"Compare two neutral sources",
        "context":{"items":[{"paperId":f.paper_a,"quote":"A"},{"paperId":f.paper_b,"quote":"B"}]}})).unwrap();
    f.core.call("reading.event",json!({"sessionId":"save-fixture","attemptId":"multi-attempt","sequence":1,"status":"completed","text":"A synthetic comparison."})).unwrap();
    let messages = f
        .core
        .call("reading.get", json!({"sessionId":"save-fixture"}))
        .unwrap()["messages"]
        .clone();
    let args = json!({"sessionId":"save-fixture","messageId":messages[3]["id"],"attemptId":"multi-attempt"});
    let preview = f.core.call("reading.zotero.preview", args.clone()).unwrap();
    assert_eq!(preview["requiresTargetSelection"], true);
    assert_eq!(preview["targetCandidates"].as_array().unwrap().len(), 2);
    assert_eq!(preview["note"], Value::Null);
    let mut selected = args;
    selected["targetPaperId"] = json!(f.paper_b);
    assert_eq!(
        f.core.call("reading.zotero.preview", selected).unwrap()["target"]["parentKey"],
        "PAPER002"
    );
    assert!(f.server.posts().is_empty());
}

#[test]
fn no_evidence_and_partial_answer_require_parent_choice_and_keep_status_unknown_pages() {
    for status in ["cancelled", "interrupted", "failed"] {
        let f = fixture();
        f.core
            .call(
                "reading.begin",
                json!({"sessionId":"save-fixture","attemptId":"partial-attempt",
            "question":"A partial synthetic question","context":{"items":[]}}),
            )
            .unwrap();
        f.core
            .call(
                "reading.event",
                json!({"sessionId":"save-fixture","attemptId":"partial-attempt",
            "sequence":1,"status":status,"text":"A partial synthetic answer."}),
            )
            .unwrap();
        let read = f
            .core
            .call("reading.get", json!({"sessionId":"save-fixture"}))
            .unwrap();
        let mut args = json!({"sessionId":"save-fixture","messageId":read["messages"][3]["id"],"attemptId":"partial-attempt"});
        assert_eq!(
            f.core.call("reading.zotero.preview", args.clone()).unwrap()["requiresTargetSelection"],
            true
        );
        args["targetPaperId"] = json!(f.paper_a);
        let preview = f.core.call("reading.zotero.preview", args).unwrap();
        assert!(text(&preview["note"], "markdown").contains("部分内容"));
        assert!(text(&preview["note"], "markdown").contains("保持未知"));
    }
    let f = fixture();
    let mut turn = f.core.reading_zotero_turn(&f.args).unwrap();
    turn.attempt["context"]["items"][0]["page"] = Value::Null;
    let draft = f.core.reading_zotero_draft(turn, &f.paper_a).unwrap();
    assert_eq!(draft.turn.attempt["context"]["items"][0]["page"], Value::Null);
    assert!(!draft.document.contains("**对应证据**"));
    assert!(draft.document.contains("The synthetic passage demonstrates persistence (E1)."));
    assert!(!draft.document.contains("第 2 页"));
    assert!(!draft.html.contains("zotero://open-pdf"));
}

#[test]
fn fixed_attempt_preview_does_not_bind_a_retry_answer() {
    let f = fixture();
    f.enable();
    f.core
        .call(
            "reading.begin",
            json!({"sessionId":"save-fixture","attemptId":"retry-attempt",
        "retryMessageId":f.args["messageId"]}),
        )
        .unwrap();
    f.core
        .call(
            "reading.event",
            json!({"sessionId":"save-fixture","attemptId":"retry-attempt","sequence":1,
        "status":"completed","text":"A different retry answer."}),
        )
        .unwrap();
    let fixed = f.preview();
    assert!(text(&fixed["note"], "markdown").contains("demonstrates persistence"));
    assert!(!text(&fixed["note"], "markdown").contains("different retry answer"));
    let mut current = f.args.clone();
    current.as_object_mut().unwrap().remove("attemptId");
    let latest = f.core.call("reading.zotero.preview", current).unwrap();
    assert_eq!(latest["attemptId"], "retry-attempt");
    assert!(text(&latest["note"], "markdown").contains("different retry answer"));
}

#[test]
fn uncertain_original_content_is_kept_when_a_late_generation_receipt_changes_metadata() {
    let f = fixture();
    f.enable();
    f.server.state.lock().unwrap().mode = "unknown-absent".into();
    assert_eq!(f.write()["status"], "unknown");
    let original = f.preview()["note"]["markdown"].clone();
    f.core
        .call(
            "reading.receipt",
            json!({"sessionId":"save-fixture","attemptId":"fixture-attempt",
        "receipt":{"status":"completed"},"generation":{"confirmed":{"model":"reported-upstream"}}}),
        )
        .unwrap();
    let preview = f.preview();
    assert_eq!(preview["note"]["markdown"], original);
    let before = f.server.posts().len();
    assert_eq!(
        f.core
            .call("reading.zotero.reconcile", f.args.clone())
            .unwrap()["status"],
        "unknown"
    );
    assert_eq!(f.server.posts().len(), before);
}

#[test]
fn incomplete_child_listing_blocks_even_an_enabled_save() {
    let f = fixture();
    f.enable();
    f.server.state.lock().unwrap().truncated = true;
    let preview = f.preview();
    assert_eq!(preview["canWrite"], false);
    assert!(preview["blockedReasons"].to_string().contains("完整"));
    assert!(f.server.posts().is_empty());
}

#[test]
fn malicious_text_is_escaped_and_unverified_or_foreign_pages_do_not_link_to_zotero() {
    let f = fixture();
    let mut turn = f.core.reading_zotero_turn(&f.args).unwrap();
    turn.question = "<script>alert('question')</script>".into();
    turn.attempt["text"] = json!("<img src=x onerror=alert(1)> **a harmless bold token**");
    turn.attempt["context"]["items"][0]["pageLinkable"] = json!(false);
    let draft = f.core.reading_zotero_draft(turn, &f.paper_a).unwrap();
    assert!(!draft.html.contains("<script>") && !draft.html.contains("<img src="));
    assert!(
        draft.html.contains("&lt;script&gt;")
            && draft
                .html
                .contains("<strong>a harmless bold token</strong>")
    );
    assert!(!draft.html.contains("zotero://open-pdf"));
    assert_eq!(draft.turn.attempt["context"]["items"][0]["page"], 2);
    assert_eq!(draft.turn.attempt["context"]["items"][0]["pageLinkable"], false);
    assert!(!draft.document.contains("**对应证据**"));
    let mut turn = f.core.reading_zotero_turn(&f.args).unwrap();
    turn.attempt["sources"][0]["libraryIdentity"] = json!("another-library");
    let draft = f.core.reading_zotero_draft(turn, &f.paper_a).unwrap();
    assert_eq!(draft.turn.attempt["sources"][0]["libraryIdentity"], "another-library");
    assert!(draft.document.contains("another-library"));
    assert!(!draft.html.contains("zotero://open-pdf"));
}

#[test]
fn different_workspace_or_foreign_target_is_refused_before_post() {
    let foreign = fixture();
    foreign.core.save_paper(json!({"key":"PAPER001","title":"Neutral fixture A","libraryIdentity":"different-library"})).unwrap();
    assert!(foreign
        .core
        .call("reading.zotero.preview", foreign.args.clone())
        .unwrap_err()
        .contains("其他 Zotero 文献库"));
    assert!(foreign.server.posts().is_empty());
    let f = fixture();
    {
        let db = f.core.db.lock().unwrap();
        let mut session = reading::session_row(&db, "save-fixture").unwrap();
        session["workspaceId"] = json!("different-workspace");
        reading::store_session(&db, &mut session).unwrap();
    }
    assert!(f
        .core
        .call("reading.zotero.preview", f.args.clone())
        .unwrap_err()
        .contains("工作区"));
    assert!(f.server.posts().is_empty());
}

#[test]
fn malformed_or_child_targets_cannot_be_confirmed() {
    let f = fixture();
    f.enable();
    f.server.state.lock().unwrap().items[0]["data"]["itemType"] = json!("");
    assert_eq!(f.preview()["canWrite"], false);
    assert!(f.preview()["blockedReasons"]
        .to_string()
        .contains("身份或条目类型不完整"));
    f.server.state.lock().unwrap().items[0]["data"]["itemType"] = json!("note");
    assert_eq!(f.preview()["canWrite"], false);
    assert!(f.server.posts().is_empty());
}

#[cfg(windows)]
#[test]
fn exited_authorizing_process_can_be_confirmed_not_created_without_resending() {
    let f = fixture();
    f.enable();
    let draft = f
        .core
        .reading_zotero_draft(f.core.reading_zotero_turn(&f.args).unwrap(), &f.paper_a)
        .unwrap();
    f.core.reading_zotero_reserve(&draft).unwrap();
    {
        let db = f.core.db.lock().unwrap();
        let mut session = reading::session_row(&db, "save-fixture").unwrap();
        session["zoteroExports"][0]["ownerPid"] = json!(u32::MAX);
        reading::store_session(&db, &mut session).unwrap();
    }
    let outcome = f
        .core
        .call("reading.zotero.reconcile", f.args.clone())
        .unwrap();
    assert_eq!(outcome["status"], "not-created");
    assert_eq!(outcome["needsVerification"], false);
    assert!(f.server.posts().is_empty());
    assert_eq!(f.preview()["canWrite"], true);
}

#[test]
fn two_windows_reserve_one_creation() {
    let f = fixture();
    f.enable();
    let args = f.write_args();
    let other = Core::open(f.temp.path()).unwrap();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            barrier.wait();
            f.core.call("reading.zotero.write", args.clone()).unwrap()
        });
        let second = scope.spawn(|| {
            barrier.wait();
            other.call("reading.zotero.write", args.clone()).unwrap()
        });
        let results = [first.join().unwrap(), second.join().unwrap()];
        assert!(results.iter().any(|r| r["status"] == "written"));
        assert!(results
            .iter()
            .all(|r| matches!(text(r, "status"), "written" | "duplicate" | "unknown")));
    });
    assert_eq!(f.server.state.lock().unwrap().created, 1);
    assert_eq!(f.server.state.lock().unwrap().auth, 1);
}

#[test]
fn authorizing_or_creating_reservation_never_causes_a_second_create() {
    let f = fixture();
    f.enable();
    let draft = f
        .core
        .reading_zotero_draft(f.core.reading_zotero_turn(&f.args).unwrap(), &f.paper_a)
        .unwrap();
    assert!(f.core.reading_zotero_reserve(&draft).unwrap().is_none());
    assert_eq!(f.write()["status"], "unknown");
    assert_eq!(
        f.core
            .call("reading.zotero.reconcile", f.args.clone())
            .unwrap()["status"],
        "unknown"
    );
    f.core
        .reading_zotero_record(&draft, "creating", &json!({"status":"pending"}))
        .unwrap();
    assert_eq!(f.write()["status"], "unknown");
    assert!(f.server.posts().is_empty());
}

#[test]
fn wrong_marker_suffix_blocks_duplicates_without_claiming_verified_content() {
    let f = fixture();
    f.enable();
    let draft = f
        .core
        .reading_zotero_draft(f.core.reading_zotero_turn(&f.args).unwrap(), &f.paper_a)
        .unwrap();
    f.server.state.lock().unwrap().mode = "unknown-absent".into();
    assert_eq!(f.write()["status"], "unknown");
    let bad_marker = format!("{}bad-suffix", &draft.marker[..draft.marker.len() - 16]);
    let html = draft.html.replace(&draft.marker, &bad_marker);
    f.server
        .state
        .lock()
        .unwrap()
        .items
        .push(json!({"key":"TAMPER01","version":1,
        "data":{"itemType":"note","parentItem":"PAPER001","note":html,"tags":[]}}));
    let before = f.server.posts().len();
    let preview = f.preview();
    assert_eq!(preview["duplicate"], true);
    assert_eq!(preview["needsVerification"], true);
    assert_eq!(preview["existing"]["verifiedNoteKey"], Value::Null);
    let outcome = f
        .core
        .call("reading.zotero.reconcile", f.args.clone())
        .unwrap();
    assert_eq!(outcome["status"], "unknown");
    assert_eq!(outcome["verified"], false);
    assert_eq!(f.write()["status"], "unknown");
    assert_eq!(f.server.posts().len(), before);
}

#[test]
fn edited_body_with_original_marker_is_not_verified_as_original_preview() {
    let f = fixture();
    f.enable();
    let draft = f
        .core
        .reading_zotero_draft(f.core.reading_zotero_turn(&f.args).unwrap(), &f.paper_a)
        .unwrap();
    f.server.state.lock().unwrap().mode = "unknown-absent".into();
    assert_eq!(f.write()["status"], "unknown");
    let html = draft.html.replace(
        "The synthetic passage demonstrates persistence",
        "An edited passage changes the answer",
    );
    assert!(html.contains(&draft.marker));
    f.server
        .state
        .lock()
        .unwrap()
        .items
        .push(json!({"key":"EDITED01","version":1,
        "data":{"itemType":"note","parentItem":"PAPER001","note":html,"tags":[]}}));
    let before = f.server.posts().len();
    let outcome = f
        .core
        .call("reading.zotero.reconcile", f.args.clone())
        .unwrap();
    assert_eq!(outcome["status"], "unknown");
    assert_eq!(outcome["verified"], false);
    assert_eq!(f.preview()["canWrite"], false);
    assert_eq!(f.server.posts().len(), before);
}

#[test]
fn harmless_zotero_html_wrapping_and_emphasis_normalization_verify_original_content() {
    let f = fixture();
    f.enable();
    let saved = f.write();
    assert_eq!(saved["verified"], true);
    {
        let mut state = f.server.state.lock().unwrap();
        let note = state
            .items
            .iter_mut()
            .find(|item| item["key"] == saved["noteKey"])
            .unwrap();
        let html = text(&note["data"], "note")
            .replace("<strong>", "<b>")
            .replace("</strong>", "</b>");
        note["data"]["note"] = json!(format!("<div data-schema-version=\"9\">{html}</div>"));
    }
    let before = f.server.posts().len();
    let outcome = f
        .core
        .call("reading.zotero.reconcile", f.args.clone())
        .unwrap();
    assert_eq!(outcome["status"], "written");
    assert_eq!(outcome["verified"], true);
    assert_eq!(f.server.posts().len(), before);
}

#[test]
fn local_operation_status_contains_no_body_and_makes_no_remote_requests() {
    let f = fixture();
    f.enable();
    assert_eq!(f.write()["status"], "written");
    let before = f.server.state.lock().unwrap().requests.len();
    let status = f
        .core
        .call("reading.zotero.status", json!({"sessionId":"save-fixture"}))
        .unwrap();
    assert_eq!(status["remoteChecked"], false);
    assert_eq!(status["mode"], "local-history");
    assert_eq!(status["items"][0]["messageId"], f.args["messageId"]);
    assert_eq!(status["items"][0]["attemptId"], "fixture-attempt");
    assert_eq!(status["items"][0]["state"], "written");
    assert_eq!(status["items"][0]["lastVerified"], true);
    assert!(
        !status.to_string().contains("The synthetic passage")
            && !status.to_string().contains("noteMarkdown")
    );
    assert_eq!(f.server.state.lock().unwrap().requests.len(), before);
}
