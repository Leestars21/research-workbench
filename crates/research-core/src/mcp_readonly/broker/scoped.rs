//! The only source of data is an existing Core chosen by the native host.
//! A review owns its exact selection. It cannot be decoded from a client frame.
use super::{Binding, Broker, Grant, Record, Snapshot, MAX_CURSORS, MAX_RECORDS};
use super::super::{catalog, protocol::{Outcome, Session}};
use crate::{Core, local_lifecycle, local_library, local_capture, reading, workspaces};
use std::sync::Arc;
#[path = "host.rs"]
mod host;
pub use host::McpGate;
use rusqlite::{params, Connection, OpenFlags, Params};
use serde_json::json;
use std::{collections::{HashSet, VecDeque}, sync::atomic::{AtomicBool, Ordering}, time::Duration};

const PROJECT: &str = include_str!("project.sql");
const PAPER: &str = include_str!("paper.sql");
const MAX_MS: u64 = 900_000;

#[derive(Debug, PartialEq, Eq)]
struct Denied;
type Checked<T> = Result<T, Denied>;
impl From<rusqlite::Error> for Denied {
    fn from(_: rusqlite::Error) -> Self { Denied }
}
fn require(ok: bool) -> Checked<()> { if ok { Ok(()) } else { Err(Denied) } }

// The host owns the monotonic clock and invalidates this particular identity on
// switch, restore, lock, disconnect, lost watcher, revision change or shutdown.
#[derive(Clone, PartialEq, Eq)]
struct Identity {
    workspace: String,
    client: String,
    instance: u64,
    generation: u64,
    revision: u64,
}
struct Owner<'a> {
    core: &'a Core,
    identity: Identity,
    invalid: Arc<AtomicBool>,
    consumed: AtomicBool,
}
impl Owner<'_> {
    fn invalidate(&self) { self.invalid.store(true, Ordering::SeqCst); }
}
struct Project {
    name: Option<String>,
    id: String,
    alias: String,
    updated_at: String,
    epoch: String,
}
struct Paper {
    title: Option<String>,
    project: String,
    id: String,
    alias: String,
    epoch: String,
    revision: i64,
    source: String,
    library: String,
    scope: String,
    item: String,
    source_version: i64,
    origin_revision: i64,
    triage: Option<String>,
}
struct Selection {
    identity: Identity,
    snapshot: String,
    as_of: String,
    issued: u64,
    expires: u64,
    projects: Vec<Project>,
    papers: Vec<Paper>,
    status_read: bool,
    paper_read: bool,
    triage_read: bool,
    cursors: VecDeque<String>,
}
impl Selection {
    fn validate(&self) -> Checked<()> {
        let id = &self.identity;
        require(workspaces::valid_workspace_id(&id.workspace) && !id.client.is_empty()
            && id.client.len() <= 128 && id.instance != 0 && id.generation != 0 && id.revision != 0)?;
        require(self.expires > self.issued && self.expires - self.issued <= MAX_MS
            && catalog::valid_id(&self.snapshot, "sn") && catalog::valid_timestamp(&self.as_of))?;
        require(!self.projects.is_empty() && self.projects.len() + self.papers.len() <= MAX_RECORDS
            && self.paper_read == !self.papers.is_empty() && (!self.triage_read || self.paper_read))?;
        let mut projects = HashSet::new();
        let mut edges = HashSet::new();
        let mut aliases = HashSet::new();
        for p in &self.projects {
            require(reading::valid_id(&p.id) && projects.insert(p.id.as_str())
                && catalog::valid_timestamp(&p.updated_at) && catalog::valid_id(&p.alias, "pr")
                && aliases.insert(p.alias.as_str()) && p.alias != p.id)?;
        }
        for p in &self.papers {
            require(projects.contains(p.project.as_str()) && reading::valid_id(&p.id)
                && edges.insert((p.project.as_str(), p.id.as_str())) && aliases.insert(p.alias.as_str())
                && catalog::valid_id(&p.alias, "pa") && p.alias != p.id && p.revision > 0
                && p.source_version >= 0 && p.origin_revision > 0 && self.triage_read == p.triage.is_some())?;
            for field in [&p.library, &p.source, &p.scope, &p.item] {
                require(!field.trim().is_empty() && field.len() <= 256 && !field.chars().any(char::is_control))?;
            }
        }
        // Aliases and cursors belong to a single host instance.
        require(self.cursors.len() == MAX_CURSORS && self.cursors.iter().all(|c|
            c.len() == 22 && catalog::valid_id(&format!("cu_{c}"), "cu") && aliases.insert(c.as_str())))
    }
}

