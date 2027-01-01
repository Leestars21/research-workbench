//! Business adapter only: bounded argument JSON to a validated, revocable ToolResult.
use crate::mcp_readonly::{catalog, framing, memory::{self, Code}};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};

const MAX_RECORDS: usize = 500;
const MAX_CURSORS: usize = 64;
const MAX_CALLS: usize = 150;
const MAX_RATE: usize = 30;
const MAX_BYTES: usize = 1024 * 1024;
const CURSOR_MS: u64 = 300_000;
const COMMIT_MS: u64 = 3_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool { Projects, Status, Papers }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection { Tool(Code), Protocol(i64), Backpressure }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket(u64);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Request { Projects(catalog::ProjectArgs), Status(String), Papers(catalog::PaperArgs) }
impl Request {
    fn tool(&self) -> Tool { match self { Self::Projects(_) => Tool::Projects, Self::Status(_) => Tool::Status, Self::Papers(_) => Tool::Papers } }
    fn project(&self) -> Option<&str> { match self { Self::Projects(a) => a.project_id.as_deref(), Self::Status(id) => Some(id), Self::Papers(a) => Some(&a.project_id) } }
    fn limit(&self) -> usize { match self { Self::Projects(a) => a.limit, Self::Status(_) => 1, Self::Papers(a) => a.limit } }
    fn cursor(&self) -> Option<&str> { match self { Self::Projects(a) => a.cursor.as_deref(), Self::Status(_) => None, Self::Papers(a) => a.cursor.as_deref() } }
    fn key(&self) -> Self { let mut key=self.clone();match &mut key {Self::Projects(a)=>a.cursor=None,Self::Papers(a)=>a.cursor=None,Self::Status(_)=>{}};key }
}
#[derive(Deserialize)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
struct StatusArgs { project_id: String }
fn parse(tool: Tool, value: Value) -> Result<Request, Code> {
    match tool {
        Tool::Projects => match catalog::parse_arguments(catalog::Tool::Projects,value) { Ok(catalog::Arguments::Projects(a))=>Ok(Request::Projects(a)),_=>Err(Code::InvalidArgument) },
        Tool::Papers => match catalog::parse_arguments(catalog::Tool::Papers,value) { Ok(catalog::Arguments::Papers(a))=>Ok(Request::Papers(a)),_=>Err(Code::InvalidArgument) },
        Tool::Status => {let a:StatusArgs=serde_json::from_value(value).map_err(|_|Code::InvalidArgument)?;if !catalog::valid_id(&a.project_id,"pr") {return Err(Code::InvalidArgument)};Ok(Request::Status(a.project_id))}
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Binding { workspace: String, client: String, instance: u64, generation: u64, snapshot: String }
struct Record { id: String, project: String, item: Value }
struct Snapshot { binding: Binding, as_of: String, projects: Vec<Record>, papers: Vec<Record>, status: bool, paper_access: bool }
struct Grant { binding: Binding, expires: u64 }
struct Cursor { handle: String, key: Request, after: String, binding: Binding, expires: u64 }
struct Pending { bytes: Vec<u8>, binding: Binding, prepared: u64 }

/// No public constructor accepts a repository, grant, workspace path or credential.
#[derive(Default)]
pub struct Broker {
    snapshot: Option<Snapshot>, grant: Option<Grant>,
    cursors: Vec<Cursor>, seeds: VecDeque<String>, pending: BTreeMap<u64,Pending>,
    next_ticket: u64, last_now: u64, calls: usize, recent: VecDeque<u64>, committed: usize,
}
impl Broker {
    pub fn revoke(&mut self) {
        self.grant=None;self.snapshot=None;self.cursors.clear();self.seeds.clear();self.pending.clear();self.recent.clear();
    }
    /// The trusted owner must invalidate after source/workspace/lifecycle identity changes.
    pub fn invalidate_source(&mut self) { self.revoke(); }
    fn observe(&mut self, now: u64) {
        if now<self.last_now || self.grant.as_ref().is_some_and(|g|now>=g.expires) {self.revoke()}
        self.last_now=now;
    }
    fn authorized(&self) -> bool {match (&self.grant,&self.snapshot) {(Some(g),Some(s))=>g.binding==s.binding,_=>false}}
    pub fn catalog(&mut self, now: u64) -> Vec<Value> {
        self.observe(now);
        if !self.authorized() {return vec![]}
        let snapshot=self.snapshot.as_ref().unwrap();
        let mut tools=catalog::catalog();
        tools.retain(|t|t["name"]!="wb_papers" || snapshot.paper_access);
        if snapshot.status {tools.insert(1,status_definition())}
        tools
    }
    fn begin(&mut self, now: u64) -> Result<(),Code> {
        if self.calls>=MAX_CALLS {return Err(Code::LimitExceeded)}
        self.calls+=1;
        while self.recent.front().is_some_and(|t|now.saturating_sub(*t)>=60_000) {self.recent.pop_front();}
        if self.recent.len()>=MAX_RATE {return Err(Code::RateLimited)}
        self.recent.push_back(now);Ok(())
    }
    /// This accepts business arguments, not JSON-RPC. A's transport remains separate.
    pub fn prepare(&mut self, name: &str, arguments: &[u8], now: u64) -> Result<Ticket,Rejection> {
        self.observe(now);
        if !self.authorized() {return Err(Rejection::Tool(Code::AuthRequired))}
        if self.pending.len()>=2 {return Err(Rejection::Backpressure)}
        let s=self.snapshot.as_ref().unwrap();
        let tool=match name {"wb_projects"=>Tool::Projects,"wb_status" if s.status=>Tool::Status,"wb_papers" if s.paper_access=>Tool::Papers,_=>return Err(Rejection::Protocol(-32602))};
        self.begin(now).map_err(Rejection::Tool)?;
        let value=framing::decode(arguments).map_err(|_|Rejection::Tool(Code::InvalidArgument))?;
        let request=parse(tool,value).map_err(Rejection::Tool)?;
        let dto=self.query(request,now).map_err(Rejection::Tool)?;
        validate(tool,&dto).map_err(|_|Rejection::Tool(Code::Internal))?;
        let text=serde_json::to_string(&dto).map_err(|_|Rejection::Tool(Code::Internal))?;
        if text.len()>memory::MAX_DTO_BYTES {return Err(Rejection::Tool(Code::LimitExceeded))}
        let bytes=serde_json::to_vec(&json!({"content":[{"type":"text","text":text}],"structuredContent":dto,"isError":false})).map_err(|_|Rejection::Tool(Code::Internal))?;
        // Reserve 512 bytes for a future JSON-RPC envelope; no transport is implemented here.
        if bytes.len()+512>memory::MAX_FRAME_BYTES {return Err(Rejection::Tool(Code::LimitExceeded))}
        let ticket=self.next_ticket;self.next_ticket=self.next_ticket.checked_add(1).ok_or(Rejection::Tool(Code::LimitExceeded))?;
        self.pending.insert(ticket,Pending {bytes,binding:self.grant.as_ref().unwrap().binding.clone(),prepared:now});
        Ok(Ticket(ticket))
    }
    /// Recheck authorization at commit; invalidated or cancelled results cannot escape.
    pub fn take(&mut self, ticket: Ticket, now: u64) -> Result<Option<Vec<u8>>,Code> {
        self.observe(now);
        if !self.authorized() {return Err(Code::AuthRequired)}
        let Some(pending)=self.pending.remove(&ticket.0) else {return Ok(None)};
        if self.grant.as_ref().unwrap().binding!=pending.binding {self.revoke();return Err(Code::AuthRequired)}
        if now.saturating_sub(pending.prepared)>=COMMIT_MS {return Ok(None)}
        let charged=pending.bytes.len()+512;
        if charged>MAX_BYTES.saturating_sub(self.committed) {return Err(Code::LimitExceeded)}
        self.committed+=charged;Ok(Some(pending.bytes))
    }
    pub fn cancel(&mut self, ticket: Ticket) {self.pending.remove(&ticket.0);}
    fn query(&mut self, request: Request, now: u64) -> Result<Value,Code> {
        let s=self.snapshot.as_ref().ok_or(Code::AuthRequired)?;
        if request.project().is_some_and(|id|!s.projects.iter().any(|p|p.id==id)) {return Err(Code::NotAvailable)}
        if let Request::Papers(a)=&request {if let Some(id)=&a.paper_id {if !s.papers.iter().any(|p|p.id==*id&&p.project==a.project_id) {return Err(Code::NotAvailable)}}}
        if let Request::Status(project)=&request {
            let record=s.projects.iter().find(|p|p.id==*project).ok_or(Code::NotAvailable)?;
            let mut item=json!({"id":project,"projectId":project,"provenance":record.item["provenance"],"plannedMilestones":"unavailable"});
            if s.paper_access {item["paperCount"]=json!(s.papers.iter().filter(|p|p.project==*project).count())}
            return Ok(success(s,Tool::Status,vec![item],None))
        }
        self.cursors.retain(|c|now<c.expires);
        let key=request.key();
        let after=if let Some(handle)=request.cursor() {
            let cursor=self.cursors.iter().find(|c|c.handle==handle).ok_or(Code::InvalidCursor)?;
            if cursor.key!=key||cursor.binding!=s.binding {return Err(Code::InvalidCursor)}
            Some(cursor.after.clone())
        } else {None};
        let records=match &request {Request::Projects(_)=>&s.projects,_=>&s.papers};
        if s.projects.len()+s.papers.len()>MAX_RECORDS {return Err(Code::LimitExceeded)}
        let selected:Vec<&Record>=records.iter().filter(|r|match &request {
            Request::Projects(a)=>a.project_id.as_ref().map_or(true,|id|r.id==*id),
            Request::Papers(a)=>r.project==a.project_id&&a.paper_id.as_ref().map_or(true,|id|r.id==*id)&&(a.origin==catalog::Origin::Any||r.item["origin"]=="zotero_cached"),
            Request::Status(_)=>false,
        }).collect();
        let start=match after {Some(id)=>selected.iter().position(|r|r.id==id).ok_or(Code::InvalidCursor)?+1,None=>0};
        let available=&selected[start..];
        let mut items=Vec::new();
        for record in available.iter().take(request.limit()) {
            let mut trial=items.clone();trial.push(record.item.clone());
            let dto=success(s,request.tool(),trial.clone(),Some("0".repeat(22)));
            if serde_json::to_vec(&dto).map_err(|_|Code::Internal)?.len()>memory::MAX_DTO_BYTES {break}
            items=trial;
        }
        if items.is_empty()&&!available.is_empty() {return Err(Code::LimitExceeded)}
        let count=items.len();let last=available.get(count.wrapping_sub(1)).map(|r|r.id.clone());let more=available.len()>count;
        let next=if more {
            let last=last.ok_or(Code::Internal)?;
            if let Some(c)=self.cursors.iter().find(|c|c.key==key&&c.after==last&&c.binding==s.binding) {Some(c.handle.clone())}
            else {
                if self.cursors.len()>=MAX_CURSORS {return Err(Code::LimitExceeded)}
                let handle=self.seeds.pop_front().ok_or(Code::LimitExceeded)?;
                let grant=self.grant.as_ref().ok_or(Code::AuthRequired)?;
                self.cursors.push(Cursor {handle:handle.clone(),key,after:last,binding:s.binding.clone(),expires:grant.expires.min(now.saturating_add(CURSOR_MS))});Some(handle)
            }
        } else {None};
        Ok(success(s,request.tool(),items,next))
    }
}

fn success(s:&Snapshot,tool:Tool,items:Vec<Value>,cursor:Option<String>)->Value {
    let warnings=match tool {Tool::Projects=>vec!["SNAPSHOT_ONLY"],Tool::Papers=>vec!["SNAPSHOT_ONLY","CACHE_ONLY"],Tool::Status=>vec!["SNAPSHOT_ONLY","PLANNED_UNAVAILABLE"]};
    json!({"ok":true,"schemaVersion":"1.0","snapshotId":s.binding.snapshot,"asOf":s.as_of,"scope":"selected_project_data","items":items,"nextCursor":cursor,"warnings":warnings})
}
fn status_definition()->Value {
    let mut definition=catalog::catalog().remove(0);
    definition["name"]=json!("wb_status");definition["description"]=json!("读取已确认项目的可见论文计数");
    let id_schema=definition["inputSchema"]["properties"]["projectId"].clone();
    definition["inputSchema"]["properties"]=json!({"projectId":id_schema});definition["inputSchema"]["required"]=json!(["projectId"]);
    let output=&mut definition["outputSchema"]["oneOf"][0];
    let item=&mut output["properties"]["items"]["items"];
    item["properties"].as_object_mut().unwrap().remove("name");
    item["properties"]["paperCount"]=json!({"type":"integer","minimum":0});
    item["properties"]["plannedMilestones"]=json!({"const":"unavailable"});
    item["required"]=json!(["id","projectId","provenance","plannedMilestones"]);
    output["properties"]["items"]["minItems"]=json!(1);output["properties"]["items"]["maxItems"]=json!(1);
    output["properties"]["nextCursor"]=json!({"type":"null"});
    output["properties"]["warnings"]=json!({"type":"array","minItems":2,"maxItems":2,"uniqueItems":true,"items":{"enum":["SNAPSHOT_ONLY","PLANNED_UNAVAILABLE"]}});
    definition
}
fn validate(tool:Tool,dto:&Value)->Result<(),()> {
    match tool {
        Tool::Projects=>catalog::validate_output(catalog::Tool::Projects,dto),
        Tool::Papers=>catalog::validate_output(catalog::Tool::Papers,dto),
        Tool::Status=>{
            let items=dto["items"].as_array().ok_or(())?;
            if items.len()!=1||!dto["nextCursor"].is_null()||dto["warnings"]!=json!(["SNAPSHOT_ONLY","PLANNED_UNAVAILABLE"]) {return Err(())}
            let item=&items[0];let keys=item.as_object().ok_or(())?;
            if item["plannedMilestones"]!="unavailable"||keys.keys().any(|k|!["id","projectId","provenance","paperCount","plannedMilestones"].contains(&k.as_str()))||keys.get("paperCount").is_some_and(|v|v.as_u64().is_none()) {return Err(())}
            let mut projected=dto.clone();projected["warnings"]=json!(["SNAPSHOT_ONLY"]);
            projected["items"]=json!([{"id":item["id"],"projectId":item["projectId"],"provenance":item["provenance"],"name":"status"}]);
            catalog::validate_output(catalog::Tool::Projects,&projected)
        }
    }
}

mod scoped;
pub use scoped::McpGate;
