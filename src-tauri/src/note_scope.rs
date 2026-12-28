use research_core::Core;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use tauri::Url;

#[derive(Clone)]
pub(crate) struct BoundCore {
    pub core: Arc<Core>,
    pub descriptor: Value,
    pub active: Arc<AtomicUsize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NoteTarget {
    workspace_id: String,
    source: String,
    note_id: String,
    paper_id: String,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn target(label: &str, url: &Url, main_url: &Url) -> Result<NoteTarget, String> {
    let suffix = label
        .strip_prefix("note-reader-")
        .ok_or("这不是独立笔记窗口。")?;
    if suffix.len() != 24
        || !suffix
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("笔记窗口标识无效，请从主窗口重新打开。".into());
    }
    if url.scheme() != main_url.scheme()
        || url.host_str() != main_url.host_str()
        || url.port_or_known_default() != main_url.port_or_known_default()
        || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.path(), "/index.html" | "/")
    {
        return Err("笔记窗口来源未确认，已阻止访问工作区。".into());
    }
    let mut fields = HashMap::new();
    for (key, value) in url.query_pairs() {
        if matches!(
            key.as_ref(),
            "view" | "workspaceId" | "source" | "noteId" | "noteKey" | "paperId"
        ) && fields
            .insert(key.into_owned(), value.into_owned())
            .is_some()
        {
            return Err("笔记窗口包含重复的身份参数。".into());
        }
    }
    let field = |name: &str| fields.get(name).map(String::as_str).unwrap_or("");
    let workspace_id = field("workspaceId");
    let source = field("source");
    let note_id = field(if source == "workbench" {
        "noteId"
    } else {
        "noteKey"
    });
    let paper_id = field("paperId");
    if field("view") != "note-reader"
        || !valid_id(workspace_id)
        || !valid_id(note_id)
        || !matches!(source, "workbench" | "zotero")
        || source == "zotero" && !valid_id(paper_id)
        || source == "workbench" && !paper_id.is_empty() && !valid_id(paper_id)
    {
        return Err("笔记或工作区身份不完整，请从主窗口重新打开。".into());
    }
    Ok(NoteTarget {
        workspace_id: workspace_id.into(),
        source: source.into(),
        note_id: note_id.into(),
        paper_id: paper_id.into(),
    })
}

impl NoteTarget {
    fn allows(&self, op: &str, args: &Value) -> bool {
        let field = |name: &str| args[name].as_str().unwrap_or("");
        match op {
            "notes.get" | "notes.save" | "notes.delete" => {
                self.source == "workbench" && field("id") == self.note_id
            }
            "reading.get" | "reading.note.update" => {
                self.source == "workbench" && valid_id(field("sessionId"))
            }
            "local.trash.list" => self.source == "workbench" && field("kind") == "note",
            "local.trash.restore" => self.source == "workbench" && valid_id(field("trashId")),
            "paper.detail" => self.source == "zotero" && field("paperId") == self.paper_id,
            "library.note.images" => {
                self.source == "zotero"
                    && field("paperId") == self.paper_id
                    && field("noteKey") == self.note_id
            }
            _ => false,
        }
    }

    fn verify_related_call(
        &self,
        op: &str,
        args: &Value,
        mut read: impl FnMut(&str, Value) -> Result<Value, String>,
    ) -> Result<(), String> {
        if matches!(op, "reading.get" | "reading.note.update") {
            let note = read("notes.get", json!({"id":self.note_id}))?;
            let session_id = note["managedSessionId"]
                .as_str()
                .or_else(|| note["note"]["sessionId"].as_str());
            if session_id.is_none() || session_id != args["sessionId"].as_str() {
                return Err("这条笔记与请求会话不匹配，已保留当前内容。".into());
            }
        }
        if op == "local.trash.restore" {
            let trash = read("local.trash.list", json!({"kind":"note"}))?;
            let matches = trash["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|record| {
                    record["id"] == args["trashId"]
                        && record["objectId"] == self.note_id
                        && record["kind"] == "note"
                });
            if !matches {
                return Err("回收站记录不属于当前笔记，未恢复其他内容。".into());
            }
        }
        Ok(())
    }

    fn selected_note_detail(&self, detail: &Value) -> Value {
        let mut paper = serde_json::Map::new();
        for field in [
            "id",
            "key",
            "title",
            "itemType",
            "doi",
            "url",
            "authors",
            "year",
            "date",
            "venue",
            "libraryIdentity",
        ] {
            if let Some(value) = detail["paper"].get(field) {
                paper.insert(field.into(), value.clone());
            }
        }
        let note = detail["zoteroNotes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|note| note["key"] == self.note_id);
        let mut projected =
            json!({"paper":paper,"zoteroNotes":note.into_iter().cloned().collect::<Vec<_>>()});
        for field in ["source", "warning", "truncated", "cachedAt"] {
            if let Some(value) = detail.get(field) {
                projected[field] = value.clone();
            }
        }
        projected
    }
}

