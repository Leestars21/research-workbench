use super::*;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use zotero_managed::{Capability, SendOutcome, SendRequest};

const SERVER: &str = "fixture-managed-server";
const LIBRARY: &str = "zotero:fixture-managed-server:user";
const PARENT: &str = "PAPER234";
const EXISTING: &str = "NTE23456";

#[derive(Clone)]
enum Reply {
    Normal,
    LoseAfterCommit,
    LoseBeforeCommit,
    RejectBeforeCommit,
    Race(RemoteNote),
}

struct PeerState {
    notes: HashMap<String, RemoteNote>,
    requests: Vec<String>,
    sent: Vec<SendRequest>,
    replies: VecDeque<Reply>,
}

struct FakePeer {
    url: String,
    state: Arc<Mutex<PeerState>>,
}

fn remote(key: &str, content: &str, version: u64) -> RemoteNote {
    RemoteNote {
        key: key.into(),
        parent_item_key: PARENT.into(),
        item_type: "note".into(),
        version,
        html: content.into(),
        server_id: SERVER.into(),
        library_identity: LIBRARY.into(),
    }
}

fn api_value(note: &RemoteNote) -> Value {
    json!({"key":note.key,"version":note.version,"library":{"type":"user","id":1},
        "data":{"itemType":note.item_type,"parentItem":note.parent_item_key,"note":note.html}})
}

impl FakePeer {
    fn new() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(PeerState {
            notes: HashMap::new(),
            requests: Vec::new(),
            sent: Vec::new(),
            replies: VecDeque::new(),
        }));
        let server_state = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0u8; 8192];
                loop {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(length) => bytes.extend_from_slice(&buffer[..length]),
                    }
                    let raw = String::from_utf8_lossy(&bytes);
                    if let Some(end) = raw.find("\r\n\r\n") {
                        let length = raw
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|length| length.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                let raw = String::from_utf8(bytes).unwrap();
                let mut state = server_state.lock().unwrap();
                state.requests.push(raw.clone());
                let response = fake_response(&mut state, &raw);
                drop(state);
                if let Some((status, body)) = response {
                    let body = body.to_string();
                    let response=format!("HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nZotero-Server-ID: {SERVER}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                    let _ = stream.write_all(response.as_bytes());
                }
            }
        });
        Self { url, state }
    }

    fn insert(&self, note: RemoteNote) {
        self.state
            .lock()
            .unwrap()
            .notes
            .insert(note.key.clone(), note);
    }
    fn note(&self, key: &str) -> RemoteNote {
        self.state.lock().unwrap().notes[key].clone()
    }
    fn reply(&self, reply: Reply) {
        self.state.lock().unwrap().replies.push_back(reply);
    }
    fn sent(&self) -> Vec<SendRequest> {
        self.state.lock().unwrap().sent.clone()
    }
    fn requests(&self) -> Vec<String> {
        self.state.lock().unwrap().requests.clone()
    }
}

fn fake_response(state: &mut PeerState, raw: &str) -> Option<(u16, Value)> {
    let mut words = raw.lines().next().unwrap_or("").split_whitespace();
    let method = words.next().unwrap_or("");
    let path = words.next().unwrap_or("");
    if method == "GET" {
        let key = path.strip_prefix("/api/users/0/items/").unwrap_or("");
        if key == PARENT {
            let parent = RemoteNote {
                key: PARENT.into(),
                parent_item_key: String::new(),
                item_type: "journalArticle".into(),
                version: 1,
                html: String::new(),
                server_id: SERVER.into(),
                library_identity: LIBRARY.into(),
            };
            return Some((200, api_value(&parent)));
        }
        return Some(match state.notes.get(key) {
            Some(note) => (200, api_value(note)),
            None => (404, json!({"missing":true})),
        });
    }
    if method != "POST" || !path.starts_with("/__test_atomic/notes/") {
        return Some((405, json!({"error":"test-route-only"})));
    }
    let body = raw.split_once("\r\n\r\n").unwrap().1;
    let request: SendRequest = serde_json::from_str(body).unwrap();
    assert_eq!(
        path,
        format!("/__test_atomic/notes/{}", request.target.note_key)
    );
    assert_eq!(request.target.server_id, SERVER);
    assert_eq!(request.target.library_identity, LIBRARY);
    assert_eq!(request.target.parent_item_key, PARENT);
    state.sent.push(request.clone());
    let reply = state.replies.pop_front().unwrap_or(Reply::Normal);
    match &reply {
        Reply::LoseBeforeCommit => return None,
        Reply::RejectBeforeCommit => {
            return Some((
                503,
                json!({"notExecuted":true,"message":"synthetic rejection"}),
            ))
        }
        Reply::Race(note) => {
            state.notes.insert(note.key.clone(), note.clone());
        }
        _ => {}
    }
    let previous = state.notes.get(&request.target.note_key).cloned();
    let version = match request.kind.as_str() {
        "create" if previous.is_none() => 1,
        "update"
            if previous.as_ref().is_some_and(|previous| {
                Some(previous.version) == request.expected_version
                    && hash(previous.html.as_bytes()) == request.expected_hash
            }) =>
        {
            previous.as_ref().unwrap().version + 1
        }
        _ => {
            return Some(match previous {
                Some(note) => (412, json!({"remote":note})),
                None => (404, json!({"unknown":true})),
            })
        }
    };
    let note = remote(&request.target.note_key, &request.html, version);
    state.notes.insert(note.key.clone(), note.clone());
    if matches!(reply, Reply::LoseAfterCommit) {
        None
    } else {
        Some((200, json!({"remote":note})))
    }
}

struct AtomicAdapter<'a> {
    core: &'a Core,
}

impl Adapter for AtomicAdapter<'_> {
    fn capability(&self) -> Capability {
        Capability {
            status: "verified-test-only",
            write_enabled: true,
            atomic_update: true,
            create_only: true,
            linearizable_reads: true,
            evidence: "synthetic-loopback-atomic-protocol",
            message: "仅测试假服务器，非 Zotero 写入证据",
        }
    }
    fn read(&self, target: &Target, key: &str, note: bool) -> CoreResult<ReadResult> {
        ReadOnlyAdapter::new(self.core).read(target, key, note)
    }
    fn commit(&self, request: &SendRequest) -> SendOutcome {
        let url = format!(
            "{}__test_atomic/notes/{}",
            request.target.endpoint, request.target.note_key
        );
        let response = match self.core.local_http.post(url).json(request).send() {
            Ok(response) => response,
            Err(_) => return SendOutcome::Unknown("synthetic response lost".into()),
        };
        let status = response.status().as_u16();
        let value: Value = match response.json() {
            Ok(value) => value,
            Err(_) => return SendOutcome::Unknown("synthetic incomplete reply".into()),
        };
        match status {
            200 => SendOutcome::Applied(serde_json::from_value(value["remote"].clone()).unwrap()),
            412 => SendOutcome::PreconditionFailed(
                serde_json::from_value(value["remote"].clone()).unwrap(),
            ),
            503 if value["notExecuted"] == true => {
                SendOutcome::Rejected("synthetic request rejected before commit".into())
            }
            _ => SendOutcome::Unknown("synthetic outcome unknown".into()),
        }
    }
}

struct Fixture {
    temp: tempfile::TempDir,
    core: Core,
    peer: FakePeer,
    session_id: String,
    note_id: String,
    paper_id: String,
}

struct AfterReadAdapter<'a> {
    adapter: AtomicAdapter<'a>,
    after_read: &'a dyn Fn(),
}

impl Adapter for AfterReadAdapter<'_> {
    fn capability(&self) -> Capability { self.adapter.capability() }
    fn read(&self, target: &Target, key: &str, note: bool) -> CoreResult<ReadResult> {
        let result = self.adapter.read(target, key, note);
        if note { (self.after_read)(); }
        result
    }
    fn commit(&self, request: &SendRequest) -> SendOutcome { self.adapter.commit(request) }
}

