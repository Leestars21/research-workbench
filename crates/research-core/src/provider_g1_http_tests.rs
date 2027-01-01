//! G1 local HTTP/SSE behavior tests. All endpoints bind 127.0.0.1 and all keys are synthetic.
//! Register with #[cfg(test)] mod provider_g1_http_tests; in research-core lib.rs.

use crate::{test_support, Core};
use serde_json::{json, Value};
use std::{io::{Read, Write}, net::{TcpListener, TcpStream}, sync::{Arc, Condvar, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}}, thread, time::{Duration, Instant}};

#[derive(Clone, Copy)]
enum Protocol { OpenAi, Anthropic }
#[derive(Clone)]
enum Mode { Good, Empty, WrongEcho, WrongProtocol, Redirect(String), Hold(Arc<Gate>) }

#[derive(Default)]
struct Gate { opened: Mutex<bool>, changed: Condvar }
impl Gate {
    fn open(&self) { *self.opened.lock().unwrap() = true; self.changed.notify_all(); }
    fn wait(&self) {
        let opened = self.opened.lock().unwrap();
        let _ = self.changed.wait_timeout_while(opened, Duration::from_secs(3), |opened| !*opened).unwrap();
    }
}

#[derive(Clone)]
struct Request { method: String, path: String, headers: String, body: Value }
struct Response { status: u16, content_type: &'static str, location: Option<String>, parts: Vec<Vec<u8>>, chunked: bool, pause_after: Option<usize>, gate: Option<Arc<Gate>> }
impl Response {
    fn json(value: Value) -> Self { Self { status: 200, content_type: "application/json", location: None, parts: vec![value.to_string().into_bytes()], chunked: false, pause_after: None, gate: None } }
    fn sse(wire: String) -> Self {
        Self { status: 200, content_type: "text/event-stream", location: None, parts: wire.as_bytes().chunks(1).map(<[u8]>::to_vec).collect(), chunked: true, pause_after: None, gate: None }
    }
}

struct FakeSite {
    url: String, seen: Arc<Mutex<Vec<Request>>>, max_active: Arc<AtomicUsize>, stop: Arc<AtomicBool>,
    listener: Option<thread::JoinHandle<()>>, gate: Option<Arc<Gate>>,
}
impl FakeSite {
    fn new(protocol: Protocol, mode: Mode) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let gate = match &mode { Mode::Hold(gate) => Some(gate.clone()), _ => None };
        let record = seen.clone(); let in_flight = active.clone(); let maximum = max_active.clone(); let stopped = stop.clone();
        let acceptor = thread::spawn(move || {
            let mut workers = Vec::new();
            while !stopped.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        socket.set_nonblocking(false).unwrap();
                        let record = record.clone(); let active = in_flight.clone(); let maximum = maximum.clone(); let mode = mode.clone();
                        workers.push(thread::spawn(move || {
                            socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                            socket.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
                            socket.set_nodelay(true).unwrap();
                            let Some(request) = read_request(&mut socket) else { return };
                            let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                            maximum.fetch_max(count, Ordering::SeqCst);
                            let sequence = { let mut seen = record.lock().unwrap(); seen.push(request.clone()); seen.len() };
                            let response = response_for(protocol, &mode, &request, sequence);
                            write_response(&mut socket, response);
                            active.fetch_sub(1, Ordering::SeqCst);
                        }));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(2)),
                    Err(error) => panic!("synthetic listener failed: {error}"),
                }
            }
            for worker in workers { worker.join().unwrap(); }
        });
        Self { url, seen, max_active, stop, listener: Some(acceptor), gate }
    }
    fn requests(&self) -> Vec<Request> { self.seen.lock().unwrap().clone() }
    fn inference(&self) -> Vec<Request> { self.requests().into_iter().filter(|request| request.method == "POST" && request.body["stream"] == true).collect() }
    fn discoveries(&self) -> usize { self.requests().iter().filter(|request| request.method == "GET").count() }
    fn wait_for_inference(&self, expected: usize) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.inference().len() < expected { assert!(Instant::now() < deadline, "synthetic request did not arrive"); thread::sleep(Duration::from_millis(5)); }
    }
}
impl Drop for FakeSite {
    fn drop(&mut self) {
        if let Some(gate) = &self.gate { gate.open(); }
        self.stop.store(true, Ordering::SeqCst);
        if let Some(listener) = self.listener.take() { listener.join().unwrap(); }
    }
}

