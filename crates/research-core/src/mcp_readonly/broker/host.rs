//! One Workbench-owned endpoint. No IPC command can submit a pick, PID or decision.
use super::*;
use std::sync::{Mutex, Weak, mpsc::{self, SyncSender}};
use std::time::Instant;

// Each issue creates a fresh in-memory identity. It never crosses the webview boundary.
struct Lease {
    core: Weak<Core>,
    invalid: Arc<AtomicBool>,
    started: Instant,
    generation: u64,
}
impl Lease {
    fn live(&self, core: &Arc<Core>) -> bool {
        !self.invalid.load(Ordering::SeqCst) && self.started.elapsed() < Duration::from_secs(60)
            && self.core.ptr_eq(&Arc::downgrade(core))
    }
    fn revoke(&self) { self.invalid.store(true, Ordering::SeqCst); }
}
struct Slot { lease: Arc<Lease>, question: Option<NativeQuestion> }
#[derive(Default)]
struct State { generation: u64, current: Option<Slot> }
#[derive(Default)]
pub struct McpGate(Mutex<State>);

pub(super) struct Consent(Arc<Lease>, Arc<()>);
impl Consent {
    pub(super) fn matches(&self, owner: &Owner<'_>, key: &Arc<()>) -> bool {
        Arc::ptr_eq(&self.1,key) && Arc::ptr_eq(&self.0.invalid,&owner.invalid)
            && std::ptr::eq(self.0.core.as_ptr(), owner.core)
            && self.0.generation == owner.identity.generation
            && self.0.started.elapsed() < Duration::from_secs(30)
            && !owner.invalid.load(Ordering::SeqCst)
    }
}

// No serde traits. Only a native callback holding this exact object can consume it.
pub struct NativeQuestion {
    key: Arc<()>,
    message: String,
    lease: Arc<Lease>,
    reply: Option<SyncSender<Consent>>,
}
impl NativeQuestion {
    pub fn message(&self) -> &str { &self.message }
    pub fn allow_once(mut self, current: &Arc<Core>) {
        if !self.lease.live(current) || self.lease.started.elapsed() >= Duration::from_secs(30) { return; }
        if let Some(tx) = self.reply.take() {
            if tx.try_send(Consent(self.lease.clone(),self.key.clone())).is_err() { self.lease.revoke(); }
        }
    }
}
impl Drop for NativeQuestion {
    fn drop(&mut self) { if self.reply.is_some() { self.lease.revoke(); } }
}
impl McpGate {
    pub fn revoke(&self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = state.current.take() { slot.lease.revoke(); }
    }
    pub fn take_review(&self, current: &Arc<Core>) -> Option<NativeQuestion> {
        let mut state = self.0.lock().ok()?;
        let slot = state.current.as_mut()?;
        if !slot.lease.live(current) || slot.lease.started.elapsed() >= Duration::from_secs(30) {
            if slot.question.is_some() { slot.lease.revoke(); slot.question = None; }
            return None;
        }
        slot.question.take()
    }
    fn reserve(&self, core: &Arc<Core>) -> Checked<Arc<Lease>> {
        let mut state = self.0.lock().map_err(|_|Denied)?;
        if let Some(slot) = state.current.as_ref() {
            require(!slot.lease.live(core))?;
            slot.lease.revoke();
        }
        state.generation = state.generation.checked_add(1).ok_or(Denied)?;
        let lease = Arc::new(Lease {core:Arc::downgrade(core),invalid:Arc::new(AtomicBool::new(false)),
            started:Instant::now(),generation:state.generation});
        state.current = Some(Slot {lease:lease.clone(),question:None});
        Ok(lease)
    }
    fn enqueue(&self, core: &Arc<Core>, lease: &Arc<Lease>, review: &native::Review<'_>, pid:u32)
        -> Checked<mpsc::Receiver<Consent>> {
        let (key,selection) = review.challenge();
        let message = preview(selection,pid);
        let (tx,rx) = mpsc::sync_channel(1);
        {
            let mut state = self.0.lock().map_err(|_|Denied)?;
            let slot = state.current.as_mut().ok_or(Denied)?;
            require(Arc::ptr_eq(&slot.lease,lease) && lease.live(core) && slot.question.is_none()
                && lease.started.elapsed() < Duration::from_secs(30))?;
            slot.question = Some(NativeQuestion {key,message,lease:lease.clone(),reply:Some(tx)});
        }
        Ok(rx)
    }
    fn retire(&self, lease: &Arc<Lease>) {
        lease.revoke();
        // An expired request must release its unclaimed labels without touching its successor.
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.current.as_ref().is_some_and(|slot| Arc::ptr_eq(&slot.lease,lease)) {
            state.current = None;
        }
    }
    fn ask(&self, core: &Arc<Core>, lease: &Arc<Lease>, review: &native::Review<'_>, pid:u32) -> Checked<Consent> {
        let rx = self.enqueue(core,lease,review,pid)?;
        // No lock is held across the native prompt. Revocation also works after it opens.
        while lease.live(core) && lease.started.elapsed() < Duration::from_secs(30) {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(c) if Arc::ptr_eq(&c.0,lease) && lease.live(core) => return Ok(c),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => break,
            }
        }
        self.retire(lease);
        Err(Denied)
    }
}
impl Drop for McpGate { fn drop(&mut self) { self.revoke(); } }

