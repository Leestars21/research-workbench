//! Closed synthetic memory view. Production builds cannot construct a grant.
use crate::mcp_readonly::catalog::{Arguments, Origin, Tool};
use serde_json::{json, Value};
use std::collections::VecDeque;

pub const MAX_DTO_BYTES: usize = 12 * 1024;
pub const MAX_FRAME_BYTES: usize = 48 * 1024;
pub const MAX_DIRECTORY_BYTES: usize = 128 * 1024;
const MAX_CURSORS: usize = 64;
const MAX_RECORDS: usize = 500;
const MAX_TOTAL_BYTES: usize = 1024 * 1024;
const MAX_CALLS: usize = 150;
const MAX_RATE: usize = 30;
const CURSOR_TTL_MS: u64 = 300_000;
pub const PROJECT_A: &str = "pr_AAAAAAAAAAAAAAAAAAAAAA";
pub const PROJECT_B: &str = "pr_BBBBBBBBBBBBBBBBBBBBBB";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code { InvalidArgument, AuthRequired, NotAvailable, InvalidCursor, LimitExceeded, RateLimited, Internal }

pub fn failure(code: Code) -> Value {
    let (name, message) = match code {
        Code::InvalidArgument => ("INVALID_ARGUMENT", "请按工具定义修正参数"),
        Code::AuthRequired => ("AUTH_REQUIRED", "需要有效授权"),
        Code::NotAvailable => ("NOT_AVAILABLE", "对象不可用"),
        Code::InvalidCursor => ("INVALID_CURSOR", "请从第一页重新查询"),
        Code::LimitExceeded => ("LIMIT_EXCEEDED", "请求超过限额"),
        Code::RateLimited => ("RATE_LIMITED", "请求过于频繁"),
        Code::Internal => ("INTERNAL", "查询未完成"),
    };
    json!({"ok":false,"schemaVersion":"1.0","error":{
        "code":name,"retryable":code == Code::RateLimited,"message":message
    }})
}

struct Grant { epoch: u64, instance: u64, workspace: &'static str, expires: u64 }
struct Record { id: String, item: Value, bytes: usize }
struct Cursor {
    handle: String, key: Arguments, after: String, epoch: u64, instance: u64,
    workspace: &'static str, snapshot: &'static str, expires: u64,
}

#[derive(Default)]
pub struct Memory {
    grant: Option<Grant>, projects: Vec<Record>, papers: Vec<Record>,
    cursors: Vec<Cursor>, cursor_seeds: VecDeque<String>,
    attempts: usize, recent: VecDeque<u64>, bytes: usize, last_now: u64,
}

impl Memory {
    pub fn is_authorized(&self, now: u64) -> bool {
        self.grant.as_ref().is_some_and(|grant| now >= self.last_now && now < grant.expires)
    }

    pub(crate) fn observe_time(&mut self, now: u64) {
        if now < self.last_now || self.grant.as_ref().is_some_and(|grant| now >= grant.expires) { self.revoke(); }
        self.last_now = now;
    }

    pub fn revoke(&mut self) {
        self.grant = None;
        self.projects.clear(); self.papers.clear(); self.cursors.clear();
        self.cursor_seeds.clear(); self.recent.clear();
    }

    pub(crate) fn epoch(&self) -> Option<u64> { self.grant.as_ref().map(|grant| grant.epoch) }

    // Called before typed argument validation: failed known calls consume frequency budget.
    pub(crate) fn begin_call(&mut self, now: u64) -> Result<(), Code> {
        if !self.is_authorized(now) { return Err(Code::AuthRequired); }
        if self.attempts >= MAX_CALLS { return Err(Code::LimitExceeded); }
        self.attempts += 1;
        while self.recent.front().is_some_and(|time| now.saturating_sub(*time) >= 60_000) {
            self.recent.pop_front();
        }
        if self.recent.len() >= MAX_RATE { return Err(Code::RateLimited); }
        self.recent.push_back(now);
        Ok(())
    }

    pub(crate) fn commit(&mut self, epoch: u64, bytes: usize, now: u64) -> Result<(), Code> {
        if !self.is_authorized(now) || self.epoch() != Some(epoch) { return Err(Code::AuthRequired); }
        if bytes > MAX_FRAME_BYTES || bytes > MAX_TOTAL_BYTES.saturating_sub(self.bytes) {
            return Err(Code::LimitExceeded);
        }
        self.bytes += bytes;
        Ok(())
    }

    fn success(tool: Tool, items: Vec<Value>, cursor: Option<String>) -> Value {
        let warnings = match tool {
            Tool::Projects => vec!["SNAPSHOT_ONLY"],
            Tool::Papers => vec!["SNAPSHOT_ONLY", "CACHE_ONLY"],
        };
        json!({"ok":true,"schemaVersion":"1.0","snapshotId":"sn_SSSSSSSSSSSSSSSSSSSSSS",
            "asOf":"2026-12-30T08:00:00Z","scope":"selected_project_data",
            "items":items,"nextCursor":cursor,"warnings":warnings})
    }