fn read_request(socket: &mut TcpStream) -> Option<Request> {
    let mut bytes = Vec::new(); let mut chunk = [0u8; 4096];
    loop {
        let count = socket.read(&mut chunk).ok()?; if count == 0 { return None; } bytes.extend_from_slice(&chunk[..count]);
        if bytes.len() > 1024 * 1024 { panic!("synthetic request exceeded test limit"); }
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            let headers = std::str::from_utf8(&bytes[..end]).ok()?;
            let length = headers.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").and_then(|value| value.trim().parse::<usize>().ok())).unwrap_or(0);
            if bytes.len() < end + 4 + length { continue; }
            let mut first = headers.lines().next()?.split_whitespace();
            return Some(Request { method: first.next()?.into(), path: first.next()?.into(), headers: headers.to_ascii_lowercase(), body: serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap_or(Value::Null) });
        }
    }
}
fn write_response(socket: &mut TcpStream, response: Response) {
    let length = response.parts.iter().map(Vec::len).sum::<usize>();
    let mut headers = format!("HTTP/1.1 {} Synthetic\r\nContent-Type: {}\r\nConnection: close\r\n", response.status, response.content_type);
    if response.chunked { headers.push_str("Transfer-Encoding: chunked\r\n"); } else { headers.push_str(&format!("Content-Length: {length}\r\n")); }
    if let Some(location) = response.location { headers.push_str(&format!("Location: {location}\r\n")); }
    if socket.write_all((headers + "\r\n").as_bytes()).is_err() { return; }
    for (index, part) in response.parts.iter().enumerate() {
        let written = if response.chunked {
            socket.write_all(format!("{:x}\r\n", part.len()).as_bytes()).and_then(|_| socket.write_all(part)).and_then(|_| socket.write_all(b"\r\n"))
        } else { socket.write_all(part) };
        if written.is_err() { return; }
        if socket.flush().is_err() { return; }
        if response.pause_after == Some(index + 1) { if let Some(gate) = &response.gate { gate.wait(); } }
    }
    if response.chunked { let _ = socket.write_all(b"0\r\n\r\n"); }
}