#[derive(Clone)]
pub(crate) struct NoteBinding {
    pub scope: BoundCore,
    target: NoteTarget,
}

impl NoteBinding {
    pub fn call(&self, op: &str, args: Value) -> Result<Value, String> {
        self.target
            .verify_related_call(op, &args, |op, args| self.scope.core.call(op, args))?;
        let mut result = self.scope.core.call(op, args)?;
        if op == "paper.detail" && self.target.source == "zotero" {
            return Ok(self.target.selected_note_detail(&result));
        }
        if op == "local.trash.list" {
            if let Some(items) = result["items"].as_array_mut() {
                items.retain(|record| record["objectId"] == self.target.note_id);
            }
        }
        Ok(result)
    }
}

#[derive(Default)]
pub(crate) struct NoteReaders {
    windows: HashMap<String, NoteBinding>,
    closing: Vec<BoundCore>,
}

impl NoteReaders {
    pub fn has_open_windows(&self) -> bool { !self.windows.is_empty() }

    pub fn bind_open(
        &mut self,
        label: &str,
        url: &Url,
        main_url: &Url,
        expected: &str,
        current: BoundCore,
    ) -> Result<bool, String> {
        let selected = target(label, url, main_url)?;
        if selected.workspace_id != expected
            || current.descriptor["id"].as_str() != Some(expected)
        {
            return Err("主窗口已经切换工作区，请从当前笔记列表重新打开。".into());
        }
        let (op, args) = if selected.source == "workbench" {
            ("notes.get", json!({"id":selected.note_id}))
        } else {
            ("paper.detail", json!({"paperId":selected.paper_id}))
        };
        let owns_creation = !self.windows.contains_key(label);
        self.resolve(label, url, main_url, Some(expected), current, op, &args)?;
        Ok(owns_creation)
    }

    pub fn resolve(
        &mut self,
        label: &str,
        url: &Url,
        main_url: &Url,
        expected: Option<&str>,
        current: BoundCore,
        op: &str,
        args: &Value,
    ) -> Result<NoteBinding, String> {
        let target = target(label, url, main_url)?;
        if expected != Some(target.workspace_id.as_str()) {
            return Err("笔记请求的工作区身份不匹配，已阻止写入。".into());
        }
        if !target.allows(op, args) {
            return Err("独立笔记窗口不能执行这项操作，请从主窗口处理。".into());
        }
        if let Some(bound) = self.windows.get(label) {
            if bound.target != target {
                return Err("笔记窗口身份已变化，请重新打开。".into());
            }
            return Ok(bound.clone());
        }
        if current.descriptor["id"].as_str() != Some(target.workspace_id.as_str()) {
            return Err(
                "主窗口已经切换工作区，这个笔记窗口尚未完成绑定。请回到原工作区重新打开。".into(),
            );
        }
        let bound = NoteBinding {
            scope: current,
            target,
        };
        self.windows.insert(label.into(), bound.clone());
        Ok(bound)
    }

    pub fn close(&mut self, label: &str) {
        if let Some(bound) = self.windows.remove(label) {
            if bound.scope.active.load(Ordering::SeqCst) > 0
                && !self
                    .closing
                    .iter()
                    .any(|scope| Arc::ptr_eq(&scope.active, &bound.scope.active))
            {
                self.closing.push(bound.scope);
            }
        }
        self.prune();
    }

    fn prune(&mut self) {
        self.closing
            .retain(|scope| scope.active.load(Ordering::SeqCst) > 0);
    }