impl Fixture {
    fn new() -> Self {
        let peer = FakePeer::new();
        let (temp, core) = crate::test_support::core();
        core.put_setting("zoteroUrl", &json!(peer.url)).unwrap();
        core.put_setting(
            "zoteroLibraryBinding",
            &json!({"identity":LIBRARY,"serverId":SERVER,
            "libraryScope":"personal-users-0","endpoint":peer.url}),
        )
        .unwrap();
        let paper=core.save_paper(json!({"key":PARENT,"title":"Synthetic managed note fixture","libraryIdentity":LIBRARY})).unwrap();
        let session = core
            .call(
                "reading.create",
                json!({"id":"managed-fixture","paperId":paper["id"],"title":"合成协同测试"}),
            )
            .unwrap()["session"]
            .clone();
        Self {
            temp,
            core,
            peer,
            session_id: text(&session, "id").into(),
            note_id: text(&session, "noteId").into(),
            paper_id: text(&paper, "id").into(),
        }
    }
    fn args(&self) -> Value {
        json!({"sessionId":self.session_id})
    }
    fn preview(&self) -> Value {
        self.core.call("notes.sync.preview", self.args()).unwrap()
    }
    fn bind_new(&self) -> Value {
        let preview = self.preview();
        self.core.call("notes.sync.bind",json!({"sessionId":self.session_id,"previewHash":preview["previewHash"],"confirmed":true})).unwrap()
    }
    fn bind_existing(&self, html: &str, start: usize, end: usize) -> Value {
        self.peer.insert(remote(EXISTING, html, 1));
        let mut args = json!({"sessionId":self.session_id,"noteKey":EXISTING,"range":{"start":start,"end":end}});
        let preview = self.core.call("notes.sync.preview", args.clone()).unwrap();
        args["previewHash"] = preview["previewHash"].clone();
        args["confirmed"] = json!(true);
        self.core.call("notes.sync.bind", args).unwrap()
    }
    fn adapter(&self) -> AtomicAdapter<'_> {
        AtomicAdapter { core: &self.core }
    }
    fn send(&self) -> Value {
        self.core
            .note_sync_test_run(&self.args(), &self.adapter())
            .unwrap()
    }
    fn status(&self) -> Value {
        self.core.call("notes.sync.status", self.args()).unwrap()
    }
    fn reconcile(&self) -> Value {
        self.core
            .note_sync_reconcile_with(&self.args(), &self.adapter())
            .unwrap()
    }
    fn edit_local(&self, content: &str) {
        self.core.call("notes.save",json!({"id":self.note_id,"paperId":self.paper_id,"title":"合成测试笔记","content":content})).unwrap();
        self.core.call("notes.sync.run", self.args()).unwrap();
    }
    fn local_content(&self) -> String {
        self.core.call("reading.get", self.args()).unwrap()["note"]["content"]
            .as_str()
            .unwrap()
            .into()
    }
    fn edit_remote(&self, content: &str) -> RemoteNote {
        let binding = self.status()["binding"].clone();
        let range = range(&binding).unwrap();
        let key = text(&binding["target"], "noteKey");
        let mut note = self.peer.note(key);
        let region = locate(&note.html, &range).unwrap();
        note.html = zotero_managed::replace(
            &region,
            &range,
            &zotero_managed::render(content, "human-edit", note.version + 1),
        );
        note.version += 1;
        self.peer.insert(note.clone());
        note
    }
    fn conflict(&self) -> Value {
        self.bind_new();
        self.send();
        self.edit_local("Local human revision");
        self.edit_remote("Remote human revision");
        self.reconcile()
    }
    fn resolution_args(&self, status: &Value, choice: &str, operation_id: &str) -> Value {
        json!({"sessionId":self.session_id,"operationId":operation_id,"conflictId":status["binding"]["conflict"]["id"],
            "expectedRevision":status["binding"]["revision"],"resolution":choice,"confirmed":true,
            "expectedLocalHash":status["binding"]["conflict"]["local"]["hash"],
            "expectedRemoteHash":status["binding"]["conflict"]["remote"]["hash"]})
    }
}

#[test]
fn production_guard_does_not_read_credentials_authorize_or_post() {
    let fixture = Fixture::new();
    let bound = fixture.bind_new();
    let reads = fixture.peer.requests().len();
    fixture
        .core
        .put_setting("noteSyncWriteEnabled", &json!(true))
        .unwrap();
    fixture
        .core
        .put_setting(
            "zoteroManagedCapabilities",
            &json!({"atomicUpdate":true,"createOnly":true,"verified":true}),
        )
        .unwrap();
    fixture
        .core
        .put_setting("zoteroAuthorizedServers", &json!([{"serverId":SERVER}]))
        .unwrap();
    let args = json!({"bindingId":bound["bindingId"],"confirmed":true,"force":true,"writeEnabled":true,"capability":{"verified":true}});
    let ran = fixture.core.call("notes.sync.run", args.clone()).unwrap();
    let authorization = fixture
        .core
        .call("notes.sync.authorize", args.clone())
        .unwrap();
    let injected = fixture
        .core
        .note_sync_test_run(&args, &ReadOnlyAdapter::new(&fixture.core))
        .unwrap();
    for value in [ran, authorization.clone(), injected] {
        assert_eq!(value["writeEnabled"], false);
        assert_eq!(value["capability"]["status"], "capability-unverified");
        assert_eq!(value["localSaved"], true);
    }
    assert_eq!(authorization["authorized"], false);
    assert_eq!(authorization["nativePromptShown"], false);
    assert_eq!(fixture.peer.requests().len(), reads);
    assert!(fixture.peer.sent().is_empty());
    assert!(fixture
        .peer
        .requests()
        .iter()
        .all(|request| request.starts_with("GET ")));
}

#[test]
fn binding_records_exact_scope_and_replays_without_another_read() {
    let fixture = Fixture::new();
    let preview = fixture.preview();
    let args = json!({"sessionId":fixture.session_id,"previewHash":preview["previewHash"],"confirmed":true});
    let bound = fixture.core.call("notes.sync.bind", args.clone()).unwrap();
    assert_eq!(
        bound["binding"]["target"]["workspaceId"],
        fixture.core.call("workspaces.current", json!({})).unwrap()["id"]
    );
    assert_eq!(bound["binding"]["target"]["libraryIdentity"], LIBRARY);
    assert_eq!(bound["binding"]["target"]["serverId"], SERVER);
    assert_eq!(bound["binding"]["target"]["parentItemKey"], PARENT);
    assert_eq!(bound["binding"]["previewHash"], preview["previewHash"]);
    assert!(valid_key(text(&bound["binding"]["target"], "noteKey")));
    fixture.edit_local("New content after the first bind receipt");
    let reads = fixture.peer.requests().len();
    let reused = fixture.core.call("notes.sync.bind", args).unwrap();
    assert_eq!(reused["reused"], true);
    assert_eq!(
        reused["local"]["markdown"],
        "New content after the first bind receipt"
    );
    assert_eq!(fixture.peer.requests().len(), reads);
    assert_eq!(
        fixture.core.call("status", json!({})).unwrap()["schemaVersion"],
        crate::SCHEMA_VERSION
    );
}