fn event(kind: &str, value: Value) -> String { format!("{}data: {value}\n\n", if kind.is_empty() { String::new() } else { format!("event: {kind}\n") }) }
fn text_stream(protocol: Protocol, model: &str, text: &str) -> String {
    match protocol {
        Protocol::OpenAi => event("", json!({"model":model,"choices":[{"index":0,"delta":{"content":text},"finish_reason":null}]}))
            + &event("", json!({"model":model,"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":3,"total_tokens":5}})) + "data: [DONE]\n\n",
        Protocol::Anthropic => event("message_start", json!({"type":"message_start","message":{"model":model,"usage":{"input_tokens":2}}}))
            + &event("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}))
            + &event("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}))
            + &event("content_block_stop", json!({"type":"content_block_stop","index":0}))
            + &event("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}))
            + &event("message_stop", json!({"type":"message_stop"})),
    }
}
fn tool_stream(protocol: Protocol, model: &str, id: &str, token: &str) -> String {
    let encoded = json!({"token":token}).to_string(); let split = encoded.len() / 2;
    match protocol {
        Protocol::OpenAi => event("", json!({"model":model,"choices":[{"delta":{"tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":"fixture.lookup","arguments":&encoded[..split]}}]}}]}))
            + &event("", json!({"model":model,"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":&encoded[split..]}}]},"finish_reason":"tool_calls"}]})) + "data: [DONE]\n\n",
        Protocol::Anthropic => event("message_start", json!({"type":"message_start","message":{"model":model}}))
            + &event("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":id,"name":"fixture.lookup","input":{}}}))
            + &event("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":&encoded[..split]}}))
            + &event("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":&encoded[split..]}}))
            + &event("content_block_stop", json!({"type":"content_block_stop","index":0}))
            + &event("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}))
            + &event("message_stop", json!({"type":"message_stop"})),
    }
}
fn tool_token(body: &Value) -> Option<String> {
    let tool = body["tools"].as_array()?.first()?;
    tool["function"]["parameters"]["properties"]["token"]["enum"][0].as_str()
        .or_else(|| tool["input_schema"]["properties"]["token"]["enum"][0].as_str()).map(str::to_string)
}
fn tool_result(body: &Value) -> Option<(String, String)> {
    for message in body["messages"].as_array()?.iter().rev() {
        if message["role"] == "tool" { return Some((message["tool_call_id"].as_str()?.into(), message["content"].as_str()?.into())); }
        if let Some(blocks) = message["content"].as_array() {
            if let Some(block) = blocks.iter().find(|block| block["type"] == "tool_result") {
                return Some((block["tool_use_id"].as_str()?.into(), block["content"].as_str()?.into()));
            }
        }
    }
    None
}
fn response_for(protocol: Protocol, mode: &Mode, request: &Request, sequence: usize) -> Response {
    if request.method == "GET" { return Response::json(json!({"data":[{"id":"same-model"},{"id":"fast-model"}]})); }
    let model = request.body["model"].as_str().unwrap_or("missing-model");
    if request.body["stream"] != true {
        return Response::json(json!({"model":model,"choices":[{"finish_reason":"stop","message":{"content":"legacy synthetic ready"}}]}));
    }
    if let Mode::Redirect(location) = mode { return Response { status: 302, content_type: "text/plain", location: Some(location.clone()), parts: Vec::new(), chunked: false, pause_after: None, gate: None }; }
    if matches!(mode, Mode::Empty) { return Response::sse(event("", json!({"choices":[{"delta":{},"finish_reason":null}]}))); }
    let actual = if matches!(mode, Mode::WrongProtocol) { match protocol { Protocol::OpenAi => Protocol::Anthropic, Protocol::Anthropic => Protocol::OpenAi } } else { protocol };
    let wire = if let Some(token) = tool_token(&request.body) {
        tool_stream(actual, model, &format!("call-{sequence}"), &token)
    } else if let Some((_, value)) = tool_result(&request.body) {
        text_stream(actual, model, if matches!(mode, Mode::WrongEcho) { "incorrect synthetic tool value" } else { &value })
    } else { text_stream(actual, model, "ready 合成方差") };
    let mut response = Response::sse(wire.clone());
    if let Mode::Hold(gate) = mode {
        let end = wire.find("\n\n").unwrap() + 2;
        response.parts = vec![wire.as_bytes()[..end].to_vec(), wire.as_bytes()[end..].to_vec()];
        response.pause_after = Some(1); response.gate = Some(gate.clone());
    }
    response
}

fn setup() -> (tempfile::TempDir, Arc<Core>) { let (directory, core) = test_support::core(); (directory, Arc::new(core)) }
fn configure(core: &Core, site: &FakeSite, id: &str, protocol: Protocol, key: &str) -> Value {
    core.call("providers.save", json!({"id":id,"type":match protocol {Protocol::OpenAi=>"openai-compatible",Protocol::Anthropic=>"anthropic-messages"},
        "name":format!("合成站 {id}"),"baseUrl":format!("{}/v1",site.url),"defaultModel":"same-model","models":["same-model","fast-model"],"timeoutSeconds":3,"capabilities":["chat"]})).unwrap();
    core.call("providers.secret.set", json!({"id":id,"value":key})).unwrap();
    core.provider(id).unwrap()
}
fn target(id: &str, model: &str, capability: &str) -> Value { json!({"providerId":id,"model":model,"capability":capability}) }
fn batch(core: &Core, name: &str, targets: Vec<Value>) -> Value {
    core.call("providers.probe.batch", json!({"batchId":name,"confirmed":true,"costAcknowledged":true,"targets":targets,"parameters":{"maxTokens":64}})).unwrap()
}
fn request_total(batch: &Value) -> u64 { batch["results"].as_array().unwrap().iter().map(|result| result["requestCount"].as_u64().unwrap()).sum() }
fn assert_wire(site: &FakeSite, protocol: Protocol, key: &str) {
    for request in site.inference() {
        assert_eq!(request.method, "POST"); assert_eq!(request.body["stream"], true); assert_eq!(request.body["max_tokens"], 64);
        assert!(matches!(request.body["model"].as_str(), Some("same-model" | "fast-model")));
        assert_eq!(request.path, match protocol { Protocol::OpenAi => "/v1/chat/completions", Protocol::Anthropic => "/v1/messages" });
        assert!(request.headers.contains(&format!("{}: {}", match protocol { Protocol::OpenAi => "authorization", Protocol::Anthropic => "x-api-key" }, match protocol { Protocol::OpenAi => format!("bearer {key}"), Protocol::Anthropic => key.into() })));
        if matches!(protocol, Protocol::Anthropic) { assert!(request.headers.contains("anthropic-version: 2023-06-01")); }
    }
}

