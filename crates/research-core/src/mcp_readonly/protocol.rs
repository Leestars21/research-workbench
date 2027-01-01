//! Pure request/prepare/commit state machine. No stdio executable or broker fallback.
use crate::mcp_readonly::{catalog::{self, Tool}, framing::{self, FrameError}, memory::{self, Code, Memory}};
use serde_json::{json, Value};
use crate::mcp_readonly::broker::{Broker, Rejection, Ticket};
use std::collections::{BTreeMap, HashSet};

pub const MODERN: &str = "2026-07-28";
pub const LEGACY: &str = "2025-11-25";
const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const CLIENT_KEY: &str = "io.modelcontextprotocol/clientInfo";
const MAX_USED_IDS: usize = 512;
const MAX_PENDING: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route { NotMcp, Rejected, Mcp { profile: String } }

/// Call this before any legacy options/environment/workspace parsing.
/// Non-MCP commands are returned intact to the owning application, never executed here.
pub fn classify(args: &[String]) -> Route {
    let mut command = 0;
    while args.get(command).is_some_and(|arg| arg == "--data-dir") {
        if args.get(command + 1).is_none() { return Route::NotMcp; }
        command += 2;
    }
    if args.get(command).map(String::as_str) != Some("mcp") { return Route::NotMcp; }
    if args.len() != 3 || args[0] != "mcp" || args[1] != "--profile" { return Route::Rejected; }
    let alias = &args[2];
    if alias.is_empty() || alias.len() > 32
        || !alias.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { return Route::Rejected; }
    Route::Mcp { profile: alias.clone() }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome { Ready(u64), Silent, Closed, Backpressure }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Era { Unset, Modern, LegacyInitializing, LegacyWaiting, LegacyReady }

enum BrokerPending { Directory, Active, Call(Ticket) }

struct Pending { broker: Option<BrokerPending>, id: Option<Value>, bytes: Vec<u8>, epoch: Option<u64>,
    authorization_epoch: Option<u64>, initialize: bool, prepared_at: u64 }

pub struct Session {
    broker: Option<Broker>, bridge_bytes: usize, memory: Memory, era: Era, seen: HashSet<String>, pending: BTreeMap<u64, Pending>,
    next_ticket: u64, closed: bool, directory: Vec<Value>, now: u64,
}

impl Default for Session {
    fn default() -> Self {
        Self { broker:None,bridge_bytes:0,memory:Memory::default(),era:Era::Unset,seen:HashSet::new(),pending:BTreeMap::new(),
            next_ticket:0,closed:false,directory:catalog::catalog(),now:0 }
    }
}

fn server_info() -> Value { json!({"name":"research-workbench","version":"0.7.0-test"}) }
fn capabilities() -> Value { json!({"tools":{"listChanged":false}}) }

fn rpc_error(id: Option<Value>, code: i64) -> Value {
    let message = match code {
        -32700 => "Parse error", -32600 => "Invalid request", -32601 => "Method not found",
        -32602 => "Invalid params", -32022 => "Unsupported protocol version", _ => "Internal error",
    };
    let mut response = json!({"jsonrpc":"2.0","error":{"code":code,"message":message}});
    if let Some(id) = id { response["id"] = id; }
    response
}

fn text(value: &Value, max: usize) -> bool {
    value.as_str().is_some_and(|s| !s.is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control))
}

fn valid_id(value: &Value) -> bool {
    value.as_i64().is_some() || value.as_u64().is_some() || (value.is_string() && text(value, 128))
}

fn closed(value: &Value, keys: &[&str]) -> bool {
    value.as_object().is_some_and(|object| object.keys().all(|key| keys.contains(&key.as_str())))
}

fn client_info(value: &Value) -> bool {
    closed(value, &["name","version"]) && text(&value["name"],80) && text(&value["version"],80)
}

fn version_shape(value: &str) -> bool {
    value.len() == 10 && value.bytes().enumerate().all(|(i,b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() })
}

impl Session {
    #[cfg(test)]
    pub(crate) fn fixture() -> Self { Self { memory:Memory::fixture(),..Self::default() } }

    /// Moves an existing broker; this does not create or enlarge an authorization.
    pub fn with_broker(broker: Broker) -> Self { Self {broker:Some(broker),..Self::default()} }

    pub fn revoke(&mut self) {
        self.memory.revoke();self.pending.clear();
        if let Some(broker)=self.broker.as_mut() {broker.revoke()}
    }

    pub fn eof(&mut self) {
        self.closed = true; self.revoke(); self.seen.clear();
    }