// Native local selection only. Each title requires its own opt-in. No list-all branch.
struct Pick {
    project: String,
    name: bool,
    papers: Vec<(String,bool)>,
    status: bool,
    triage: bool,
}
fn select(core: &Core, identity: Identity, pick: Pick, mut fresh: impl FnMut() -> Checked<String>) -> Checked<Selection> {
    require(reading::valid_id(&pick.project) && pick.papers.len() <= 5
        && (!pick.triage || !pick.papers.is_empty()))?;
    let mut ids = HashSet::new();
    for (id,_) in &pick.papers { require(reading::valid_id(id) && ids.insert(id.as_str()))?; }
    let mut db = open_reader(core)?;
    let tx = db.transaction()?;
    let (updated_at,name): (String,Option<String>) = tx.query_row(include_str!("project_pick.sql"),
        params![pick.project,pick.name], |r| Ok((r.get(0)?,r.get(1)?)))?;
    require(name.is_some() == pick.name)?;
    let project = Project { id:pick.project.clone(),alias:format!("pr_{}",fresh()?),name,updated_at,
        epoch:local_lifecycle::epoch(&tx,"project",&pick.project).map_err(|_|Denied)? };
    let mut papers = Vec::new();
    for (id, disclose) in pick.papers {
        let epoch = local_lifecycle::epoch(&tx,"paper",&id).map_err(|_|Denied)?;
        let alias = format!("pa_{}",fresh()?);
        let paper = tx.query_row(include_str!("selection.sql"),params![project.id,id,disclose,pick.triage],
            |r| Ok(Paper {project:project.id.clone(),id:id.clone(),alias,epoch,revision:r.get(0)?,
                source:r.get(1)?,library:r.get(2)?,scope:r.get(3)?,item:r.get(4)?,
                source_version:r.get(5)?,origin_revision:r.get(6)?,title:r.get(7)?,triage:r.get(8)?}))?;
        require(paper.title.is_some() == disclose)?;
        papers.push(paper);
    }
    let selection = Selection {identity,snapshot:format!("sn_{}",fresh()?),as_of:crate::now(),
        issued:0,expires:60_000,projects:vec![project],status_read:pick.status,paper_read:!papers.is_empty(),
        triage_read:pick.triage,papers,cursors:(0..MAX_CURSORS).map(|_|fresh()).collect::<Checked<_>>()?};
    selection.validate()?;
    // A failed join, invalid label or stale record never reaches the dialog.
    project_snapshot(&tx,&selection)?;
    tx.rollback()?;
    Ok(selection)
}
fn preview(s: &Selection, pid: u32) -> String {
    fn label(value: Option<&str>) -> String {
        value.map(|v| format!("「{v}」")).unwrap_or_else(|| "不共享".into())
    }
    let p = &s.projects[0];
    let mut message = format!("本机受管客户端（进程 {pid}）请求只读访问。\n工作区 {}\n项目 {}\n共享项目名：{}\n项目状态：{}",
        s.identity.workspace, p.alias, label(p.name.as_deref()),
        match (s.status_read, s.paper_read) {
            (true, true) => "可查询所选论文数量",
            (true, false) => "可查询项目状态，不含论文数量",
            (false, _) => "不共享",
        });
    for (index,paper) in s.papers.iter().enumerate() {
        message.push_str(&format!("\n论文 {}（{}）\n题名：{}\n阅读状态：{}",index+1,paper.alias,
            label(paper.title.as_deref()),paper.triage.as_deref().unwrap_or("不共享")));
    }
    message.push_str(&format!("\n会话可重复读取以上范围、临时编号和快照时间（{}），不含正文。自请求发起 30 秒内确认，最长访问 60 秒。关闭即拒绝，可在工具菜单撤销。",s.as_of));
    message
}

#[cfg(windows)]
#[path="peer_windows.rs"]
mod peer_windows;

#[cfg(test)]
#[path="host_tests.rs"]
mod tests;