#[test]
fn g1_two_sites_four_text_targets_and_two_tool_roundtrips_are_eight_requests() {
    let (_directory, core) = setup();
    let alpha = FakeSite::new(Protocol::OpenAi, Mode::Good); let beta = FakeSite::new(Protocol::Anthropic, Mode::Good);
    let a = configure(&core, &alpha, "alpha", Protocol::OpenAi, "synthetic-alpha-key");
    let b = configure(&core, &beta, "beta", Protocol::Anthropic, "synthetic-beta-key");
    let legacy = core.call("providers.test", json!({"id":"alpha"})).unwrap(); assert_eq!(legacy["status"], "ok");
    let last_test = core.provider("alpha").unwrap()["lastTest"].clone();
    assert_eq!(alpha.requests().len(), 1, "the legacy JSON diagnostic is a separate request");
    let text = batch(&core, "g1-four-text", vec![target("alpha","same-model","text"),target("alpha","fast-model","text"),target("beta","same-model","text"),target("beta","fast-model","text")]);
    assert_eq!(text["status"], "completed"); assert_eq!(request_total(&text), 4); assert_eq!(text["requestLimit"], 4);
    assert!(text["results"].as_array().unwrap().iter().all(|result| result["status"] == "ok"));
    let tools = batch(&core, "g1-two-tools", vec![target("alpha","same-model","tools"),target("beta","same-model","tools")]);
    assert_eq!(request_total(&tools), 4); assert_eq!(tools["requestLimit"], 4);
    assert!(tools["results"].as_array().unwrap().iter().all(|result| result["status"] == "ok" && result["toolReceipt"]["matched"] == true));
    assert_eq!(alpha.inference().len() + beta.inference().len(), 8); assert_eq!(alpha.discoveries() + beta.discoveries(), 0);
    assert_eq!(alpha.max_active.load(Ordering::SeqCst), 1); assert_eq!(beta.max_active.load(Ordering::SeqCst), 1);
    assert_wire(&alpha, Protocol::OpenAi, "synthetic-alpha-key"); assert_wire(&beta, Protocol::Anthropic, "synthetic-beta-key");
    for site in [&alpha, &beta] { for request in site.inference() { if let Some((returned_id, _)) = tool_result(&request.body) {
        let matching = request.body["messages"].as_array().unwrap().iter().any(|message|
            message["tool_calls"].as_array().is_some_and(|calls| calls.iter().any(|call| call["id"] == returned_id)) ||
            message["content"].as_array().is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "tool_use" && block["id"] == returned_id)));
        assert!(matching, "tool result uses the original call ID");
    } } }
    assert_eq!(core.provider("alpha").unwrap()["lastTest"], last_test); assert!(core.provider("beta").unwrap()["lastTest"].is_null());
    let listed = core.call("providers.probe.list", json!({})).unwrap(); assert_eq!(listed["items"].as_array().unwrap().len(), 6);
    for result in listed["items"].as_array().unwrap() { assert_eq!(result["current"], true); assert_eq!(result["revision"], if result["providerId"] == "alpha" {a["revision"].clone()} else {b["revision"].clone()}); }
    assert!(!listed.to_string().contains("synthetic-alpha-key") && !listed.to_string().contains("synthetic-beta-key"));
    assert_eq!(core.call("providers.probe.status", json!({"batchId":"g1-two-tools"})).unwrap()["status"], "completed");
    assert!(core.call("providers.probe.batch", json!({"batchId":"g1-two-tools","confirmed":true,"costAcknowledged":true,"targets":[target("alpha","same-model","tools")]})).is_err());
    assert_eq!(alpha.inference().len() + beta.inference().len(), 8, "reusing a batch ID does not send again");
}