// Only a receipt carrying this review's private in-process identity may consume it.
mod native {
    use super::*;
    // The same Core connection exposes both its own changes and commits from other handles.
    pub(super) fn stamp(owner: &Owner<'_>) -> Checked<(u64,i64)> {
        core_stamp(owner.core)
    }
    pub(super) fn core_stamp(core: &Core) -> Checked<(u64,i64)> {
        let db = core.db.try_lock().map_err(|_| Denied)?;
        require(db.is_autocommit())?;
        Ok((db.total_changes(),source_version(&db)?))
    }
    pub(super) struct Review<'a> {
        owner: &'a Owner<'a>, scope: Selection, stamp: (u64,i64),
        key: Arc<()>,
    }
    impl<'a> Review<'a> {
        pub(super) fn prepare(owner: &'a Owner<'a>, scope: Selection) -> Checked<Self> {
            scope.validate()?;
            require(owner_valid(owner,&scope.identity) && !owner.consumed.load(Ordering::SeqCst))?;
            Ok(Self {owner,scope,stamp:stamp(owner)?,key:Arc::new(())})
        }
        pub(super) fn challenge(&self) -> (Arc<()>, &Selection) {
            (self.key.clone(),&self.scope)
        }
        // The backend consumes the exact reviewed selection. No callback may substitute it.
        pub(super) fn finish(self, receipt: super::host::Consent) -> Checked<Confirmed<'a>> {
            require(receipt.matches(self.owner,&self.key) && !self.owner.consumed.swap(true,Ordering::SeqCst))?;
            require(owner_valid(self.owner,&self.scope.identity) && stamp(self.owner)? == self.stamp)?;
            Ok(Confirmed(self))
        }
        #[cfg(test)]
        pub(super) fn decide(self, accepted: bool) -> Checked<Confirmed<'a>> {
            require(!self.owner.consumed.swap(true,Ordering::SeqCst))?;
            if !accepted || !owner_valid(self.owner,&self.scope.identity) || stamp(self.owner)? != self.stamp {
                self.owner.invalidate();
                return Err(Denied);
            }
            Ok(Confirmed(self))
        }
    }
    pub(super) struct Confirmed<'a>(Review<'a>);
    impl<'a> Confirmed<'a> {
        pub(super) fn consume(self) -> (&'a Owner<'a>, Selection, (u64,i64)) {
            (self.0.owner,self.0.scope,self.0.stamp)
        }
    }
    #[cfg(test)]
    pub(super) fn synthetic<'a>(owner: &'a Owner<'a>, scope: Selection, accepted: bool)
        -> Checked<Confirmed<'a>> {
        Review::prepare(owner,scope)?.decide(accepted)
    }
}

fn exact<T: rusqlite::types::FromSql>(db: &Connection, sql: &str, args: impl Params) -> Checked<T> {
    let mut statement = db.prepare(sql)?;
    require(statement.readonly() && statement.column_count() == 1)?;
    let mut rows = statement.query(args)?;
    let value = rows.next()?.ok_or(Denied)?.get(0)?;
    require(rows.next()?.is_none())?;
    Ok(value)
}
fn check_epoch(db: &Connection, kind: &str, id: &str, expected: &str) -> Checked<()> {
    require(!local_lifecycle::deleted(db, kind, id).map_err(|_| Denied)?
        && local_lifecycle::epoch(db, kind, id).map_err(|_| Denied)? == expected)
}
fn source_version(db: &Connection) -> Checked<i64> {
    Ok(db.query_row("PRAGMA main.data_version", [], |row| row.get(0))?)
}
fn provenance(kind: &str, alias: &str) -> serde_json::Value {
    json!({"source":kind,"sourceId":alias,"version":null,"updatedAt":null,
        "verification":"not_applicable","location":null,"truncated":false})
}

fn projected_label(db: &Connection, actual: String, selected: Option<&str>, placeholder: String) -> Checked<String> {
    match selected {
        None => { require(actual.is_empty())?; Ok(placeholder) }
        Some(value) => exact(db, include_str!("label.sql"), params![actual, value, true]),
    }
}

fn project_snapshot(db: &Connection, scope: &Selection) -> Checked<Snapshot> {
    let mut projects = Vec::new();
    let mut papers = Vec::new();
    for (i, p) in scope.projects.iter().enumerate() {
        check_epoch(db, "project", &p.id, &p.epoch)?;
        let actual = exact(db, PROJECT, params![p.id, p.updated_at, p.name.is_some()])?;
        let name = projected_label(db, actual, p.name.as_deref(), format!("项目 {}",i+1))?;
        let item = json!({"id":p.alias,"projectId":p.alias,"name":name,
            "provenance":provenance("project", &p.alias)});
        projects.push(Record { id:p.alias.clone(), project:p.alias.clone(), item });
    }
    for (i, p) in scope.papers.iter().enumerate() {
        let project = scope.projects.iter().find(|j| j.id == p.project).ok_or(Denied)?;
        check_epoch(db, "paper", &p.id, &p.epoch)?;
        let fields: String = exact(db, PAPER, params![p.project,p.id,p.revision,p.source,
            p.library,p.scope,p.item,p.source_version,p.origin_revision,scope.triage_read,p.title.is_some()])?;
        let (triage,actual): (String,String) = serde_json::from_str(&fields).map_err(|_| Denied)?;
        require(triage == p.triage.as_deref().unwrap_or("withheld"))?;
        let title = projected_label(db, actual, p.title.as_deref(), format!("论文 {}",i+1))?;
        let mut item = json!({"id":p.alias,"projectId":project.alias,"title":title,
            "origin":"other","cachedAt":null,"provenance":provenance("workbench_cache",&p.alias)});
        if scope.triage_read { item["triage"] = json!(triage); }
        papers.push(Record { id:p.alias.clone(), project:project.alias.clone(), item });
    }
    projects.sort_by(|a,b| a.id.cmp(&b.id));
    papers.sort_by(|a,b| a.id.cmp(&b.id));
    let id = &scope.identity;
    let binding = Binding { workspace:id.workspace.clone(), client:id.client.clone(), instance:id.instance,
        generation:id.generation, snapshot:scope.snapshot.clone() };
    Ok(Snapshot { binding, as_of:scope.as_of.clone(), projects, papers,
        status:scope.status_read, paper_access:scope.paper_read })
}