    fn prepare(&mut self, value: Value, id: Option<Value>, epoch: Option<u64>, initialize: bool) -> Outcome {
        if self.pending.len() >= MAX_PENDING { return Outcome::Backpressure; }
        let Ok(mut bytes) = serde_json::to_vec(&value) else { self.eof(); return Outcome::Closed; };
        bytes.push(b'\n');
        let maximum = if epoch.is_some() { memory::MAX_FRAME_BYTES } else { memory::MAX_DIRECTORY_BYTES };
        if bytes.len() > maximum { self.eof(); return Outcome::Closed; }
        let ticket = self.next_ticket;
        let Some(next) = ticket.checked_add(1) else { self.eof(); return Outcome::Closed; };
        self.next_ticket = next;
        self.pending.insert(ticket,Pending { broker:None,id,bytes,epoch,authorization_epoch:None,initialize,prepared_at:self.now });
        Outcome::Ready(ticket)
    }

    fn error(&mut self, id: Option<Value>, code: i64) -> Outcome {
        self.prepare(rpc_error(id.clone(),code),id,None,false)
    }

    fn response(&self, id: Value, mut result: Value) -> Value {
        if self.era == Era::Modern {
            result["resultType"] = json!("complete");
            result["_meta"] = json!({"io.modelcontextprotocol/serverInfo":server_info()});
        }
        json!({"jsonrpc":"2.0","id":id,"result":result})
    }

    fn result(&mut self, id: Value, result: Value, epoch: Option<u64>, initialize: bool) -> Outcome {
        self.prepare(self.response(id.clone(),result),Some(id),epoch,initialize)
    }

    fn mark_broker(&mut self, outcome: Outcome, guard: BrokerPending) -> Outcome {
        if let Outcome::Ready(ticket)=outcome {if let Some(p)=self.pending.get_mut(&ticket) {p.broker=Some(guard)}}
        outcome
    }

    fn broker_call(&mut self, id: Value, params: &Value, now: u64) -> Outcome {
        if !closed(params,&["_meta","name","arguments"])||!text(&params["name"],80) {return self.error(Some(id),-32602)}
        let name=params["name"].as_str().unwrap();
        let broker=self.broker.as_mut().unwrap();
        if !broker.catalog(now).iter().any(|tool|tool["name"]==name) {return self.error(Some(id),-32602)}
        let Ok(arguments)=serde_json::to_vec(&params["arguments"]) else {return self.error(Some(id),-32603)};
        match broker.prepare(name,&arguments,now) {
            Ok(ticket)=>{
                let outcome=self.result(id,json!({}),None,false);
                if !matches!(outcome,Outcome::Ready(_)) {if let Some(b)=self.broker.as_mut() {b.cancel(ticket)}}
                self.mark_broker(outcome,BrokerPending::Call(ticket))
            }
            Err(Rejection::Protocol(code))=>self.error(Some(id),code),
            Err(Rejection::Backpressure)=>Outcome::Backpressure,
            Err(Rejection::Tool(code))=>{
                let dto=memory::failure(code);let body=serde_json::to_string(&dto).unwrap_or_default();
                let outcome=self.result(id,json!({"content":[{"type":"text","text":body}],"structuredContent":dto,"isError":true}),None,false);
                self.mark_broker(outcome,BrokerPending::Active)
            }
        }
    }

    fn tool_result(&mut self, id: Value, tool: Tool, mut dto: Value) -> Outcome {
        let mut body = serde_json::to_string(&dto).unwrap_or_default();
        if body.len() > memory::MAX_DTO_BYTES || catalog::validate_output(tool,&dto).is_err() {
            dto = memory::failure(if body.len() > memory::MAX_DTO_BYTES { Code::LimitExceeded } else { Code::Internal });
            body = serde_json::to_string(&dto).unwrap_or_default();
        }
        let result = json!({"content":[{"type":"text","text":body}],
            "structuredContent":dto,"isError":dto["ok"] != true});
        self.result(id,result,self.memory.epoch(),false)
    }

    fn modern_meta(&mut self, params: &Value, id: Value) -> Result<(), Outcome> {
        let meta = &params["_meta"];
        if !closed(meta,&[VERSION_KEY,CAPABILITIES_KEY,CLIENT_KEY]) || !meta[CAPABILITIES_KEY].is_object()
            || meta.get(CLIENT_KEY).is_some_and(|info| !client_info(info)) {
            return Err(self.error(Some(id),-32602));
        }
        let Some(version) = meta[VERSION_KEY].as_str().filter(|s| version_shape(s)) else {
            return Err(self.error(Some(id),-32602));
        };
        if version != MODERN {
            let mut response = rpc_error(Some(id.clone()),-32022);
            response["error"]["data"] = json!({"supported":[MODERN,LEGACY],"requested":version});
            return Err(self.prepare(response,Some(id),None,false));
        }
        Ok(())
    }