#[test]
fn g1_t04_http_200_without_text_and_end_is_one_failed_request() {
    let (_directory, core) = setup(); let site = FakeSite::new(Protocol::OpenAi, Mode::Empty);
    configure(&core, &site, "empty", Protocol::OpenAi, "synthetic-empty-key");
    let result = batch(&core, "g1-empty", vec![target("empty","same-model","text")]);
    assert_eq!(result["results"][0]["status"], "failed");
    assert_eq!(request_total(&result), 1, "{result}");
    assert_eq!(site.inference().len(), 1, "request summaries: {:?}", site.requests().iter().map(|r|(&r.method,&r.path,r.body["stream"].clone(),r.body.is_null())).collect::<Vec<_>>());
}

#[test]
fn g1_save_retry_reuses_the_original_result_without_another_http_request() {
    let (directory,core)=setup();let site=FakeSite::new(Protocol::OpenAi,Mode::Good);
    configure(&core,&site,"save-only",Protocol::OpenAi,"synthetic-save-key");
    core.put_setting("providerTargetTests",&json!([])).unwrap();
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER g1_target_save_failure BEFORE UPDATE ON settings WHEN NEW.key='providerTargetTests' BEGIN SELECT RAISE(ABORT,'synthetic save failure'); END;").unwrap();
    let first=batch(&core,"g1-save-only",vec![target("save-only","same-model","text")]);
    assert_eq!(first["status"],"save-pending");assert_eq!(first["results"][0]["status"],"ok");assert_eq!(first["results"][0]["persistence"],"pending");
    let original_id=first["results"][0]["id"].clone();assert_eq!(site.inference().len(),1);
    assert!(core.call("providers.probe.batch",json!({"batchId":"g1-do-not-resend","confirmed":true,"costAcknowledged":true,"targets":[target("save-only","same-model","text")]})).is_err());
    core.db.lock().unwrap().execute_batch("DROP TRIGGER g1_target_save_failure;").unwrap();drop(core);
    let reopened=Core::open(directory.path()).unwrap();
    for _ in 0..2 {assert_eq!(reopened.call("providers.probe.save.retry",json!({"batchId":"g1-save-only"})).unwrap()["newModelRequests"],0);}
    let saved=reopened.call("providers.probe.list",json!({})).unwrap();assert_eq!(saved["items"].as_array().unwrap().len(),1);assert_eq!(saved["items"][0]["id"],original_id);assert_eq!(saved["items"][0]["persistence"],"saved");assert_eq!(site.inference().len(),1);
}

#[test]
fn g1_another_core_keeps_the_live_batch_and_cannot_start_a_parallel_batch() {
    let (directory,core)=setup();let gate=Arc::new(Gate::default());let site=FakeSite::new(Protocol::OpenAi,Mode::Hold(gate.clone()));
    configure(&core,&site,"owned",Protocol::OpenAi,"synthetic-owned-key");
    thread::scope(|scope|{
        let worker=scope.spawn(||batch(&core,"g1-live-owner",vec![target("owned","same-model","text")]));site.wait_for_inference(1);
        let other=Core::open(directory.path()).unwrap();assert_eq!(other.call("providers.probe.status",json!({"batchId":"g1-live-owner"})).unwrap()["status"],"running");
        assert!(other.call("providers.probe.batch",json!({"batchId":"g1-parallel-refused","confirmed":true,"costAcknowledged":true,"targets":[target("owned","same-model","text")]})).is_err());
        gate.open();assert_eq!(worker.join().unwrap()["status"],"completed");
    });assert_eq!(site.inference().len(),1);
}