fn owner_valid(owner: &Owner<'_>, id: &Identity) -> bool {
    !owner.invalid.load(Ordering::SeqCst) && owner.identity == *id
        && crate::workspace_id(&owner.core.root) == id.workspace
}

// Keep the read connection alive. SQLite data_version is meaningful only when
// compared on the same connection across separate read transactions.
struct BoundSession<'a> {
    owner: &'a Owner<'a>,
    identity: Identity,
    reader: Connection,
    version: i64,
    session: Session,
    last: u64,
    expires: u64,
    stopped: bool,
}
impl<'a> BoundSession<'a> {
    fn open(proof: native::Confirmed<'a>, now: u64) -> Checked<Self> {
        let (owner, scope, stamp) = proof.consume();
        scope.validate()?;
        require(scope.issued <= now && now < scope.expires && owner_valid(owner, &scope.identity))?;
        require(native::stamp(owner)? == stamp)?;
        let mut reader = open_reader(owner.core)?;
        let version = source_version(&reader)?;
        let tx = reader.transaction()?;
        let snapshot = project_snapshot(&tx, &scope)?;
        tx.rollback()?;
        require(source_version(&reader)? == version && native::stamp(owner)? == stamp
            && owner_valid(owner, &scope.identity))?;
        let grant = Grant { binding:snapshot.binding.clone(), expires:scope.expires };
        let broker = Broker { snapshot:Some(snapshot), grant:Some(grant), seeds:scope.cursors,
            last_now:now, ..Broker::default() };
        Ok(Self { owner, identity:scope.identity, reader, version, session:Session::with_broker(broker),
            last:now, expires:scope.expires, stopped:false })
    }
}
fn open_reader(core: &Core) -> Checked<Connection> {
        let path = core.paths.database();
        require(path.is_absolute() && path.is_file() && !path.is_symlink())?;
        {
            let current = core.db.try_lock().map_err(|_| Denied)?;
            let current_path = std::path::Path::new(current.path().ok_or(Denied)?);
            require(current_path.canonicalize().map_err(|_| Denied)? == path.canonicalize().map_err(|_| Denied)?)?;
        }
        let reader = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        reader.busy_timeout(Duration::ZERO)?;
        reader.pragma_update(None, "trusted_schema", false)?;
        reader.pragma_update(None, "query_only", true)?;
        require(reader.is_readonly(rusqlite::DatabaseName::Main)? && reader.is_autocommit())?;
        require(reader.query_row("PRAGMA query_only", [], |r| r.get::<_,i64>(0))? == 1
            && reader.query_row("PRAGMA trusted_schema", [], |r| r.get::<_,i64>(0))? == 0)?;
        let schema: i64 = reader.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
        require(schema == 8 && schema == crate::SCHEMA_VERSION
            && local_library::schema_complete(&reader).map_err(|_| Denied)?
            && local_capture::schema_complete(&reader).map_err(|_| Denied)?)?;
        Ok(reader)
}
impl BoundSession<'_> {
    fn revoke(&mut self) {
        self.stopped = true;
        self.session.eof();
        self.owner.invalidate();
    }
    fn valid(&mut self, current: &Owner<'_>, now: u64) -> bool {
        if self.stopped || now < self.last || now >= self.expires
            || !std::ptr::eq(self.owner, current) || !owner_valid(current, &self.identity)
            || source_version(&self.reader) != Ok(self.version) {
            self.revoke();
            return false;
        }
        self.last = now;
        true
    }
    fn receive(&mut self, current: &Owner<'_>, line: &[u8], now: u64) -> Outcome {
        if !self.valid(current, now) { return Outcome::Closed; }
        let outcome = self.session.receive(line, now);
        if matches!(outcome, Outcome::Closed | Outcome::Backpressure) { self.revoke(); }
        outcome
    }
    fn take(&mut self, current: &Owner<'_>, ticket: u64, clock: impl Fn() -> u64) -> Option<Vec<u8>> {
        let now = clock();
        if !self.valid(current, now) { return None; }
        let frame = self.session.take(ticket, now)?;
        self.valid(current, clock()).then_some(frame)
    }
}
impl Drop for BoundSession<'_> {
    fn drop(&mut self) { self.revoke(); }
}

#[cfg(test)]
#[path = "scoped_tests.rs"]
mod tests;