#[test]
fn stale_preview_and_unconfirmed_binding_leave_no_binding() {
    let fixture = Fixture::new();
    let preview = fixture.preview();
    let mut args = json!({"sessionId":fixture.session_id,"previewHash":preview["previewHash"],"confirmed":false});
    assert!(fixture.core.call("notes.sync.bind", args.clone()).is_err());
    fixture.edit_local("Changed after preview");
    args["confirmed"] = json!(true);
    assert!(fixture
        .core
        .call("notes.sync.bind", args)
        .unwrap_err()
        .contains("预览"));
    assert!(
        fixture.core.call("notes.sync.status", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn dirty_queue_is_atomic_and_uses_its_own_revision() {
    let fixture = Fixture::new();
    fixture.bind_new();
    let original = fixture.status();
    {
        let mut db = fixture.core.db.lock().unwrap();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        tx.execute(
            "UPDATE notes SET content='Uncommitted fixture' WHERE id=?1",
            [&fixture.note_id],
        )
        .unwrap();
        queue(&tx, &fixture.note_id).unwrap();
        assert_eq!(
            binding_row(&tx, text(&original, "bindingId")).unwrap()["syncRevision"],
            2
        );
        tx.rollback().unwrap();
    }
    assert_eq!(
        fixture.status()["binding"]["syncRevision"],
        original["binding"]["syncRevision"]
    );
    assert_eq!(fixture.status()["local"]["hash"], original["local"]["hash"]);
    let reading_revision =
        fixture.core.call("reading.get", fixture.args()).unwrap()["note"]["revision"].clone();
    for index in 0..20 {
        fixture.edit_local(&format!("Queued saved content {index}"));
    }
    let status = fixture.status();
    assert_eq!(status["binding"]["syncRevision"], 21);
    assert_eq!(
        status["operations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|operation| pending(operation))
            .count(),
        1
    );
    assert_eq!(status["operations"].as_array().unwrap().len(), 21);
    assert_eq!(
        fixture.core.call("reading.get", fixture.args()).unwrap()["note"]["revision"],
        reading_revision
    );
    assert!(fixture.peer.sent().is_empty());
}

#[test]
fn paused_queue_survives_reopen_and_resume_does_not_enable_production_writes() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture
        .core
        .call("notes.sync.pause", fixture.args())
        .unwrap();
    fixture.edit_local("Saved while paused");
    let reopened = Core::open(fixture.temp.path()).unwrap();
    let status = reopened.call("notes.sync.status", fixture.args()).unwrap();
    assert_eq!(status["binding"]["paused"], true);
    assert_eq!(status["local"]["markdown"], "Saved while paused");
    assert_eq!(status["pendingCount"], 1);
    let resumed = reopened.call("notes.sync.resume", fixture.args()).unwrap();
    assert_eq!(resumed["resumed"], true);
    assert_eq!(resumed["writeEnabled"], false);
    reopened.call("notes.sync.run", fixture.args()).unwrap();
    assert!(fixture.peer.sent().is_empty());
}

#[test]
fn lost_create_response_reopens_and_gets_exact_key_without_duplicate_create() {
    let fixture = Fixture::new();
    let original = fixture.bind_new();
    fixture.peer.reply(Reply::LoseAfterCommit);
    let unknown = fixture.send();
    assert_eq!(unknown["status"], "unknown");
    assert_eq!(unknown["operations"][0]["state"], "unknown");
    assert_eq!(unknown["operations"][0]["frozen"], true);
    let key = text(&original["binding"]["target"], "noteKey");
    assert!(fixture
        .peer
        .note(key)
        .html
        .contains(text(&unknown["operations"][0], "id")));
    let reopened = Core::open(fixture.temp.path()).unwrap();
    assert_eq!(
        reopened.call("notes.sync.status", fixture.args()).unwrap()["status"],
        "unknown"
    );
    let before = fixture.peer.requests().len();
    let reconciled = reopened
        .call("notes.sync.reconcile", fixture.args())
        .unwrap();
    assert_eq!(reconciled["operations"][0]["state"], "completed");
    assert_eq!(reconciled["applied"], true);
    assert_eq!(reconciled["binding"]["baseline"]["remote"]["version"], 1);
    let requests = fixture.peer.requests();
    assert_eq!(requests.len(), before + 1);
    assert!(requests
        .last()
        .unwrap()
        .starts_with(&format!("GET /api/users/0/items/{key} ")));
    fixture.send();
    reopened.call("notes.sync.run", fixture.args()).unwrap();
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn unknown_create_404_keeps_frozen_identity_and_blocks_newer_queue() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.peer.reply(Reply::LoseBeforeCommit);
    let first = fixture.send();
    let operation = first["operations"][0].clone();
    fixture.edit_local("Newer local content while the original result is unknown");
    for _ in 0..3 {
        let status = fixture.send();
        assert_eq!(status["operations"][0]["state"], "unknown");
        assert_eq!(status["operations"][0]["request"], operation["request"]);
        assert_eq!(status["pendingCount"], 2);
        assert_eq!(
            status["local"]["markdown"],
            "Newer local content while the original result is unknown"
        );
    }
    assert_eq!(fixture.peer.sent().len(), 1);
    assert!(fixture
        .peer
        .requests()
        .iter()
        .filter(|request| request.starts_with("GET "))
        .all(|request| request.contains(PARENT)
            || request.contains(text(&operation["request"]["target"], "noteKey"))));
    assert_eq!(
        fixture.status()["binding"]["target"],
        operation["request"]["target"]
    );
}

#[test]
fn retry_keeps_sent_intent_while_new_local_revision_gets_a_new_operation() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.peer.reply(Reply::RejectBeforeCommit);
    let failed = fixture.send();
    assert_eq!(failed["operations"][0]["state"], "retryable");
    let frozen = failed["operations"][0]["request"].clone();
    fixture.edit_local("A later local revision must not alter the frozen request");
    let retried = fixture.send();
    assert_eq!(retried["operations"][0]["request"], frozen);
    assert_eq!(
        retried["operations"][0]["attempts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(retried["operations"][1]["intent"]["kind"], "update");
    assert_eq!(retried["operations"][1]["frozen"], false);
    let completed = fixture.send();
    assert_eq!(completed["inSync"], true);
    let requests = fixture.peer.sent();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].operation_id, requests[1].operation_id);
    assert_eq!(requests[0].html, requests[1].html);
    assert_eq!(requests[0].target, requests[1].target);
    assert_ne!(requests[1].operation_id, requests[2].operation_id);
    assert_eq!(requests[2].kind, "update");
    assert_eq!(requests[2].expected_version, Some(1));
}

#[test]
fn verified_test_read_can_confirm_unchanged_update_but_production_still_does_not_retry() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.send();
    fixture.edit_local("A saved update with its reply lost before commit");
    fixture.peer.reply(Reply::LoseBeforeCommit);
    let unknown = fixture.send();
    let frozen = unknown["operations"][1]["request"].clone();
    assert_eq!(unknown["status"], "unknown");
    let checked = fixture.reconcile();
    assert_eq!(checked["operations"][1]["state"], "retryable");
    fixture.core.call("notes.sync.run", fixture.args()).unwrap();
    assert_eq!(fixture.peer.sent().len(), 2);
    let finished = fixture.send();
    assert_eq!(finished["operations"][1]["state"], "completed");
    assert_eq!(finished["operations"][1]["request"], frozen);
    assert_eq!(fixture.peer.sent().len(), 3);
}

#[test]
fn old_create_acknowledgment_and_late_receipt_do_not_replace_new_local_data() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.peer.reply(Reply::LoseAfterCommit);
    let unknown = fixture.send();
    let old_operation = unknown["operations"][0].clone();
    let old_remote = fixture.peer.note(text(&old_operation["target"], "noteKey"));
    fixture.edit_local("The latest independently saved local revision");
    let readback = fixture.reconcile();
    assert_eq!(
        readback["local"]["markdown"],
        "The latest independently saved local revision"
    );
    assert_eq!(
        readback["binding"]["baseline"]["markdown"],
        old_operation["localMarkdown"]
    );
    assert_eq!(readback["pendingCount"], 1);
    assert_eq!(readback["operations"][1]["intent"]["kind"], "update");
    let latest = fixture.send();
    let late = fixture
        .core
        .note_sync_test_apply(
            text(&old_operation, "id"),
            text(&old_operation["attempts"][0], "id"),
            SendOutcome::Applied(old_remote),
        )
        .unwrap();
    assert_eq!(late["applied"], false);
    assert_eq!(late["binding"]["baseline"], latest["binding"]["baseline"]);
    assert_eq!(late["local"]["hash"], latest["local"]["hash"]);
    assert_eq!(late["binding"]["baseline"]["remote"]["version"], 2);
    assert_eq!(fixture.peer.sent().len(), 2);
}

#[test]
fn atomic_test_create_rejects_a_key_that_appears_after_preview_even_at_version_zero() {
    let fixture = Fixture::new();
    let binding = fixture.bind_new()["binding"].clone();
    let key = text(&binding["target"], "noteKey");
    let unowned = remote(key, "<p>Independent version-zero human note</p>", 0);
    fixture.peer.reply(Reply::Race(unowned.clone()));
    let blocked = fixture.send();
    assert_eq!(blocked["operations"][0]["state"], "rejected");
    assert_eq!(blocked["binding"]["paused"], true);
    assert_eq!(blocked["binding"]["conflict"]["resolvable"], false);
    assert_eq!(fixture.peer.note(key), unowned);
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn atomic_test_update_preserves_human_edit_between_preflight_and_commit() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.send();
    fixture.edit_local("Local update after the shared baseline");
    let binding = fixture.status()["binding"].clone();
    let range = range(&binding).unwrap();
    let key = text(&binding["target"], "noteKey");
    let mut racing = fixture.peer.note(key);
    let region = locate(&racing.html, &range).unwrap();
    racing.html = format!(
        "<p>New human prefix</p>{}",
        zotero_managed::replace(
            &region,
            &range,
            &zotero_managed::render("Competing human edit", "human-race", 2)
        )
    );
    racing.version += 1;
    fixture.peer.reply(Reply::Race(racing.clone()));
    let conflict = fixture.send();
    assert_eq!(conflict["status"], "conflict");
    assert_eq!(
        conflict["binding"]["conflict"]["remote"]["html"],
        racing.html
    );
    assert_eq!(
        conflict["binding"]["conflict"]["base"]["remote"]["version"],
        1
    );
    assert_eq!(
        conflict["local"]["markdown"],
        "Local update after the shared baseline"
    );
    assert_eq!(fixture.peer.note(key), racing);
    assert_eq!(fixture.peer.sent().len(), 2);
}

