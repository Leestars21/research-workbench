//! Direct, host-owned child only. No PID attachment, network transport or listener.
//! No verified launcher is installed. The gate stays shut before any data access.
use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use std::{io::{BufRead, BufReader, Write}, os::windows::io::AsRawHandle,
    process::{Child,ChildStdin,ChildStdout}};
use windows_sys::Win32::{Foundation::FILETIME,System::Threading::{GetProcessId,GetProcessTimes}};
use crate::mcp_readonly::framing::BoundedLines;

#[link(name="bcrypt")]
extern "system" {
    fn BCryptGenRandom(provider: *mut std::ffi::c_void, buffer: *mut u8, count: u32, flags: u32) -> i32;
}
fn fresh() -> Checked<String> {
    let mut bytes = [0u8;16];
    // Windows system-preferred RNG. No caller-selected provider or fallback.
    let result = unsafe { BCryptGenRandom(std::ptr::null_mut(),bytes.as_mut_ptr(),16,2) };
    require(result == 0)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[derive(PartialEq, Eq)]
struct ProcessKey { host: u32, pid: u32, created: u64 }
fn process_key(child: &mut Child) -> Checked<ProcessKey> {
    require(child.try_wait().map_err(|_|Denied)?.is_none())?;
    // The Child owns this live handle for the entire operation; never reopen a numeric PID.
    let handle = child.as_raw_handle();
    let pid = unsafe { GetProcessId(handle) };
    require(pid!=0 && pid==child.id() && pid!=std::process::id())?;
    let mut created = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = unsafe { GetProcessTimes(handle,&mut created,&mut exit,&mut kernel,&mut user) };
    let created = (u64::from(created.dwHighDateTime)<<32) | u64::from(created.dwLowDateTime);
    require(ok!=0 && created!=0)?;
    Ok(ProcessKey {host:std::process::id(),pid,created})
}
struct Peer {
    process: Child,
    key: ProcessKey,
    input: BufReader<ChildStdout>,
    output: ChildStdin,
}
impl Peer {
    fn pin(child: &mut Child) -> Checked<ProcessKey> {
        require(child.stdin.is_some() && child.stdout.is_some())?;
        process_key(child)
    }
    fn check(&mut self) -> Checked<()> {
        require(process_key(&mut self.process)? == self.key)
    }
}

// Only the trusted native launcher could create this value. A live handle alone
// does not prove the executable's provenance or exclusive endpoint ownership.
// Do not replace this with a CLI flag, clientInfo, path match or a frontend boolean.
fn verified_direct_child(_child: &Child, _key: &ProcessKey) -> Checked<()> {
    Err(Denied)
}

struct EndLease(Arc<Lease>);
impl Drop for EndLease { fn drop(&mut self) { self.0.revoke(); } }

// Private integration point on a dedicated native worker. No caller is installed.
// The caller retains ownership of its child and is responsible for process teardown.
fn run_owned(gate: &McpGate, core: &Arc<Core>, child: &mut Option<Child>, pick: Pick) -> Checked<()> {
    let candidate = child.as_mut().ok_or(Denied)?;
    let key = Peer::pin(candidate)?;
    verified_direct_child(candidate,&key)?;
    let mut process = child.take().ok_or(Denied)?;
    let input = BufReader::with_capacity(4096,process.stdout.take().ok_or(Denied)?);
    let output = process.stdin.take().ok_or(Denied)?;
    let mut peer = Peer {process,key,input,output};
    let result = run_verified(gate,core,&mut peer,pick);
    *child = Some(peer.process);
    result
}
fn run_verified(gate: &McpGate, core: &Arc<Core>, peer: &mut Peer, pick: Pick) -> Checked<()> {
    peer.check()?;
    let lease = gate.reserve(core)?;
    let _end = EndLease(lease.clone());
    let elapsed = || lease.started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let stamp = native::core_stamp(core)?;
    let identity = Identity {workspace:crate::workspace_id(&core.root),
        client:format!("owned-{}-{}",peer.key.host,peer.key.pid),instance:peer.key.created,
        generation:lease.generation, revision:u64::try_from(stamp.1).map_err(|_|Denied)?};
    let owner = Owner {core:core.as_ref(),identity:identity.clone(),invalid:lease.invalid.clone(),
        consumed:AtomicBool::new(false)};
    let selection = select(core,identity,pick,fresh)?;
    let review = native::Review::prepare(&owner,selection)?;
    require(stamp == native::stamp(&owner)?)?;
    peer.check()?;
    let receipt = gate.ask(core,&lease,&review,peer.key.pid)?;
    peer.check()?;
    let mut session = BoundSession::open(review.finish(receipt)?,elapsed())?;
    let mut lines = BoundedLines::new();
    while lease.live(core) {
        peer.check()?;
        let chunk = peer.input.fill_buf().map_err(|_|Denied)?;
        if chunk.is_empty() { lines.eof(); return Ok(()); }
        let (n,frame) = lines.feed(chunk).map_err(|_|Denied)?;
        require(n>0)?;
        peer.input.consume(n);
        let Some(frame) = frame else {continue};
        peer.check()?;
        match session.receive(&owner,&frame,elapsed()) {
            Outcome::Ready(ticket) => {
                let bytes = session.take(&owner,ticket,elapsed).ok_or(Denied)?;
                peer.check()?;
                require(lease.live(core) && session.valid(&owner,elapsed()))?;
                peer.output.write_all(&bytes).map_err(|_|Denied)?;
                peer.output.flush().map_err(|_|Denied)?;
            }
            Outcome::Silent => (),
            Outcome::Closed | Outcome::Backpressure => return Err(Denied),
        }
    }
    Err(Denied)
}