    pub(crate) fn query(&mut self, args: Arguments, now: u64) -> Result<Value, Code> {
        if !self.is_authorized(now) { return Err(Code::AuthRequired); }
        let (tool, project, paper_id, limit, cursor, origin) = match &args {
            Arguments::Projects(a) => (Tool::Projects, a.project_id.as_deref(), None, a.limit, a.cursor.as_deref(), Origin::Any),
            Arguments::Papers(a) => (Tool::Papers, Some(a.project_id.as_str()), a.paper_id.as_deref(), a.limit, a.cursor.as_deref(), a.origin),
        };
        // Scope checks precede filtering/counting/pagination; no global fallback.
        if project.is_some_and(|id| !self.projects.iter().any(|record| record.id == id)) {
            return Err(Code::NotAvailable);
        }
        if let Some(id) = paper_id {
            let index = self.papers.binary_search_by(|record| record.id.as_str().cmp(id))
                .map_err(|_| Code::NotAvailable)?;
            if self.papers[index].item["projectId"].as_str() != project { return Err(Code::NotAvailable); }
        }
        let mut key = args.clone();
        match &mut key { Arguments::Projects(a) => a.cursor = None, Arguments::Papers(a) => a.cursor = None }
        let grant = self.grant.as_ref().ok_or(Code::AuthRequired)?;
        self.cursors.retain(|entry| now < entry.expires);
        let after = if let Some(handle) = cursor {
            let entry = self.cursors.iter().find(|entry| entry.handle == handle).ok_or(Code::InvalidCursor)?;
            if entry.key != key || entry.epoch != grant.epoch || entry.instance != grant.instance
                || entry.workspace != grant.workspace || entry.snapshot != "sn_SSSSSSSSSSSSSSSSSSSSSS" {
                return Err(Code::InvalidCursor);
            }
            Some(entry.after.clone())
        } else { None };
        let records = match tool { Tool::Projects => &self.projects, Tool::Papers => &self.papers };
        if records.len() > MAX_RECORDS { return Err(Code::LimitExceeded); }
        let start = after.as_ref().map_or(0, |id| records.partition_point(|record| record.id <= *id));
        let selected: Vec<&Record> = records[start..].iter().filter(|record| {
            match tool {
                Tool::Projects => project.map_or(true, |id| record.id == id),
                Tool::Papers => record.item["projectId"].as_str() == project
                    && paper_id.map_or(true, |id| record.id == id)
                    && (origin == Origin::Any || record.item["origin"] == "zotero_cached"),
            }
        }).collect();
        // Cached per-record UTF-8 sizes avoid serializing every growing trial page.
        let mut bytes = serde_json::to_vec(&Self::success(tool, vec![], None)).map_err(|_| Code::Internal)?.len() + 20;
        let mut count = 0;
        for record in selected.iter().take(limit) {
            let next = bytes + record.bytes + usize::from(count > 0);
            if next > MAX_DTO_BYTES { break; }
            bytes = next; count += 1;
        }
        if count == 0 && !selected.is_empty() { return Err(Code::LimitExceeded); }
        let items: Vec<Value> = selected[..count].iter().map(|record| record.item.clone()).collect();
        let last = selected.get(count.wrapping_sub(1)).map(|record| record.id.clone());
        let has_more = selected.len() > count;
        // Release record borrows before issuing a cursor in the same memory view.
        drop(selected);
        let next = if has_more { Some(self.next_cursor(key, last.ok_or(Code::Internal)?, now)?) } else { None };
        Ok(Self::success(tool, items, next))
    }

    fn next_cursor(&mut self, key: Arguments, after: String, now: u64) -> Result<String, Code> {
        let grant = self.grant.as_ref().ok_or(Code::AuthRequired)?;
        if let Some(entry) = self.cursors.iter().find(|entry| entry.key == key && entry.after == after
            && entry.epoch == grant.epoch && entry.instance == grant.instance && now < entry.expires) {
            return Ok(entry.handle.clone());
        }
        if self.cursors.len() >= MAX_CURSORS { return Err(Code::LimitExceeded); }
        // Seeds are supplied only by the cfg(test) fixture. Not a production random capability issuer.
        let handle = self.cursor_seeds.pop_front().ok_or(Code::LimitExceeded)?;
        self.cursors.push(Cursor { handle: handle.clone(), key, after, epoch: grant.epoch,
            instance: grant.instance, workspace: grant.workspace, snapshot: "sn_SSSSSSSSSSSSSSSSSSSSSS",
            expires: grant.expires.min(now.saturating_add(CURSOR_TTL_MS)) });
        Ok(handle)
    }

    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        fn record(item: Value) -> Record {
            let id = item["id"].as_str().unwrap().to_owned();
            let bytes = serde_json::to_vec(&item).unwrap().len();
            Record { id, item, bytes }
        }
        fn provenance(source: &str, id: &str) -> Value {
            json!({"source":source,"sourceId":id,"version":null,"updatedAt":null,
                "verification":"not_applicable","location":null,"truncated":false})
        }
        let projects = vec![record(json!({"id":PROJECT_A,"projectId":PROJECT_A,"name":"合成项目甲",
            "provenance":provenance("project",PROJECT_A)}))];
        let papers = (0..43).map(|i| {
            let id = format!("pa_{i:022}");
            record(json!({"id":id,"projectId":PROJECT_A,"title":format!("合成论文{i:02}"),
                "origin":"zotero_cached","cachedAt":"2026-12-29T09:00:00Z",
                "provenance":provenance("workbench_cache",&id)}))
        }).collect();
        Self { grant:Some(Grant { epoch:1,instance:7,workspace:"synthetic-a",expires:900_000 }),
            projects, papers, cursor_seeds:(0..MAX_CURSORS).map(|i|format!("{i:022}")).collect(),
            ..Self::default() }
    }
}