#[test]
fn g1_t05_wrong_random_tool_echo_fails_after_exactly_two_tool_requests() {
    let (_directory, core) = setup(); let site = FakeSite::new(Protocol::OpenAi, Mode::WrongEcho);
    configure(&core, &site, "echo", Protocol::OpenAi, "synthetic-echo-key");
    assert_eq!(batch(&core,"g1-echo-text",vec![target("echo","same-model","text")])["results"][0]["status"], "ok");
    let baseline = site.inference().len(); let result = batch(&core,"g1-wrong-echo",vec![target("echo","same-model","tools")]);
    assert_eq!(result["results"][0]["status"], "failed"); assert_eq!(request_total(&result), 2); assert_eq!(site.inference().len() - baseline, 2);
}

#[test]
fn g1_cancel_during_a_slow_stream_prevents_the_next_same_site_request() {
    let (_directory, core) = setup(); let gate = Arc::new(Gate::default()); let site = FakeSite::new(Protocol::OpenAi, Mode::Hold(gate.clone()));
    configure(&core, &site, "slow", Protocol::OpenAi, "synthetic-slow-key");
    thread::scope(|scope| {
        let worker = scope.spawn(|| batch(&core,"g1-stop",vec![target("slow","same-model","text"),target("slow","fast-model","text")]));
        site.wait_for_inference(1); assert_eq!(core.call("providers.probe.status",json!({"batchId":"g1-stop"})).unwrap()["status"], "running");
        let stopped_at = Instant::now(); core.call("request.cancel",json!({"requestId":"g1-stop"})).unwrap();
        let result = worker.join().unwrap();
        assert!(stopped_at.elapsed() < Duration::from_secs(2), "stop returns before the stalled fixture's three-second release"); gate.open();
        assert_eq!(result["status"], "cancelled"); assert_eq!(request_total(&result), 1); assert_eq!(site.inference().len(), 1);
        assert!(result["results"].as_array().unwrap().iter().all(|result| result["status"] == "cancelled"));
    });
    thread::sleep(Duration::from_millis(30)); assert_eq!(site.inference().len(), 1, "late stream data does not start a new request");
}

#[test]
fn g1_rotating_a_key_while_a_probe_runs_keeps_old_success_out_of_the_new_revision() {
    let (_directory, core) = setup(); let gate = Arc::new(Gate::default()); let site = FakeSite::new(Protocol::OpenAi, Mode::Hold(gate.clone()));
    let old = configure(&core, &site, "rotate", Protocol::OpenAi, "synthetic-old-key");
    thread::scope(|scope| {
        let worker = scope.spawn(|| batch(&core,"g1-old-generation",vec![target("rotate","same-model","text")]));
        site.wait_for_inference(1); core.call("providers.secret.set",json!({"id":"rotate","value":"synthetic-new-key"})).unwrap(); gate.open();
        let result = worker.join().unwrap(); assert_eq!(result["results"][0]["status"], "superseded"); assert_eq!(result["results"][0]["revision"], old["revision"]);
    });
    let current = core.provider("rotate").unwrap(); assert_ne!(old["revision"], current["revision"]);
    let listed = core.call("providers.probe.list",json!({})).unwrap(); assert_eq!(listed["items"][0]["current"], false);
    assert_eq!(site.inference().len(), 1); assert!(site.inference()[0].headers.contains("authorization: bearer synthetic-old-key"));
    let next = batch(&core,"g1-new-generation",vec![target("rotate","same-model","text")]); assert_eq!(next["results"][0]["status"], "ok"); assert_eq!(next["results"][0]["revision"], current["revision"]);
    assert_eq!(site.inference().len(), 2); assert!(site.inference()[1].headers.contains("authorization: bearer synthetic-new-key"));
}

