//! Joint A+C Rust tests only. No service, external client, registered profile or real library.
use super::*;
use serde_json::Value;

const PROJECT_ALIAS: &str = "pr_AAAAAAAAAAAAAAAAAAAAAA";
const PAPER_ALIAS: &str = "pa_BBBBBBBBBBBBBBBBBBBBBB";
const WHEN: &str = "2026-12-30T08:00:00Z";

pub(super) fn fixture() -> (tempfile::TempDir, Core, Selection) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path()).unwrap();
    let metadata = json!({"title":"贝叶斯模型比较", "abstract":"PRIVATE_ABSTRACT",
        "privateMarker":"PRIVATE_MARKER", "doi":"10.1234/synthetic", "itemType":"journalArticle"});
    let raw = json!({"data":metadata,"version":1}).to_string();
    let batch = json!({"contractVersion":1,"sourceId":"demo","libraryIdentity":"synthetic-demo",
        "scope":"users/0","records":[{"sourceItemKey":"ITEM1","sourceVersion":1,
        "rawSha256":crate::hash(raw.as_bytes()),"rawJson":raw,"metadata":metadata}]});
    let imported = core.call("localLibrary.import", batch).unwrap();
    let paper_id = imported["items"][0]["paperId"].as_str().unwrap();
    let project = core.call("projects.save", json!({"name":"合成研究甲","paperIds":[paper_id]})).unwrap();
    let project_id = project["id"].as_str().unwrap();
    let scope = Selection {
        identity: Identity {workspace:crate::workspace_id(&core.root), client:"native-test-only".into(),
            instance:7, generation:5, revision:2},
        snapshot:"sn_CCCCCCCCCCCCCCCCCCCCCC".into(), as_of:WHEN.into(), issued:10, expires:1010,
        projects:vec![Project {name:None, id:project_id.into(), alias:PROJECT_ALIAS.into(), epoch:String::new(),
            updated_at:project["updatedAt"].as_str().unwrap().into()}],
        papers:vec![Paper {title:None, project:project_id.into(), id:paper_id.into(), alias:PAPER_ALIAS.into(),
            epoch:String::new(), revision:1, source:"demo".into(), library:"synthetic-demo".into(),
            scope:"users/0".into(), item:"ITEM1".into(), source_version:1, origin_revision:1,
            triage:Some("Inbox".into())}],
        status_read:true, paper_read:true, triage_read:true,
        cursors:(0..MAX_CURSORS).map(|i|format!("{i:022}")).collect(),
    };
    (dir, core, scope)
}
fn owner<'a>(core: &'a Core, s: &Selection) -> Owner<'a> {
    Owner {core, identity:s.identity.clone(), invalid:Arc::new(AtomicBool::new(false)), consumed:AtomicBool::new(false)}
}
fn request(id: i64, name: &str, args: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{
        "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientCapabilities":{}},"name":name,"arguments":args}})).unwrap()
}
fn pending(s: &mut BoundSession<'_>, host: &Owner<'_>, input: Vec<u8>) -> u64 {
    match s.receive(host, &input, 30) { Outcome::Ready(ticket) => ticket, _ => panic!("no response") }
}
fn run(s: &mut BoundSession<'_>, host: &Owner<'_>, input: Vec<u8>) -> Value {
    let ticket = pending(s, host, input);
    let bytes = s.take(host, ticket, ||30).unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    for marker in ["PRIVATE_","synthetic-demo","users/0","ITEM1","native-test-only","workspace-"] {
        assert!(!text.contains(marker));
    }
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn mcp_core_exact_edge_projects_status_and_triage() {
    let (_dir, core, scope) = fixture();
    let host = owner(&core, &scope);
    let proof = native::synthetic(&host,scope,true).unwrap();
    let mut s = BoundSession::open(proof,20).unwrap();
    assert!(s.reader.is_readonly(rusqlite::DatabaseName::Main).unwrap());
    assert_eq!(s.reader.total_changes(), 0);
    let list = run(&mut s,&host,request(1,"wb_projects",json!({})));
    assert_eq!(list["result"]["structuredContent"]["items"][0]["name"],"项目 1");
    let status = run(&mut s,&host,request(2,"wb_status",json!({"projectId":PROJECT_ALIAS})));
    assert_eq!(status["result"]["structuredContent"]["items"][0]["paperCount"],1);
    let papers = run(&mut s,&host,request(3,"wb_papers",json!({"projectId":PROJECT_ALIAS})));
    let item = &papers["result"]["structuredContent"]["items"][0];
    assert_eq!(item["id"],PAPER_ALIAS);
    assert_eq!(item["title"],"论文 1");
    assert_eq!(item["triage"],"Inbox");
    assert_eq!(item["origin"],"other");
}
#[test]
fn mcp_core_no_consent_no_grant_and_no_client_approval() {
    let (_dir, core, scope) = fixture();
    let host = owner(&core, &scope);
    assert!(native::synthetic(&host, scope, false).is_err());
    assert!(core.mcp_access_notice().contains("已关闭"));
    let mut s = Session::with_broker(Broker::default());
    for (i, name) in ["approve","grant","refresh","wb_projects"].iter().enumerate() {
        let frame = request(i as i64 + 1, name, json!({"confirmed":true,"scope":"all"}));
        let Outcome::Ready(t) = s.receive(&frame,10) else {panic!("missing rejection")};
        let v: Value = serde_json::from_slice(&s.take(t,11).unwrap()).unwrap();
        assert_eq!(v["error"]["code"],-32602);
    }
}
#[test]
fn mcp_core_rejects_unlisted_ids_and_omits_unapproved_triage() {
    let (_dir, core, mut scope) = fixture();
    scope.triage_read=false;
    scope.papers[0].triage=None;
    let host = owner(&core, &scope);
    let mut s = BoundSession::open(native::synthetic(&host,scope,true).unwrap(),20).unwrap();
    let missing = run(&mut s,&host,request(1,"wb_papers",json!({"projectId":"pr_ZZZZZZZZZZZZZZZZZZZZZZ"})));
    assert_eq!(missing["result"]["isError"],true);
    let hidden = run(&mut s,&host,request(2,"wb_papers",json!({"projectId":PROJECT_ALIAS,"paperId":"pa_ZZZZZZZZZZZZZZZZZZZZZZ"})));
    assert_eq!(hidden["result"]["isError"],true);
    let valid = run(&mut s,&host,request(3,"wb_papers",json!({"projectId":PROJECT_ALIAS})));
    assert_eq!(valid["result"]["structuredContent"]["items"][0]["id"],PAPER_ALIAS);
    assert!(!valid.to_string().contains("triage"));
}
#[test]
fn mcp_core_invalid_scope_never_falls_back() {
    let (_dir, core, mut scope) = fixture();
    let host = owner(&core, &scope);
    scope.papers[0].project = "not-selected".into();
    assert!(scope.validate().is_err());
    scope.papers[0].project = scope.projects[0].id.clone();
    scope.expires = scope.issued + MAX_MS + 1;
    assert!(scope.validate().is_err());
    scope.expires = 1010;
    scope.projects.clear();
    assert!(native::synthetic(&host,scope,true).is_err());
}
#[test]
fn mcp_core_stale_revision_or_wrong_library_denied() {
    for mismatch in 0..5 {
        let (_dir,core,mut scope) = fixture();
        let host = owner(&core,&scope);
        match mismatch {
            0 => scope.papers[0].library = "another".into(),
            1 => scope.papers[0].revision += 1,
            2 => scope.papers[0].epoch = "restored".into(),
            3 => scope.projects[0].updated_at = "2001-01-01T00:00:00Z".into(),
            _ => scope.papers[0].origin_revision += 1,
        }
        let proof = native::synthetic(&host,scope,true).unwrap();
        assert!(BoundSession::open(proof,20).is_err());
    }
}
#[test]
fn mcp_core_workspace_client_instance_generation_and_revision_bound() {
    for change in 0..5 {
        let (_dir,core,mut scope) = fixture();
        let host = owner(&core,&scope);
        match change {
            0 => scope.identity.workspace = "workspace-other".into(),
            1 => scope.identity.client = "other".into(),
            2 => scope.identity.instance += 1,
            3 => scope.identity.generation += 1,
            _ => scope.identity.revision += 1,
        }
        assert!(native::synthetic(&host,scope,true).is_err());
    }
}
#[test]
fn mcp_core_pending_suppressed_on_revoke_expiry_rollback_switch_or_update() {
    for change in 0..6 {
        let (_dir,core,scope) = fixture();
        let host = owner(&core,&scope);
        let replacement = owner(&core,&scope);
        let mut s = BoundSession::open(native::synthetic(&host,scope,true).unwrap(),20).unwrap();
        let ticket = pending(&mut s,&host,request(1,"wb_projects",json!({})));
        let mut now = 31;
        match change {
            0 => host.invalidate(),
            1 => now = 1010,
            2 => now = 29,
            3 => (),
            4 => { core.db.lock().unwrap().execute("UPDATE papers SET triage='Reviewed'",[]).unwrap(); },
            _ => s.revoke(),
        }
        let current = if change == 3 { &replacement } else { &host };
        assert!(s.take(current,ticket,||now).is_none());
        assert_eq!(s.receive(&host,&request(2,"wb_projects",json!({})),32),Outcome::Closed);
    }
}
#[test]
fn mcp_core_expiry_after_encoding_suppresses_the_frame() {
    let (_dir,core,scope) = fixture();
    let host = owner(&core,&scope);
    let mut s = BoundSession::open(native::synthetic(&host,scope,true).unwrap(),20).unwrap();
    let ticket = pending(&mut s,&host,request(1,"wb_projects",json!({})));
    let clock = std::cell::Cell::new(31);
    assert!(s.take(&host,ticket,|| clock.replace(1010)).is_none());
    assert!(host.invalid.load(Ordering::SeqCst));
}

#[test]
fn mcp_core_stale_preview_is_consumed_without_authority() {
    let (_dir,core,scope) = fixture();
    let host = owner(&core,&scope);
    let review = native::Review::prepare(&host,scope).unwrap();
    core.db.lock().unwrap().execute("UPDATE papers SET triage='Reading'",[]).unwrap();
    assert!(review.decide(true).is_err());
    assert!(host.invalid.load(Ordering::SeqCst));
    assert!(host.consumed.load(Ordering::SeqCst));
}

#[test]
fn mcp_core_project_only_status_omits_counts_and_papers() {
    let (_dir,core,mut scope) = fixture();
    scope.papers.clear();
    scope.paper_read = false;
    scope.triage_read = false;
    let host = owner(&core,&scope);
    let mut s = BoundSession::open(native::synthetic(&host,scope,true).unwrap(),20).unwrap();
    let status = run(&mut s,&host,request(1,"wb_status",json!({"projectId":PROJECT_ALIAS})));
    let item = &status["result"]["structuredContent"]["items"][0];
    assert_eq!(item["projectId"],PROJECT_ALIAS);
    assert!(item.get("paperCount").is_none());
    let papers = run(&mut s,&host,request(2,"wb_papers",json!({"projectId":PROJECT_ALIAS})));
    assert_eq!(papers["error"]["code"],-32602);
}

#[test]
fn mcp_native_per_object_labels_use_reviewed_values_only() {
    for (name,title) in [(false,true),(true,false),(true,true)] {
        let (_dir,core,mut scope) = fixture();
        scope.projects[0].name = name.then(||"合成研究甲".to_owned());
        scope.papers[0].title = title.then(||"贝叶斯模型比较".to_owned());
        let host = owner(&core,&scope);
        let mut s = BoundSession::open(native::synthetic(&host,scope,true).unwrap(),20).unwrap();
        let project = run(&mut s,&host,request(1,"wb_projects",json!({"projectId":PROJECT_ALIAS})));
        let paper = run(&mut s,&host,request(2,"wb_papers",json!({"projectId":PROJECT_ALIAS,"paperId":PAPER_ALIAS})));
        assert_eq!(project["result"]["structuredContent"]["items"][0]["name"],if name {"合成研究甲"} else {"项目 1"});
        assert_eq!(paper["result"]["structuredContent"]["items"][0]["title"],if title {"贝叶斯模型比较"} else {"论文 1"});
        assert_eq!(paper.to_string().contains("贝叶斯模型比较"),title);
        assert_eq!(project.to_string().contains("合成研究甲"),name);
    }
}
#[test]
fn mcp_native_mismatched_preview_never_opens() {
    let (_dir,core,mut scope) = fixture();
    scope.papers[0].title = Some("另一份题名".into());
    let host = owner(&core,&scope);
    let proof = native::synthetic(&host,scope,true).unwrap();
    assert!(BoundSession::open(proof,20).is_err());
}
#[test]
fn mcp_native_web_arguments_cannot_add_fields() {
    let (_dir,core,scope) = fixture();
    let host = owner(&core,&scope);
    let mut s = BoundSession::open(native::synthetic(&host,scope,true).unwrap(),20).unwrap();
    let denied = run(&mut s,&host,request(1,"wb_papers",json!({"projectId":PROJECT_ALIAS,"includeTitle":true})));
    assert_eq!(denied["result"]["isError"],true);
    assert!(!denied.to_string().contains("贝叶斯模型比较"));
}