#[test]
fn installed_character_table_is_33_characters_and_reserved_keys_use_only_that_table() {
    assert_eq!(zotero_managed::KEY_CHARACTERS.len(), 33);
    assert_eq!(
        zotero_managed::KEY_CHARACTERS,
        "23456789ABCDEFGHIJKLMNPQRSTUVWXYZ"
    );
    for index in 0..256 {
        let key = reserved_key(&format!("synthetic reservation {index}"));
        assert!(valid_key(&key));
        assert!(!key.contains(['0', '1', 'O']));
        assert_eq!(key, reserved_key(&format!("synthetic reservation {index}")));
    }
    for key in [
        "ABCDEFG0",
        "ABCDEFG1",
        "ABCDEFGo",
        "ABCDEFOG",
        "ABCDEFG",
        "ABCDEFGHI",
    ] {
        assert!(!valid_key(key));
    }
}

#[test]
fn three_way_conflict_retains_all_originals_and_pause_on_reopen() {
    let fixture = Fixture::new();
    let status = fixture.conflict();
    let conflict = status["binding"]["conflict"].clone();
    assert_eq!(status["status"], "conflict");
    assert_eq!(conflict["reason"], "both-changed");
    assert_eq!(conflict["local"]["markdown"], "Local human revision");
    assert_eq!(conflict["remote"]["markdown"], "Remote human revision");
    assert_eq!(conflict["base"]["remote"]["version"], 1);
    assert_eq!(conflict["remote"]["version"], 2);
    assert!(conflict["remote"]["html"]
        .as_str()
        .unwrap()
        .contains("Remote human revision"));
    let reopened = Core::open(fixture.temp.path()).unwrap();
    let restored = reopened.call("notes.sync.status", fixture.args()).unwrap();
    assert_eq!(restored["binding"]["conflict"], conflict);
    assert_eq!(restored["binding"]["paused"], true);
    assert_eq!(
        fixture
            .core
            .call("notes.sync.resume", fixture.args())
            .unwrap()["resumed"],
        false
    );
    assert_eq!(fixture.send()["sent"], false);
    assert_eq!(fixture.peer.sent().len(), 1);
}