    pub fn receive(&mut self, line: &[u8], now: u64) -> Outcome {
        if self.closed { return Outcome::Closed; }
        self.memory.observe_time(now);
        if let Some(b)=self.broker.as_mut() {let _=b.catalog(now);}
        self.now = now;
        let request = match framing::decode(line) {
            Ok(value) => value,
            Err(FrameError::TooLong) => { self.eof(); return Outcome::Closed; },
            Err(FrameError::TooDeep) => return self.error(None,-32600),
            Err(FrameError::Parse) => return self.error(None,-32700),
        };
        let id = request.get("id").filter(|id| valid_id(id)).cloned();
        if !closed(&request,&["jsonrpc","id","method","params"]) || request["jsonrpc"] != "2.0"
            || !text(&request["method"],80) || (request.get("id").is_some() && id.is_none()) {
            return self.error(id,-32600);
        }
        let method = request["method"].as_str().unwrap();
        let params = request.get("params").cloned().unwrap_or(json!({}));
        if id.is_none() { return self.notification(method,&params); }
        // Notifications can cancel pending replies even while the response slots are full.
        // The caller retains request bytes and retries after draining; no ID or query is consumed.
        if self.pending.len() >= MAX_PENDING { return Outcome::Backpressure; }
        let id = id.unwrap();
        let id_key = serde_json::to_string(&id).unwrap();
        if self.seen.contains(&id_key) { return self.error(Some(id),-32600); }
        if self.seen.len() >= MAX_USED_IDS { self.eof(); return Outcome::Closed; }
        self.seen.insert(id_key);
        if !params.is_object() { return self.error(Some(id),-32602); }
        let marked = params.get("_meta").is_some() || method == "server/discover";
        match self.era {
            Era::Modern => {
                if !marked { return self.error(Some(id),-32602); }
                if let Err(outcome) = self.modern_meta(&params,id.clone()) { return outcome; }
            }
            Era::LegacyInitializing | Era::LegacyWaiting | Era::LegacyReady if marked => return self.error(Some(id),-32600),
            Era::Unset if marked => {
                if let Err(outcome) = self.modern_meta(&params,id.clone()) { return outcome; }
                self.era = Era::Modern;
            }
            _ => {}
        }
        if method == "initialize" && self.era != Era::Modern { return self.initialize(id,&params); }
        if method == "ping" && self.era != Era::Modern {
            if !closed(&params,&[]) { return self.error(Some(id),-32602); }
            return self.result(id,json!({}),None,false);
        }
        if matches!(method,"tools/list" | "tools/call") && !matches!(self.era,Era::Modern | Era::LegacyReady) {
            return self.error(Some(id),-32600);
        }
        match method {
            "server/discover" if self.era == Era::Modern => {
                if !closed(&params,&["_meta"]) { return self.error(Some(id),-32602); }
                self.result(id,json!({"supportedVersions":[MODERN,LEGACY],"capabilities":capabilities(),
                    "ttlMs":0,"cacheScope":"private"}),None,false)
            }
            "tools/list" => {
                if !closed(&params,&["_meta"]) { return self.error(Some(id),-32602); }
                if let Some(broker)=self.broker.as_mut() {
                    let tools=broker.catalog(now);let guarded=!tools.is_empty();
                    let mut result=json!({"tools":tools});
                    if self.era==Era::Modern {result["ttlMs"]=json!(0);result["cacheScope"]=json!("private")}
                    let outcome=self.result(id,result,None,false);
                    return if guarded {self.mark_broker(outcome,BrokerPending::Directory)} else {outcome};
                }
                let authorization_epoch = self.memory.epoch().filter(|_| self.memory.is_authorized(now));
                let tools = if authorization_epoch.is_some() { self.directory.clone() } else { vec![] };
                let mut result = json!({"tools":tools});
                if self.era == Era::Modern { result["ttlMs"] = json!(0); result["cacheScope"] = json!("private"); }
                // A visible directory needs a grant check, but retains its own frame limit and no business-byte charge.
                let outcome = self.result(id,result,None,false);
                if let Outcome::Ready(ticket) = outcome {
                    if let Some(pending) = self.pending.get_mut(&ticket) { pending.authorization_epoch = authorization_epoch; }
                }
                outcome
            }
            "tools/call" => {
                if self.broker.is_some() {return self.broker_call(id,&params,now)}
                let budget = self.memory.is_authorized(now).then(||self.memory.begin_call(now));
                if !closed(&params,&["_meta","name","arguments"]) || !text(&params["name"],80) {
                    return self.error(Some(id),-32602);
                }
                // A cached name never restores visibility or grants access.
                let Some(tool) = catalog::tool(params["name"].as_str().unwrap()).filter(|_| self.memory.is_authorized(now)) else {
                    return self.error(Some(id),-32602);
                };
                if let Some(Err(code)) = budget { return self.tool_result(id,tool,memory::failure(code)); }
                let arguments = match catalog::parse_arguments(tool,params["arguments"].clone()) {
                    Ok(arguments) => arguments,
                    Err(_) => return self.tool_result(id,tool,memory::failure(Code::InvalidArgument)),
                };
                let dto = self.memory.query(arguments,now).unwrap_or_else(memory::failure);
                self.tool_result(id,tool,dto)
            }
            _ => self.error(Some(id),-32601),
        }
    }