    pub fn retained(&mut self, workspace_id: &str) -> Option<BoundCore> {
        self.prune();
        self.windows
            .values()
            .map(|bound| &bound.scope)
            .chain(self.closing.iter())
            .find(|scope| scope.descriptor["id"].as_str() == Some(workspace_id))
            .cloned()
    }

    pub fn busy(&mut self) -> bool {
        self.prune();
        self.windows
            .values()
            .any(|bound| bound.scope.active.load(Ordering::SeqCst) > 0)
            || !self.closing.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const LABEL: &str = "note-reader-0123456789abcdef01234567";
    fn main_url() -> Url {
        Url::parse("http://tauri.localhost/index.html").unwrap()
    }
    fn note_url(workspace: &str, note: &str) -> Url {
        Url::parse(&format!("http://tauri.localhost/index.html?view=note-reader&workspaceId={workspace}&source=workbench&noteId={note}")).unwrap()
    }
    fn scope(name: &str) -> BoundCore {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/note-scope-tests")
            .join(format!("{name}-{}-{unique}", std::process::id()));
        BoundCore {
            core: Arc::new(Core::open(root).unwrap()),
            descriptor: json!({"id":name}),
            active: Arc::new(AtomicUsize::new(0)),
        }
    }

    #[test]
    fn native_open_binds_before_the_child_first_read_and_retains_the_original_workspace() {
        let mut readers = NoteReaders::default();
        let before = scope("before");
        let after = scope("after");
        assert!(readers.bind_open(LABEL, &note_url("before", "note-one"), &main_url(), "before", before.clone()).unwrap());
        let mut same_note = note_url("before", "note-one");
        same_note.query_pairs_mut().append_pair("appearance", "dark").append_pair("fontSize", "16");
        assert!(!readers.bind_open(LABEL, &same_note, &main_url(), "before", before.clone()).unwrap());
        let bound = readers.resolve(LABEL, &note_url("before", "note-one"), &main_url(), Some("before"), after,
            "notes.get", &json!({"id":"note-one"})).unwrap();
        assert!(Arc::ptr_eq(&bound.scope.core, &before.core));
        assert!(readers.bind_open(LABEL, &note_url("before", "other-note"), &main_url(), "before", before).is_err());
    }

    #[test]
    fn native_open_rejects_stale_workspace_external_origin_and_invalid_note_identity() {
        let mut readers = NoteReaders::default();
        let current = scope("current");
        let stale = note_url("stale", "note-one");
        assert!(readers.bind_open(LABEL, &stale, &main_url(), "stale", current.clone()).is_err());
        let external = Url::parse("https://example.invalid/index.html?view=note-reader&workspaceId=current&source=workbench&noteId=note-one").unwrap();
        assert!(readers.bind_open(LABEL, &external, &main_url(), "current", current.clone()).is_err());
        assert!(readers.bind_open("main", &note_url("current", "note-one"), &main_url(), "current", current.clone()).is_err());
        let invalid = Url::parse("http://tauri.localhost/index.html?view=note-reader&workspaceId=current&source=workbench&noteId=../../private").unwrap();
        assert!(readers.bind_open(LABEL, &invalid, &main_url(), "current", current).is_err());
        assert!(readers.retained("current").is_none());
    }

    #[test]
    fn an_open_note_keeps_its_original_core_after_main_switches_and_only_updates_that_core() {
        let mut readers = NoteReaders::default();
        let before = scope("before");
        let after = scope("after");
        before
            .core
            .call(
                "notes.save",
                json!({"id":"note-one","title":"Original","content":"Before"}),
            )
            .unwrap();
        let bound = readers
            .resolve(
                LABEL,
                &note_url("before", "note-one"),
                &main_url(),
                Some("before"),
                before.clone(),
                "notes.save",
                &json!({"id":"note-one"}),
            )
            .unwrap();
        let resumed = readers
            .resolve(
                LABEL,
                &note_url("before", "note-one"),
                &main_url(),
                Some("before"),
                after.clone(),
                "notes.save",
                &json!({"id":"note-one"}),
            )
            .unwrap();
        assert!(Arc::ptr_eq(&bound.scope.core, &resumed.scope.core));
        resumed
            .call(
                "notes.save",
                json!({"id":"note-one","title":"Original","content":"Saved after switching"}),
            )
            .unwrap();
        let notes = before.core.call("notes.list", json!({})).unwrap();
        assert_eq!(notes["items"][0]["content"], "Saved after switching");
        assert!(after.core.call("notes.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(Arc::ptr_eq(
            &readers.retained("before").unwrap().core,
            &before.core
        ));
    }

    #[test]
    fn first_binding_rejects_old_or_missing_workspace_and_cannot_claim_another_note() {
        let mut readers = NoteReaders::default();
        let current = scope("after");
        let args = json!({"id":"note-one"});
        assert!(readers
            .resolve(
                LABEL,
                &note_url("before", "note-one"),
                &main_url(),
                Some("before"),
                current.clone(),
                "notes.get",
                &args
            )
            .is_err());
        assert!(readers
            .resolve(
                LABEL,
                &note_url("after", "note-one"),
                &main_url(),
                None,
                current.clone(),
                "notes.get",
                &args
            )
            .is_err());
        assert!(readers
            .resolve(
                LABEL,
                &note_url("after", "note-one"),
                &main_url(),
                Some("after"),
                current.clone(),
                "notes.delete",
                &json!({"id":"other-note"})
            )
            .is_err());
        let bound = readers
            .resolve(
                LABEL,
                &note_url("after", "note-one"),
                &main_url(),
                Some("after"),
                current.clone(),
                "notes.get",
                &args,
            )
            .unwrap();
        assert!(readers
            .resolve(
                LABEL,
                &note_url("after", "other-note"),
                &main_url(),
                Some("after"),
                current,
                "notes.get",
                &json!({"id":"other-note"})
            )
            .is_err());
        assert_eq!(bound.target.note_id, "note-one");
    }

    #[test]
    fn note_window_cannot_call_agents_global_workspace_or_unrelated_data_operations() {
        let workbench = target(LABEL, &note_url("workspace", "note-one"), &main_url()).unwrap();
        for op in [
            "agent.send",
            "agent.connect",
            "workspaces.current",
            "workspaces.open",
            "workspaces.create",
            "desktop.exit",
            "settings.set",
            "notes.list",
            "backup.restore",
            "zotero.sync",
            "reading.delete",
            "local.trash.purge",
        ] {
            assert!(!workbench.allows(op, &json!({})), "{op}");
        }
        assert!(workbench.allows("notes.save", &json!({"id":"note-one"})));
        assert!(!workbench.allows("notes.save", &json!({"id":"note-two"})));
        assert!(!workbench.allows("paper.detail", &json!({"paperId":"paper-one"})));
        let zotero=Url::parse("http://tauri.localhost/index.html?view=note-reader&workspaceId=workspace&source=zotero&noteKey=NOTE0001&paperId=paper-one").unwrap();
        let readonly = target(LABEL, &zotero, &main_url()).unwrap();
        assert!(readonly.allows("paper.detail", &json!({"paperId":"paper-one"})));
        assert!(readonly.allows(
            "library.note.images",
            &json!({"paperId":"paper-one","noteKey":"NOTE0001"})
        ));
        assert!(!readonly.allows("notes.save", &json!({"id":"NOTE0001"})));
    }

    #[test]
    fn caller_origin_duplicate_parameters_and_navigation_cannot_replace_binding_identity() {
        let remote=Url::parse("https://example.org/index.html?view=note-reader&workspaceId=workspace&source=workbench&noteId=note-one").unwrap();
        assert!(target(LABEL, &remote, &main_url()).is_err());
        let duplicate=Url::parse("http://tauri.localhost/index.html?view=note-reader&workspaceId=workspace&workspaceId=other&source=workbench&noteId=note-one").unwrap();
        assert!(target(LABEL, &duplicate, &main_url()).is_err());
        assert!(target("main", &note_url("workspace", "note-one"), &main_url()).is_err());
    }

    #[test]
    fn related_session_and_trash_identity_are_checked_before_calling_mutations() {
        let target = target(LABEL, &note_url("workspace", "note-one"), &main_url()).unwrap();
        assert!(target
            .verify_related_call(
                "reading.note.update",
                &json!({"sessionId":"session-other"}),
                |op, args| {
                    assert_eq!(op, "notes.get");
                    assert_eq!(args["id"], "note-one");
                    Ok(json!({"managedSessionId":"session-one"}))
                }
            )
            .is_err());
        assert!(target
            .verify_related_call(
                "reading.note.update",
                &json!({"sessionId":"session-one"}),
                |_, _| Ok(json!({"managedSessionId":"session-one"}))
            )
            .is_ok());
        assert!(target
            .verify_related_call(
                "local.trash.restore",
                &json!({"trashId":"trash-other"}),
                |_, _| Ok(
                    json!({"items":[{"id":"trash-other","objectId":"note-two","kind":"note"}]})
                )
            )
            .is_err());
        assert!(target
            .verify_related_call(
                "local.trash.restore",
                &json!({"trashId":"trash-one"}),
                |_, _| Ok(
                    json!({"items":[{"id":"trash-one","objectId":"note-one","kind":"note"}]})
                )
            )
            .is_ok());
    }

    #[test]
    fn destroyed_windows_release_bindings_but_inflight_saves_still_block_exit_and_reopen() {
        let mut readers = NoteReaders::default();
        let current = scope("workspace");
        readers
            .resolve(
                LABEL,
                &note_url("workspace", "note-one"),
                &main_url(),
                Some("workspace"),
                current.clone(),
                "notes.save",
                &json!({"id":"note-one"}),
            )
            .unwrap();
        current.active.fetch_add(1, Ordering::SeqCst);
        readers.close(LABEL);
        assert!(readers.windows.is_empty());
        assert!(readers.busy());
        assert!(Arc::ptr_eq(
            &readers.retained("workspace").unwrap().core,
            &current.core
        ));
        current.active.fetch_sub(1, Ordering::SeqCst);
        assert!(!readers.busy());
        assert!(readers.retained("workspace").is_none());
    }

    #[test]
    fn zotero_note_reader_only_receives_its_selected_note_from_real_core_detail() {
        use std::io::{Read, Write};
        use std::sync::atomic::AtomicBool;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let writes = Arc::new(AtomicUsize::new(0));
        let parent = json!({"key":"PAPER001","version":10,"data":{"itemType":"journalArticle","title":"Synthetic parent paper","abstractNote":"Parent abstract is outside the note reader","DOI":"10.5555/synthetic-note-test","creators":[{"creatorType":"author","firstName":"Synthetic","lastName":"Author"}],"collections":[],"tags":[{"tag":"Parent-only private tag"}]}});
        let children = json!([
            {"key":"NOTE0001","version":10,"data":{"itemType":"note","parentItem":"PAPER001","note":"<h1>Selected note</h1><p>Formula $x=y$</p><p><a href=\"https://example.org/original-paper#page=2\">Original source page</a><img src=\"data:image/png;base64,AAAA\"></p>","dateModified":"2026-11-29T00:00:00Z"}},
            {"key":"NOTE0002","version":10,"data":{"itemType":"note","parentItem":"PAPER001","note":"<h1>Other note</h1><p>OTHER_ZOTERO_CONTENT_MUST_NOT_REACH_CHILD</p>"}},
            {"key":"PDFA0001","version":10,"data":{"itemType":"attachment","parentItem":"PAPER001","title":"Other PDF attachment","filename":"other-private.pdf","contentType":"application/pdf","linkMode":"imported_file"}},
            {"key":"TEXT0001","version":10,"data":{"itemType":"attachment","parentItem":"PAPER001","title":"Other text attachment","filename":"other-private.txt","contentType":"text/plain","linkMode":"imported_file"}}
        ]);
        let (stop, write_count, response_parent) =
            (stopped.clone(), writes.clone(), parent.clone());
        let server = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 2048];
                while !buffer.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => buffer.extend_from_slice(&chunk[..count]),
                    }
                }
                let request = String::from_utf8_lossy(&buffer);
                let mut words = request.split_whitespace();
                let method = words.next().unwrap_or("");
                let path = words.next().unwrap_or("/").split('?').next().unwrap_or("/");
                let mut status = 200;
                let body = if method != "GET" {
                    write_count.fetch_add(1, Ordering::SeqCst);
                    status = 405;
                    Value::Null
                } else {
                    match path {
                        "/api/users/0/items/top" => json!([response_parent]),
                        "/api/users/0/items/PAPER001" => response_parent.clone(),
                        "/api/users/0/items/PAPER001/children" => children.clone(),
                        "/api/users/0/collections" => json!([]),
                        "/api/" | "/connector/ping" => json!({"status":"ok"}),
                        _ => {
                            status = 404;
                            Value::Null
                        }
                    }
                };
                let total = body.as_array().map(Vec::len);
                let body = body.to_string();
                let mut headers=format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nZotero-API-Version: 3\r\nX-Zotero-Version: 10.0.8\r\nZotero-Server-ID: NOTEWINDOWTEST1\r\nLast-Modified-Version: 10\r\n",body.len());
                if let Some(total) = total {
                    headers.push_str(&format!("Total-Results: {total}\r\n"));
                }
                headers.push_str("\r\n");
                let _ = stream.write_all(headers.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        });
        let current = scope("zotero-note-scope");
        let data = current.core.paths().root.join("synthetic-zotero-data");
        std::fs::create_dir_all(&data).unwrap();
        for (key, value) in [
            ("zoteroProfileDiscovery", json!(false)),
            ("zoteroUrl", json!(format!("http://{address}"))),
            ("zoteroDataDir", json!(data)),
            (
                "mineruRoot",
                json!(current.core.paths().root.join("empty-mineru-cache")),
            ),
        ] {
            current
                .core
                .call("settings.set", json!({"key":key,"value":value}))
                .unwrap();
        }
        let found = current
            .core
            .call("library.search", json!({"limit":10}))
            .unwrap();
        let paper_id = found["items"][0]["id"].as_str().unwrap();
        assert_eq!(paper_id, "zotero-PAPER001");
        current.core.call("notes.save",json!({"id":"workbench-note","paperId":paper_id,"title":"Private local note","content":"WORKBENCH_CONTENT_MUST_NOT_REACH_CHILD"})).unwrap();
        let args = json!({"paperId":paper_id,"refresh":false});
        let full = current.core.call("paper.detail", args.clone()).unwrap();
        assert_eq!(full["zoteroNotes"].as_array().unwrap().len(), 2);
        assert_eq!(full["attachments"].as_array().unwrap().len(), 2);
        assert_eq!(full["workbenchNotes"].as_array().unwrap().len(), 1);
        let selected = full["zoteroNotes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|note| note["key"] == "NOTE0001")
            .unwrap()
            .clone();
        assert!(selected["markdown"].as_str().unwrap().contains("$x=y$"));
        assert!(selected["markdown"]
            .as_str()
            .unwrap()
            .contains("https://example.org/original-paper#page=2"));
        assert!(!selected["images"].as_array().unwrap().is_empty());
        let url=Url::parse(&format!("http://tauri.localhost/index.html?view=note-reader&workspaceId=zotero-note-scope&source=zotero&noteKey=NOTE0001&paperId={paper_id}")).unwrap();
        let mut readers = NoteReaders::default();
        let binding = readers
            .resolve(
                LABEL,
                &url,
                &main_url(),
                Some("zotero-note-scope"),
                current.clone(),
                "paper.detail",
                &args,
            )
            .unwrap();
        let projected = binding.call("paper.detail", args).unwrap();
        assert_eq!(projected["zoteroNotes"], json!([selected]));
        assert_eq!(projected["paper"]["id"], paper_id);
        assert_eq!(projected["paper"]["title"], "Synthetic parent paper");
        for field in [
            "attachments",
            "attachmentChoice",
            "preferredAttachmentKey",
            "workbenchNotes",
            "projects",
            "roles",
            "counts",
            "journal",
            "citation",
            "venueMetrics",
        ] {
            assert!(projected.get(field).is_none(), "{field}");
        }
        assert!(projected["paper"].get("abstract").is_none());
        assert!(projected["paper"].get("tags").is_none());
        let sent = projected.to_string();
        for other in [
            "OTHER_ZOTERO_CONTENT_MUST_NOT_REACH_CHILD",
            "WORKBENCH_CONTENT_MUST_NOT_REACH_CHILD",
            "other-private.pdf",
            "other-private.txt",
            "NOTE0002",
            "Parent-only private tag",
        ] {
            assert!(!sent.contains(other), "{other}");
        }
        assert_eq!(
            current
                .core
                .call("notes.list", json!({"paperId":paper_id}))
                .unwrap()["items"][0]["content"],
            "WORKBENCH_CONTENT_MUST_NOT_REACH_CHILD"
        );
        assert_eq!(writes.load(Ordering::SeqCst), 0);
        stopped.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(address);
        server.join().unwrap();
    }
}