fn assert_resolution(choice: &str, expected: &str) {
    let fixture = Fixture::new();
    let status = fixture.conflict();
    let mut args = fixture.resolution_args(&status, choice, &format!("resolve-{choice}"));
    if choice == "merge" {
        args["content"] = json!(expected);
    }
    let result = fixture
        .core
        .note_sync_resolve_with(&args, &fixture.adapter())
        .unwrap();
    assert_eq!(result["resolved"], true);
    assert_eq!(result["local"]["markdown"], expected);
    assert_eq!(result["binding"]["conflict"], Value::Null);
    assert_eq!(
        result["binding"]["resolutionHistory"][0]["conflict"],
        status["binding"]["conflict"]
    );
    assert_eq!(
        result["binding"]["baseline"]["remote"]["markdown"],
        "Remote human revision"
    );
    let posts = fixture.peer.sent().len();
    let reused = fixture
        .core
        .note_sync_resolve_with(&args, &fixture.adapter())
        .unwrap();
    assert_eq!(reused["reused"], true);
    assert_eq!(reused["local"]["markdown"], expected);
    assert_eq!(fixture.peer.sent().len(), posts);
    if choice == "remote" {
        assert_eq!(result["pendingCount"], 0);
        assert_eq!(
            fixture.core.call("reading.get", fixture.args()).unwrap()["note"]["manualDocument"],
            true
        );
    } else {
        assert_eq!(result["pendingCount"], 1);
        assert_eq!(fixture.send()["inSync"], true);
        let binding = fixture.status()["binding"].clone();
        let remote = fixture.peer.note(text(&binding["target"], "noteKey"));
        assert_eq!(
            zotero_managed::decode(
                &locate(&remote.html, &range(&binding).unwrap())
                    .unwrap()
                    .html
            )
            .as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn explicit_local_choice_preserves_remote_original_and_queues_a_new_intent() {
    assert_resolution("local", "Local human revision");
}

#[test]
fn explicit_remote_choice_preserves_local_original_and_protects_adopted_document() {
    assert_resolution("remote", "Remote human revision");
}

#[test]
fn explicit_merge_preserves_both_originals_and_queues_only_the_chosen_result() {
    assert_resolution("merge", "Human merged document with both perspectives");
}

#[test]
fn stale_resolution_and_changed_remote_version_do_not_discard_any_copy() {
    let fixture = Fixture::new();
    let status = fixture.conflict();
    let args = fixture.resolution_args(&status, "remote", "stale-resolve");
    let before = fixture.local_content();
    let binding = status["binding"].clone();
    let key = text(&binding["target"], "noteKey");
    let mut changed = fixture.peer.note(key);
    changed.version += 1;
    fixture.peer.insert(changed);
    assert!(fixture
        .core
        .note_sync_resolve_with(&args, &fixture.adapter())
        .unwrap_err()
        .contains("再次变化"));
    assert_eq!(fixture.local_content(), before);
    assert_eq!(
        fixture.status()["binding"]["conflict"],
        status["binding"]["conflict"]
    );
    fixture.edit_local("A later local document");
    assert!(fixture
        .core
        .note_sync_resolve_with(&args, &fixture.adapter())
        .is_err());
    assert_eq!(fixture.local_content(), "A later local document");
    assert_eq!(
        fixture.status()["binding"]["resolutionHistory"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn resolution_replay_after_new_save_returns_current_data_and_never_reapplies_old_content() {
    let fixture = Fixture::new();
    let status = fixture.conflict();
    let mut args = fixture.resolution_args(&status, "merge", "stable-resolution");
    args["content"] = json!("Chosen merged content");
    fixture
        .core
        .note_sync_resolve_with(&args, &fixture.adapter())
        .unwrap();
    fixture.edit_local("A newer document after the completed resolution");
    let reopened = Core::open(fixture.temp.path()).unwrap();
    let replay = reopened.call("notes.sync.resolve", args.clone()).unwrap();
    assert_eq!(replay["reused"], true);
    assert_eq!(replay["operationResolved"], true);
    assert_eq!(replay["resolved"], false);
    assert_eq!(replay["invalidated"], true);
    assert_eq!(
        replay["local"]["markdown"],
        "A newer document after the completed resolution"
    );
    args["content"] = json!("Contradictory content for the same ID");
    assert!(reopened
        .call("notes.sync.resolve", args)
        .unwrap_err()
        .contains("operationId"));
    assert_eq!(
        fixture.local_content(),
        "A newer document after the completed resolution"
    );
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn sqlite_failure_rolls_back_remote_adoption_and_resolution_receipt_together() {
    let fixture = Fixture::new();
    let status = fixture.conflict();
    let args = fixture.resolution_args(&status, "remote", "rollback-resolution");
    fixture.core.db.lock().unwrap().execute_batch(
        "CREATE TRIGGER fail_sync_adoption BEFORE UPDATE ON reading_notes BEGIN SELECT RAISE(ABORT,'synthetic failure'); END;"
    ).unwrap();
    assert!(fixture
        .core
        .note_sync_resolve_with(&args, &fixture.adapter())
        .is_err());
    assert_eq!(fixture.local_content(), "Local human revision");
    let after = fixture.status();
    assert_eq!(after["binding"]["conflict"], status["binding"]["conflict"]);
    assert_eq!(
        after["binding"]["resolutionHistory"],
        status["binding"]["resolutionHistory"]
    );
    assert_eq!(after["operations"], status["operations"]);
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn remote_only_edit_is_adopted_losslessly_and_future_generation_preserves_it() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.send();
    fixture.edit_remote("Human remote whole document\n原文、公式 $x^2$ 和补充");
    let adopted = fixture.reconcile();
    assert_eq!(adopted["applied"], true);
    assert_eq!(
        adopted["local"]["markdown"],
        "Human remote whole document\n原文、公式 $x^2$ 和补充"
    );
    assert_eq!(adopted["pendingCount"], 0);
    fixture.core.call("reading.begin",json!({"sessionId":fixture.session_id,"attemptId":"after-remote","question":"Synthetic next question","context":{"items":[]}})).unwrap();
    fixture.core.call("reading.event",json!({"sessionId":fixture.session_id,"attemptId":"after-remote","sequence":1,"text":"New AI text","status":"completed"})).unwrap();
    assert_eq!(
        fixture.local_content(),
        "Human remote whole document\n原文、公式 $x^2$ 和补充"
    );
    let note = fixture.core.call("reading.get", fixture.args()).unwrap()["note"].clone();
    assert_eq!(note["manualDocument"], true);
    assert!(text(&note["contentConflict"], "incoming").contains("New AI text"));
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn marker_deletion_duplication_and_reversed_boundaries_preserve_html_and_remain_paused() {
    for mutation in ["deleted", "duplicated", "reversed"] {
        let fixture = Fixture::new();
        fixture.bind_new();
        fixture.send();
        let binding = fixture.status()["binding"].clone();
        let range = range(&binding).unwrap();
        let key = text(&binding["target"], "noteKey");
        let mut note = fixture.peer.note(key);
        note.html = match mutation {
            "deleted" => note.html.replace(&range.start_marker, ""),
            "duplicated" => format!("{}{}", range.start_marker, note.html),
            _ => format!("{}Human content{}", range.end_marker, range.start_marker),
        };
        note.version += 1;
        fixture.peer.insert(note.clone());
        let stopped = fixture.reconcile();
        assert_eq!(stopped["binding"]["conflict"]["reason"], "range-changed");
        assert_eq!(stopped["binding"]["conflict"]["remote"]["html"], note.html);
        assert_eq!(stopped["binding"]["conflict"]["resolvable"], false);
        assert_eq!(
            fixture
                .core
                .call("notes.sync.resume", fixture.args())
                .unwrap()["resumed"],
            false
        );
        assert_eq!(fixture.send()["sent"], false);
        assert_eq!(fixture.peer.note(key), note);
        assert_eq!(fixture.peer.sent().len(), 1);
    }
}

#[test]
fn image_formula_and_unrepresentable_rich_text_are_retained_without_plaintext_fallback() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.send();
    let binding = fixture.status()["binding"].clone();
    let range = range(&binding).unwrap();
    let key = text(&binding["target"], "noteKey");
    let mut note = fixture.peer.note(key);
    let region = locate(&note.html, &range).unwrap();
    let rich="<p>Human <strong>formatted</strong> text</p><img src=\"zotero://fixture-image\"><span data-math=\"x^2\">x²</span>";
    note.html = zotero_managed::replace(&region, &range, rich);
    note.version += 1;
    fixture.peer.insert(note.clone());
    let stopped = fixture.reconcile();
    assert_eq!(
        stopped["binding"]["conflict"]["reason"],
        "rich-text-unrepresentable"
    );
    assert_eq!(stopped["binding"]["conflict"]["remote"]["regionHtml"], rich);
    assert_eq!(stopped["binding"]["conflict"]["remote"]["html"], note.html);
    assert_eq!(
        stopped["binding"]["conflict"]["remote"]["markdown"],
        Value::Null
    );
    assert_eq!(
        fixture
            .core
            .call(
                "notes.sync.resolve",
                fixture.resolution_args(&stopped, "local", "cannot-drop-images")
            )
            .is_err(),
        true
    );
    assert_eq!(fixture.send()["sent"], false);
    assert_eq!(fixture.peer.note(key), note);
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn managed_update_preserves_new_human_prefix_suffix_images_and_formula_html_verbatim() {
    let fixture = Fixture::new();
    let prefix = "<p>人工前缀 &amp; <img src=\"zotero://fixture-image\"></p>";
    let selected = "Original selected content";
    let suffix = "<div data-math=\"x+y\">人工公式 x+y</div>";
    let html = format!("{prefix}{selected}{suffix}");
    fixture.bind_existing(&html, prefix.len(), prefix.len() + selected.len());
    assert_eq!(fixture.send()["applied"], true);
    let binding = fixture.status()["binding"].clone();
    let range = range(&binding).unwrap();
    let key = text(&binding["target"], "noteKey");
    let mut edited = fixture.peer.note(key);
    let inserted = "<p>后来插入的人工段落 🙂</p>";
    edited.html = format!("{inserted}{}", edited.html);
    edited.version += 1;
    fixture.peer.insert(edited);
    fixture.edit_local("The newest local Markdown\n中文 & <literal>");
    assert_eq!(fixture.send()["applied"], true);
    let result = fixture.peer.note(key);
    let region = locate(&result.html, &range).unwrap();
    assert_eq!(region.prefix, format!("{inserted}{prefix}"));
    assert_eq!(region.suffix, suffix);
    assert_eq!(
        zotero_managed::decode(&region.html).as_deref(),
        Some("The newest local Markdown\n中文 & <literal>")
    );
    assert_eq!(fixture.peer.sent().len(), 2);
}

#[test]
fn initial_existing_selection_never_reuses_old_byte_offsets_after_prefix_or_duplicate_change() {
    for change in ["prefix", "duplicate"] {
        let fixture = Fixture::new();
        let prefix = "<p>Original prefix 中文</p>";
        let selected = "Repeated selected fragment";
        let html = format!("{prefix}{selected}<p>suffix</p>");
        fixture.bind_existing(&html, prefix.len(), prefix.len() + selected.len());
        let mut changed = fixture.peer.note(EXISTING);
        changed.html = if change == "prefix" {
            format!("<p>新插入前缀</p>{html}")
        } else {
            format!("{selected}{html}{selected}")
        };
        changed.version += 1;
        fixture.peer.insert(changed.clone());
        let stopped = fixture.reconcile();
        assert_eq!(stopped["binding"]["conflict"]["reason"], "range-changed");
        assert_eq!(
            stopped["binding"]["conflict"]["base"]["remote"]["html"],
            html
        );
        assert_eq!(
            stopped["binding"]["conflict"]["remote"]["html"],
            changed.html
        );
        assert_eq!(fixture.send()["sent"], false);
        assert!(fixture.peer.sent().is_empty());
        assert_eq!(fixture.peer.note(EXISTING), changed);
    }
}

#[test]
fn existing_selection_requires_valid_utf8_boundaries_and_complete_preview_scope() {
    let fixture = Fixture::new();
    fixture.peer.insert(remote(EXISTING, "中文 fragment", 1));
    for range in [
        json!({"start":1,"end":3}),
        json!({"start":0,"end":999}),
        json!({"start":5,"end":3}),
    ] {
        let args = json!({"sessionId":fixture.session_id,"noteKey":EXISTING,"range":range});
        assert!(fixture.core.call("notes.sync.preview", args).is_err());
    }
    assert!(fixture
        .core
        .call(
            "notes.sync.preview",
            json!({"sessionId":fixture.session_id,"noteKey":EXISTING})
        )
        .is_err());
    assert!(
        fixture.core.call("notes.sync.status", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn stale_get_does_not_downgrade_baseline_and_same_version_different_html_is_a_conflict() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.send();
    let before = fixture.status();
    let key = text(&before["binding"]["target"], "noteKey");
    let original = fixture.peer.note(key);
    let mut stale = original.clone();
    stale.version = 0;
    fixture.peer.insert(stale);
    let ignored = fixture.reconcile();
    assert_eq!(ignored["stale"], true);
    assert_eq!(ignored["applied"], false);
    assert_eq!(
        ignored["binding"]["baseline"],
        before["binding"]["baseline"]
    );
    assert_eq!(ignored["local"]["hash"], before["local"]["hash"]);
    let mut inconsistent = original.clone();
    inconsistent
        .html
        .push_str("<p>Different same-version content</p>");
    fixture.peer.insert(inconsistent.clone());
    let stopped = fixture.reconcile();
    assert_eq!(
        stopped["binding"]["conflict"]["reason"],
        "inconsistent-remote-version"
    );
    assert_eq!(
        stopped["binding"]["conflict"]["base"]["remote"]["html"],
        original.html
    );
    assert_eq!(
        stopped["binding"]["conflict"]["remote"]["html"],
        inconsistent.html
    );
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn interrupted_sending_recovers_as_unknown_and_an_older_attempt_receipt_is_ignored() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.peer.reply(Reply::RejectBeforeCommit);
    let status = fixture.send();
    let original = status["operations"][0].clone();
    {
        let db = fixture.core.db.lock().unwrap();
        let mut operation = original.clone();
        let mut attempts = history(&operation, "attempts").unwrap();
        attempts.push(json!({"id":"newer-inflight-attempt","number":2,"outcome":"sending"}));
        operation["attempts"] = json!(attempts);
        operation["state"] = json!("sending");
        store_operation(&db, &mut operation).unwrap();
    }
    let old_receipt = remote(
        text(&original["target"], "noteKey"),
        text(&original["request"], "html"),
        1,
    );
    let ignored = fixture
        .core
        .note_sync_test_apply(
            text(&original, "id"),
            text(&original["attempts"][0], "id"),
            SendOutcome::Applied(old_receipt),
        )
        .unwrap();
    assert_eq!(ignored["applied"], false);
    assert_eq!(ignored["operations"][0]["state"], "sending");
    let reopened = Core::open(fixture.temp.path()).unwrap();
    let recovered = reopened.call("notes.sync.status", fixture.args()).unwrap();
    assert_eq!(recovered["operations"][0]["state"], "unknown");
    assert_eq!(recovered["operations"][0]["request"], original["request"]);
    reopened.call("notes.sync.run", fixture.args()).unwrap();
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn explicit_read_while_user_paused_preserves_local_until_resume() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.send();
    let original = fixture.local_content();
    fixture
        .core
        .call("notes.sync.pause", fixture.args())
        .unwrap();
    fixture.edit_remote("Incoming human document while the binding is paused");
    let observed = fixture.reconcile();
    assert_eq!(observed["applied"], false);
    assert_eq!(observed["binding"]["paused"], true);
    assert_eq!(
        observed["binding"]["pendingRemoteWhilePaused"]["markdown"],
        "Incoming human document while the binding is paused"
    );
    assert_eq!(fixture.local_content(), original);
    fixture
        .core
        .call("notes.sync.resume", fixture.args())
        .unwrap();
    let resumed = fixture.reconcile();
    assert_eq!(resumed["applied"], true);
    assert_eq!(
        fixture.local_content(),
        "Incoming human document while the binding is paused"
    );
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn equal_content_explicit_merge_still_marks_the_document_as_human_owned() {
    let fixture = Fixture::new();
    let status = fixture.conflict();
    let mut args = fixture.resolution_args(&status, "merge", "equal-merge");
    args["content"] = status["local"]["markdown"].clone();
    fixture
        .core
        .note_sync_resolve_with(&args, &fixture.adapter())
        .unwrap();
    assert_eq!(
        fixture.core.call("reading.get", fixture.args()).unwrap()["note"]["manualDocument"],
        true
    );
    fixture.core.call("reading.begin",json!({"sessionId":fixture.session_id,"attemptId":"after-equal-merge","question":"Synthetic question","context":{"items":[]}})).unwrap();
    fixture.core.call("reading.event",json!({"sessionId":fixture.session_id,"attemptId":"after-equal-merge","sequence":1,"text":"New generated text","status":"completed"})).unwrap();
    assert_eq!(fixture.local_content(), text(&status["local"], "markdown"));
}

#[test]
fn modified_frozen_request_is_not_accepted_as_a_write_receipt() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.peer.reply(Reply::LoseAfterCommit);
    let unknown = fixture.send();
    {
        let db = fixture.core.db.lock().unwrap();
        let mut operation = unknown["operations"][0].clone();
        operation["request"]["operationId"] = json!("different-operation");
        store_operation(&db, &mut operation).unwrap();
    }
    let refused = fixture.reconcile();
    assert_eq!(refused["operations"][0]["state"], "unknown");
    assert_eq!(refused["binding"]["baseline"]["existence"], "absent");
    assert_eq!(refused["applied"], false);
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn a_changed_source_library_or_parent_cannot_apply_another_target_response() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.send();
    let before = fixture.status();
    let key = text(&before["binding"]["target"], "noteKey");
    let mut other = fixture.peer.note(key);
    other.parent_item_key = "WRNG2345".into();
    other.version += 1;
    fixture.peer.insert(other);
    let refused = fixture.reconcile();
    assert_eq!(refused["status"], "failed");
    assert_eq!(
        refused["binding"]["baseline"],
        before["binding"]["baseline"]
    );
    fixture.core.put_setting("zoteroLibraryBinding",&json!({"identity":"different-library","serverId":"different-server","libraryScope":"personal-users-0"})).unwrap();
    assert!(fixture
        .core
        .note_sync_reconcile_with(&fixture.args(), &fixture.adapter())
        .is_err());
    assert!(fixture
        .core
        .note_sync_test_run(&fixture.args(), &fixture.adapter())
        .is_err());
    assert_eq!(fixture.local_content(), text(&before["local"], "markdown"));
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn public_note_save_queues_in_the_existing_transaction_without_a_separate_run() {
    let fixture = Fixture::new();
    fixture.bind_new();
    let before = fixture.status();
    fixture.core.call("notes.save",json!({"id":fixture.note_id,"paperId":fixture.paper_id,"title":"保存事务测试","content":"Saved through the public notes operation"})).unwrap();
    let after = fixture.status();
    assert_eq!(
        after["binding"]["syncRevision"].as_u64(),
        Some(before["binding"]["syncRevision"].as_u64().unwrap() + 1)
    );
    assert_eq!(
        after["operations"].as_array().unwrap().last().unwrap()["localMarkdown"],
        "Saved through the public notes operation"
    );
    assert_eq!(after["pendingCount"], 1);
    assert!(fixture.peer.sent().is_empty());
}

#[test]
fn reading_updates_and_completed_answers_queue_the_exact_saved_note_content() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture
        .core
        .call(
            "reading.note.update",
            json!({"sessionId":fixture.session_id,"humanContent":"人工补充通过公共保存"}),
        )
        .unwrap();
    fixture.core.call("reading.begin",json!({"sessionId":fixture.session_id,"attemptId":"queue-hook-answer","question":"Synthetic queue integration","context":{"items":[]}})).unwrap();
    fixture.core.call("reading.event",json!({"sessionId":fixture.session_id,"attemptId":"queue-hook-answer","sequence":1,"text":"Completed fixture answer","status":"completed"})).unwrap();
    let after = fixture.status();
    let latest = after["operations"].as_array().unwrap().last().unwrap();
    assert_eq!(latest["localMarkdown"], fixture.local_content());
    assert!(text(latest, "localMarkdown").contains("Completed fixture answer"));
    assert!(text(latest, "localMarkdown").contains("人工补充通过公共保存"));
    assert_eq!(after["pendingCount"], 1);
    assert!(fixture.peer.sent().is_empty());
}

#[test]
fn accepted_file_document_queues_its_actual_content_and_keeps_manual_protection() {
    let fixture = Fixture::new();
    fixture.bind_new();
    let path = fixture
        .core
        .paths
        .notes()
        .join(format!("{}.md", fixture.note_id));
    std::fs::write(path, "Manually accepted file document\n中文原文").unwrap();
    let projection = fixture
        .core
        .call("notes.projection.status", json!({"id":fixture.note_id}))
        .unwrap()["items"][0]
        .clone();
    let resolved=fixture.core.call("notes.projection.repair",json!({"id":fixture.note_id,"resolution":"file","confirmed":true,"operationId":"file-with-sync-hook",
        "expectedDatabaseHash":projection["current"]["databaseHash"],"expectedFileHash":projection["current"]["fileHash"]})).unwrap();
    assert_eq!(resolved["localSaved"], true);
    let after = fixture.status();
    assert_eq!(
        after["operations"].as_array().unwrap().last().unwrap()["localMarkdown"],
        "Manually accepted file document\n中文原文"
    );
    assert_eq!(
        fixture.core.call("reading.get", fixture.args()).unwrap()["note"]["manualDocument"],
        true
    );
    assert!(fixture.peer.sent().is_empty());
}

#[test]
fn explicit_merge_with_the_projection_hook_advances_once_and_keeps_the_new_counter() {
    let fixture = Fixture::new();
    let before = fixture.conflict();
    let mut args = fixture.resolution_args(&before, "merge", "merge-with-public-hook");
    args["content"] = json!("Explicit merged document through the common transaction");
    let after = fixture
        .core
        .note_sync_resolve_with(&args, &fixture.adapter())
        .unwrap();
    assert_eq!(
        after["binding"]["syncRevision"].as_u64(),
        Some(before["binding"]["syncRevision"].as_u64().unwrap() + 1)
    );
    let latest = after["operations"].as_array().unwrap().last().unwrap();
    assert_eq!(latest["revision"], after["binding"]["syncRevision"]);
    assert_eq!(
        latest["localMarkdown"],
        "Explicit merged document through the common transaction"
    );
    assert_eq!(after["pendingCount"], 1);
    assert_eq!(
        after["binding"]["resolutionHistory"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn failed_public_queue_insert_rolls_back_note_projection_and_sync_records_together() {
    let fixture = Fixture::new();
    fixture.bind_new();
    let before = fixture.status();
    let projection = fixture
        .core
        .call("notes.projection.status", json!({"id":fixture.note_id}))
        .unwrap()["items"][0]
        .clone();
    fixture.core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_public_queue BEFORE INSERT ON note_sync_operations BEGIN SELECT RAISE(ABORT,'synthetic queue transaction failure'); END;").unwrap();
    let result=fixture.core.call("notes.save",json!({"id":fixture.note_id,"paperId":fixture.paper_id,"title":"事务回滚测试","content":"This transaction must roll back"}));
    assert!(result.is_err());
    let after = fixture.status();
    assert_eq!(after["local"]["hash"], before["local"]["hash"]);
    assert_eq!(after["binding"], before["binding"]);
    assert_eq!(after["operations"], before["operations"]);
    assert_eq!(
        fixture
            .core
            .call("notes.projection.status", json!({"id":fixture.note_id}))
            .unwrap()["items"][0]["targetHash"],
        projection["targetHash"]
    );
    assert!(fixture.peer.sent().is_empty());
}

#[test]
fn remote_capacity_never_rolls_back_a_complete_multiround_local_note() {
    let fixture = Fixture::new();
    fixture.bind_new();
    for round in 0..3 {
        let attempt_id = format!("large-local-round-{round}");
        fixture.core.call("reading.begin",json!({"sessionId":fixture.session_id,"attemptId":attempt_id,"question":"Synthetic capacity boundary","context":{"items":[]}})).unwrap();
        let saved=fixture.core.call("reading.event",json!({"sessionId":fixture.session_id,"attemptId":attempt_id,"sequence":1,"text":"x".repeat(2*1024*1024),"status":"completed"})).unwrap();
        assert_eq!(saved["localSaved"], true);
    }
    let after = fixture.status();
    assert!(text(&after["local"], "markdown").len() > MAX_NOTE_BYTES);
    assert_eq!(
        after["binding"]["systemPauseReason"],
        "local-content-too-large"
    );
    assert_eq!(after["binding"]["paused"], true);
    assert!(after["binding"]["latestLocal"]["markdown"].is_null());
    assert_eq!(after["binding"]["latestLocal"]["contentInNotesRow"], true);
    assert!(fixture.peer.sent().is_empty());
    fixture.core.call("notes.save",json!({"id":fixture.note_id,"paperId":fixture.paper_id,"title":"容量恢复测试","content":"A smaller explicitly saved document"})).unwrap();
    let smaller = fixture.status();
    assert_eq!(smaller["binding"]["systemPauseReason"], "");
    assert_eq!(smaller["binding"]["paused"], false);
    assert_eq!(smaller["pendingCount"], 1);
    assert_eq!(smaller["writeEnabled"], false);
}

#[test]
fn invalid_binding_records_are_preserved_and_paused_without_blocking_local_save() {
    for mutation in ["json", "target", "history", "counter", "limit"] {
        let fixture = Fixture::new();
        fixture.bind_new();
        let original = fixture.status()["binding"].clone();
        let mut broken = original.clone();
        match mutation {
            "target" => broken["target"]["libraryScope"] = json!("group"),
            "history" => broken["resolutionHistory"] = json!("invalid history"),
            "counter" => broken["syncRevision"] = json!(0),
            "limit" => broken["revision"] = json!(i64::MAX),
            _ => {}
        }
        let raw = if mutation == "json" {
            "{ invalid binding JSON".to_string()
        } else {
            broken.to_string()
        };
        fixture
            .core
            .db
            .lock()
            .unwrap()
            .execute(
                "UPDATE note_sync_bindings SET data=?1 WHERE id=?2",
                params![raw, text(&original, "id")],
            )
            .unwrap();
        let saved=fixture.core.call("notes.save",json!({"id":fixture.note_id,"paperId":fixture.paper_id,"title":"坏计划本地保存测试","content":"Local note survives an invalid remote plan"})).unwrap();
        assert_eq!(saved["localSaved"], true);
        let status = fixture.status();
        assert_eq!(
            status["local"]["markdown"],
            "Local note survives an invalid remote plan"
        );
        assert_eq!(status["binding"]["invalidBinding"], true);
        assert_eq!(status["status"], "plan-invalid");
        assert_eq!(status["binding"]["paused"], true);
        assert_eq!(status["binding"]["invalidBindingData"]["raw"], raw);
        assert_eq!(
            status["binding"]["invalidBindingData"]["hash"],
            hash(raw.as_bytes())
        );
        assert_eq!(
            fixture.core.call("notes.sync.run", fixture.args()).unwrap()["sent"],
            false
        );
        assert!(fixture
            .core
            .note_sync_test_run(&fixture.args(), &fixture.adapter())
            .is_err());
        assert!(fixture.peer.sent().is_empty());
    }
}

#[test]
fn invalid_operation_json_stays_original_while_local_notes_continue_saving() {
    let fixture = Fixture::new();
    fixture.bind_new();
    let original = fixture.status();
    let operation_id = text(&original["operations"][0], "id");
    let raw = "{ invalid operation JSON";
    fixture
        .core
        .db
        .lock()
        .unwrap()
        .execute(
            "UPDATE note_sync_operations SET data=?1 WHERE id=?2",
            params![raw, operation_id],
        )
        .unwrap();
    let saved=fixture.core.call("notes.save",json!({"id":fixture.note_id,"paperId":fixture.paper_id,"title":"坏操作本地保存测试","content":"Saved independently of an invalid operation record"})).unwrap();
    assert_eq!(saved["localSaved"], true);
    let status = fixture.status();
    assert_eq!(status["binding"]["invalidBinding"], true);
    let preserved: String = fixture
        .core
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT data FROM note_sync_operations WHERE id=?1",
            [operation_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(preserved, raw);
    assert_eq!(
        status["binding"]["invalidOperationRecords"][0]["dataHash"],
        hash(raw.as_bytes())
    );
    assert_eq!(
        status["local"]["markdown"],
        "Saved independently of an invalid operation record"
    );
    assert!(fixture.peer.sent().is_empty());
}

#[test]
fn genuine_sqlite_queue_read_errors_are_not_suppressed_as_remote_plan_failures() {
    let fixture = Fixture::new();
    fixture.bind_new();
    let previous = fixture.local_content();
    fixture
        .core
        .db
        .lock()
        .unwrap()
        .execute_batch("DROP TABLE note_sync_operations;")
        .unwrap();
    let result=fixture.core.call("notes.save",json!({"id":fixture.note_id,"paperId":fixture.paper_id,"title":"真实数据库错误测试","content":"This SQLite transaction must fail"}));
    assert!(result.unwrap_err().contains("note_sync_operations"));
    assert_eq!(fixture.local_content(), previous);
    assert!(fixture.peer.sent().is_empty());
}

#[test]
fn sqlite_write_failure_when_preserving_an_invalid_plan_is_still_a_real_failure() {
    let fixture = Fixture::new();
    fixture.bind_new();
    let previous = fixture.local_content();
    let binding = fixture.status()["binding"].clone();
    fixture
        .core
        .db
        .lock()
        .unwrap()
        .execute(
            "UPDATE note_sync_bindings SET data='{ invalid plan' WHERE id=?1",
            [text(&binding, "id")],
        )
        .unwrap();
    fixture.core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_plan_preservation BEFORE UPDATE ON note_sync_bindings BEGIN SELECT RAISE(ABORT,'synthetic SQLite preservation failure'); END;").unwrap();
    let result=fixture.core.call("notes.save",json!({"id":fixture.note_id,"paperId":fixture.paper_id,"title":"数据库写入失败测试","content":"This failed transaction must not claim local save"}));
    assert!(result.unwrap_err().contains("SQLite preservation failure"));
    assert_eq!(fixture.local_content(), previous);
    assert!(fixture.peer.sent().is_empty());
}

#[test]
fn local_note_reassignment_or_parent_key_change_cannot_reuse_the_original_scope() {
    for mutation in ["note-paper", "parent-key"] {
        let fixture = Fixture::new();
        fixture.bind_new();
        fixture.send();
        let before = fixture.status();
        let reads = fixture.peer.requests().len();
        {
            let db = fixture.core.db.lock().unwrap();
            if mutation == "note-paper" {
                db.execute(
                    "UPDATE notes SET paper_id='different-paper' WHERE id=?1",
                    [&fixture.note_id],
                )
                .unwrap();
            } else {
                db.execute(
                    "UPDATE papers SET zotero_key='WRNG2345' WHERE id=?1",
                    [&fixture.paper_id],
                )
                .unwrap();
            }
        }
        assert!(fixture
            .core
            .note_sync_reconcile_with(&fixture.args(), &fixture.adapter())
            .is_err());
        assert!(fixture
            .core
            .note_sync_test_run(&fixture.args(), &fixture.adapter())
            .is_err());
        assert_eq!(
            fixture.status()["binding"]["target"],
            before["binding"]["target"]
        );
        assert_eq!(fixture.peer.requests().len(), reads);
        assert_eq!(fixture.peer.sent().len(), 1);
    }
}

fn delete_local_object(fixture: &Fixture, kind: &str) -> Value {
    if kind == "note" {
        let current = fixture.core.call("notes.get", json!({"id": fixture.note_id})).unwrap();
        fixture.core.call("notes.delete", json!({
            "id": fixture.note_id, "confirmed": true,
            "expectedUpdatedAt": current["note"]["updatedAt"]
        })).unwrap()
    } else {
        let current = fixture.core.call("reading.get", fixture.args()).unwrap();
        fixture.core.call("reading.delete", json!({
            "sessionId": fixture.session_id, "confirmed": true,
            "expectedRevision": current["session"]["revision"], "deleteNote": false
        })).unwrap()
    }
}

fn restore_local_object(fixture: &Fixture, deleted: &Value) {
    fixture.core.call("local.trash.restore", json!({
        "trashId": deleted["undo"]["trashId"], "confirmed": true
    })).unwrap();
}

#[test]
fn local_deletion_disables_sync_reads_and_adoption_without_changing_saved_content() {
    for kind in ["note", "session"] {
        let fixture = Fixture::new();
        fixture.bind_new();
        fixture.send();
        let before = fixture.status();
        fixture.edit_remote("Remote body must remain unadopted");
        let deleted = delete_local_object(&fixture, kind);
        let reads = fixture.peer.requests().len();
        assert!(fixture.core.note_sync_reconcile_with(&fixture.args(), &fixture.adapter()).is_err());
        assert_eq!(fixture.peer.requests().len(), reads);
        assert!(fixture.core.call("notes.sync.status", json!({})).unwrap()["items"].as_array().unwrap().is_empty());
        {
            let db = fixture.core.db.lock().unwrap();
            assert!(fixture.core.note_sync_adopt(&db, &fixture.note_id, "Late adopted body").is_err());
            let body: String = db.query_row("SELECT content FROM notes WHERE id=?1", [&fixture.note_id], |row| row.get(0)).unwrap();
            assert_eq!(body, before["local"]["markdown"]);
        }
        restore_local_object(&fixture, &deleted);
        assert_eq!(fixture.local_content(), before["local"]["markdown"]);
        assert_eq!(fixture.peer.sent().len(), 1);
    }
}

#[test]
fn a_retained_note_remains_editable_while_its_deleted_sessions_sync_queue_stays_inactive() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.send();
    let before = fixture.status();
    delete_local_object(&fixture, "session");
    let current = fixture.core.call("notes.get", json!({"id":fixture.note_id})).unwrap()["note"].clone();
    fixture.core.call("notes.save", json!({
        "id": fixture.note_id, "paperId": fixture.paper_id,
        "title": current["title"], "content": "Independent retained-note edit",
        "expectedUpdatedAt": current["updatedAt"]
    })).unwrap();
    assert_eq!(fixture.core.call("notes.get", json!({"id":fixture.note_id})).unwrap()["note"]["content"], "Independent retained-note edit");
    let db = fixture.core.db.lock().unwrap();
    assert_eq!(json!(operations(&db, text(&before, "bindingId")).unwrap()), before["operations"]);
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn a_read_started_before_local_deletion_cannot_replace_the_recycled_note() {
    let fixture = Fixture::new();
    fixture.bind_new();
    fixture.send();
    let before = fixture.local_content();
    fixture.edit_remote("Delayed remote body");
    let change = || { delete_local_object(&fixture, "note"); };
    let adapter = AfterReadAdapter { adapter: fixture.adapter(), after_read: &change };
    assert!(fixture.core.note_sync_reconcile_with(&fixture.args(), &adapter).is_err());
    let deleted = fixture.core.call("local.trash.list", json!({"kind":"note"})).unwrap()["items"][0].clone();
    fixture.core.call("local.trash.restore", json!({"trashId":deleted["id"],"confirmed":true})).unwrap();
    assert_eq!(fixture.local_content(), before);
    assert_eq!(fixture.peer.sent().len(), 1);
}

#[test]
fn reconciliation_readbacks_cannot_cross_a_note_or_session_delete_restore_cycle() {
    for kind in ["note", "session"] {
        let fixture = Fixture::new();
        fixture.bind_new();
        fixture.send();
        let before = fixture.local_content();
        fixture.edit_remote("Old response after restoration");
        let change = || { let deleted = delete_local_object(&fixture, kind); restore_local_object(&fixture, &deleted); };
        let adapter = AfterReadAdapter { adapter: fixture.adapter(), after_read: &change };
        let error = fixture.core.note_sync_reconcile_with(&fixture.args(), &adapter).unwrap_err();
        assert!(error.contains("删除或恢复状态已变化"), "{error}");
        assert_eq!(fixture.local_content(), before);
        assert_eq!(fixture.peer.sent().len(), 1);
    }
}

#[test]
fn an_old_sync_conflict_choice_cannot_cross_a_note_or_session_delete_restore_cycle() {
    for kind in ["note", "session"] {
        let fixture = Fixture::new();
        let before = fixture.conflict();
        let args = fixture.resolution_args(&before, "remote", "stale-lifecycle-resolution");
        let change = || { let deleted = delete_local_object(&fixture, kind); restore_local_object(&fixture, &deleted); };
        let adapter = AfterReadAdapter { adapter: fixture.adapter(), after_read: &change };
        let error = fixture.core.note_sync_resolve_with(&args, &adapter).unwrap_err();
        assert!(error.contains("删除或恢复状态已变化"), "{error}");
        assert_eq!(fixture.local_content(), before["local"]["markdown"]);
        assert_eq!(fixture.status()["binding"]["conflict"], before["binding"]["conflict"]);
        assert_eq!(fixture.peer.sent().len(), 1);
    }
}

#[test]
fn late_sync_reads_and_conflict_choices_cannot_revive_a_permanently_deleted_note_or_session() {
    for kind in ["note", "session"] {
        for action in ["reconcile", "resolve"] {
            let fixture = Fixture::new();
            let request = if action == "resolve" {
                let before = fixture.conflict();
                fixture.resolution_args(&before, "remote", "purged-sync-choice")
            } else {
                fixture.bind_new();
                fixture.send();
                fixture.edit_remote("Delayed remote content after permanent deletion");
                fixture.args()
            };
            let before = fixture.local_content();
            let change = || {
                let deleted = delete_local_object(&fixture, kind);
                let workspace = crate::workspace_descriptor(&fixture.core.paths)["id"].clone();
                let preview = fixture.core.call("local.trash.purge.preview", json!({
                    "workspaceId":workspace, "trashIds":[deleted["undo"]["trashId"]]
                })).unwrap();
                let result = fixture.core.call("local.trash.purge", json!({
                    "workspaceId":workspace, "trashIds":preview["trashIds"],
                    "fingerprint":preview["fingerprint"], "operationId":"purge-during-sync-read", "confirmed":true
                })).unwrap();
                assert_eq!(result["status"], "completed");
            };
            let adapter = AfterReadAdapter { adapter: fixture.adapter(), after_read: &change };
            let result = if action == "resolve" {
                fixture.core.note_sync_resolve_with(&request, &adapter)
            } else {
                fixture.core.note_sync_reconcile_with(&request, &adapter)
            };
            assert!(result.is_err(), "{kind} / {action}");
            let db = fixture.core.db.lock().unwrap();
            assert_eq!(db.query_row("SELECT count(*) FROM note_sync_bindings", [], |row| row.get::<_,i64>(0)).unwrap(), 0);
            assert_eq!(db.query_row("SELECT count(*) FROM note_sync_operations", [], |row| row.get::<_,i64>(0)).unwrap(), 0);
            assert!(crate::local_lifecycle::deleted(&db, kind, if kind == "note" { &fixture.note_id } else { &fixture.session_id }).unwrap());
            if kind == "note" {
                assert_eq!(db.query_row("SELECT count(*) FROM notes WHERE id=?1", [&fixture.note_id], |row| row.get::<_,i64>(0)).unwrap(), 0);
            } else {
                assert_eq!(db.query_row("SELECT content FROM notes WHERE id=?1", [&fixture.note_id], |row| row.get::<_,String>(0)).unwrap(), before);
                assert_eq!(db.query_row("SELECT count(*) FROM agent_sessions WHERE id=?1", [&fixture.session_id], |row| row.get::<_,i64>(0)).unwrap(), 0);
            }
            assert_eq!(fixture.peer.sent().len(), 1);
        }
    }
}