    fn initialize(&mut self, id: Value, params: &Value) -> Outcome {
        if self.era != Era::Unset { return self.error(Some(id),-32600); }
        if !closed(params,&["protocolVersion","capabilities","clientInfo"])
            || !params["capabilities"].is_object() || !client_info(&params["clientInfo"])
            || !params["protocolVersion"].as_str().is_some_and(version_shape) {
            return self.error(Some(id),-32602);
        }
        self.era = Era::LegacyInitializing;
        self.result(id,json!({"protocolVersion":LEGACY,"capabilities":capabilities(),"serverInfo":server_info()}),None,true)
    }

    fn notification(&mut self, method: &str, params: &Value) -> Outcome {
        if method == "notifications/initialized" && self.era == Era::LegacyWaiting && closed(params,&[]) {
            self.era = Era::LegacyReady;
        } else if method == "notifications/cancelled" && closed(params,&["requestId","reason"])
            && valid_id(&params["requestId"]) && params.get("reason").map_or(true,|reason|text(reason,100)) {
            // initialize cannot be cancelled; cancellation never creates an authorization.
            if let Some(broker)=self.broker.as_mut() {
                for pending in self.pending.values().filter(|p|!p.initialize&&p.id.as_ref()==Some(&params["requestId"])) {
                    if let Some(BrokerPending::Call(ticket))=&pending.broker {broker.cancel(*ticket)}
                }
            }
            self.pending.retain(|_,pending| pending.initialize || pending.id.as_ref() != Some(&params["requestId"]));
        }
        // No-ID calls and all notifications produce no response and no business execution.
        Outcome::Silent
    }

    pub fn take(&mut self, ticket: u64, now: u64) -> Option<Vec<u8>> {
        if self.closed { return None; }
        self.memory.observe_time(now);
        let mut pending = self.pending.remove(&ticket)?;
        if let Some(guard)=pending.broker.take() {
            let broker=self.broker.as_mut()?;
            if broker.catalog(now).is_empty() {self.eof();return None}
            let business=!matches!(&guard,BrokerPending::Directory);
            if business&&now.saturating_sub(pending.prepared_at)>=3_000 {self.eof();return None}
            if let BrokerPending::Call(token)=guard {
                let bytes=match broker.take(token,now) {Ok(Some(bytes))=>bytes,_=>{self.eof();return None}};
                let result:Value=match serde_json::from_slice(&bytes) {Ok(value)=>value,Err(_)=>{self.eof();return None}};
                let id=pending.id.clone()?;
                pending.bytes=match serde_json::to_vec(&self.response(id,result)) {Ok(bytes)=>bytes,Err(_)=>{self.eof();return None}};
                pending.bytes.push(b'\n');
            }
            let max=if business {memory::MAX_FRAME_BYTES} else {memory::MAX_DIRECTORY_BYTES};
            if pending.bytes.len()>max {self.eof();return None}
            if business {
                if pending.bytes.len()> (1024usize*1024).saturating_sub(self.bridge_bytes) {self.eof();return None}
                self.bridge_bytes+=pending.bytes.len();
            }
        }
        if let Some(epoch) = pending.authorization_epoch {
            if !self.memory.is_authorized(now) || self.memory.epoch() != Some(epoch) { self.eof(); return None; }
        }
        if let Some(epoch) = pending.epoch {
            if now.saturating_sub(pending.prepared_at) >= 3_000 { self.eof(); return None; }
            if self.memory.commit(epoch,pending.bytes.len(),now).is_err() { self.eof(); return None; }
        }
        if pending.initialize { self.era = Era::LegacyWaiting; }
        Some(pending.bytes)
    }
}