#[test]
fn g1_cross_origin_redirect_never_receives_the_request_or_credential() {
    let (_directory, core) = setup(); let destination = FakeSite::new(Protocol::OpenAi, Mode::Good);
    let redirect = FakeSite::new(Protocol::OpenAi,Mode::Redirect(format!("{}/v1/chat/completions",destination.url)));
    configure(&core,&redirect,"redirect",Protocol::OpenAi,"synthetic-redirect-key");
    let result = batch(&core,"g1-redirect",vec![target("redirect","same-model","text")]);
    assert_eq!(result["results"][0]["status"], "failed"); assert_eq!(redirect.inference().len(), 1);
    thread::sleep(Duration::from_millis(30)); assert!(destination.requests().is_empty(), "no request, header or body reaches the redirected origin");
    assert!(!result.to_string().contains("synthetic-redirect-key"));
}

#[test]
fn g1_protocol_mismatch_is_failed_without_fallback_on_either_adapter() {
    for (name,protocol) in [("wrong-openai",Protocol::OpenAi),("wrong-anthropic",Protocol::Anthropic)] {
        let (_directory, core) = setup(); let site = FakeSite::new(protocol,Mode::WrongProtocol);
        configure(&core,&site,name,protocol,"synthetic-protocol-key");
        let result = batch(&core,name,vec![target(name,"same-model","text")]);
        assert_eq!(result["results"][0]["status"], "failed"); assert_eq!(request_total(&result), 1); assert_eq!(site.inference().len(), 1);
    }
}

#[test]
fn g1_import_preview_abandon_confirm_and_reopen_do_not_discover_models() {
    let (directory, core) = setup(); let alpha = FakeSite::new(Protocol::OpenAi,Mode::Good); let beta = FakeSite::new(Protocol::Anthropic,Mode::Good);
    let original = configure(&core,&alpha,"manual",Protocol::OpenAi,"synthetic-manual-key");
    let file = directory.path().join("synthetic-providers.json");
    std::fs::write(&file,json!({"schemaVersion":1,"providers":[
        {"id":"external-alpha","name":"导入合成甲","protocol":"openai-chat-completions","baseUrl":format!("{}/v1",alpha.url),"models":["same-model","fast-model"]},
        {"id":"external-beta","name":"导入合成乙","protocol":"anthropic-messages","baseUrl":format!("{}/v1",beta.url),"models":["same-model","fast-model"]}
    ]}).to_string()).unwrap();
    let abandoned = core.call("providers.import.preview",json!({"path":file})).unwrap(); assert_eq!(abandoned["networkRequests"], 0);
    assert_eq!(abandoned["items"].as_array().unwrap().len(), 2); assert!(alpha.requests().is_empty() && beta.requests().is_empty());
    let preview = core.call("providers.import.preview",json!({"path":file})).unwrap();
    let saved = core.call("providers.import.confirm",json!({"path":file,"fingerprint":preview["fingerprint"],"confirmed":true,"selections":[{"candidateId":"candidate-0","action":"add"},{"candidateId":"candidate-1","action":"skip"}]})).unwrap();
    assert_eq!(saved["saved"], 1); assert_eq!(saved["skipped"], 1); assert_eq!(saved["networkRequests"], 0);
    let repeated = core.call("providers.import.preview",json!({"path":file})).unwrap(); assert_eq!(repeated["items"][0]["status"], "duplicate");
    let skipped = core.call("providers.import.confirm",json!({"path":file,"fingerprint":repeated["fingerprint"],"confirmed":true,"selections":[{"candidateId":"candidate-0","action":"skip"},{"candidateId":"candidate-1","action":"skip"}]})).unwrap();
    assert_eq!(skipped["saved"], 0); assert_eq!(skipped["skipped"], 2);
    assert_eq!(core.provider("manual").unwrap()["revision"], original["revision"]); assert!(alpha.requests().is_empty() && beta.requests().is_empty());
    core.call("providers.models",json!({"id":"manual"})).unwrap(); assert_eq!(alpha.discoveries(), 1); assert!(alpha.inference().is_empty() && beta.requests().is_empty());
    let before = core.call("providers.probe.list",json!({})).unwrap(); drop(core);
    let reopened = Core::open(directory.path()).unwrap(); reopened.call("providers.list",json!({})).unwrap();
    assert_eq!(reopened.call("providers.probe.list",json!({})).unwrap(), before);
    assert_eq!(alpha.discoveries(), 1, "reopen did not issue another GET"); assert!(alpha.inference().is_empty() && beta.requests().is_empty());
}
