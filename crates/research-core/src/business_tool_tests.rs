use super::*;

fn begin(core:&Core,id:&str,origin:Value,tools:Value,object:Value,papers:Value)->Value {
    let workspace=crate::workspace_id(&core.root);
    core.call("model.runs.begin",json!({"id":id,"workspaceId":workspace,"origin":origin,"purpose":"Business tool contract fixture","request":{"prompt":"Read actual scoped data","route":{"kind":"agent"},"businessTools":{"formatVersion":1,"workspaceId":workspace,"origin":origin,"toolIds":tools,"object":object,"paperIds":papers,"allowNetwork":false,"maxCalls":5}}})).unwrap()["run"].clone()
}

#[test]
fn business_help_read_uses_same_document_and_cannot_read_arbitrary_files() {
    let (_temp,core)=crate::test_support::core();
    let started=begin(&core,"application-help-only",json!({"module":"agent"}),json!(["business.help.read"]),Value::Null,json!([]));
    let listed=core.call("business.tools.list",json!({"workspaceId":started["workspaceId"],"runId":started["id"]})).unwrap();
    assert_eq!(listed["tools"][0]["effect"],"read");
    assert_eq!(listed["tools"][0]["network"],false);
    let receipt=call(&core,"application-help-only","help-section","business.help.read",json!({"topic":"legacy"})).unwrap();
    assert_eq!(receipt["state"],"completed");
    assert_eq!(receipt["result"],core.call("help.read",json!({"topic":"legacy"})).unwrap());
    assert!(text(&receipt["result"]["section"],"content").contains("新报告保存位置"));
    assert!(call(&core,"application-help-only","foreign-path","business.help.read",json!({"path":"credentials.json"})).is_err());
}
fn call(core:&Core,id:&str,call_id:&str,tool:&str,args:Value)->CoreResult<Value> {
    core.call("business.tools.call",json!({"workspaceId":crate::workspace_id(&core.root),"runId":id,"callId":call_id,"toolId":tool,"arguments":args}))
}

fn interrupted_club_read(core: &Core, id: &str) -> Value {
    let note = core.call("notes.save", json!({"title":"Synthetic club checkpoint","content":"Preserved source"})).unwrap()["note"].clone();
    begin(core, id, json!({"module":"journal-club","objectId":note["id"]}),
        json!(["business.object.read"]), json!({"kind":"note","id":note["id"],"expectedUpdatedAt":note["updatedAt"]}), json!([]));
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER isolate_tool_receipt_failure BEFORE UPDATE ON model_runs WHEN json_array_length(json_extract(NEW.data,'$.toolTrace')) > 0 BEGIN SELECT RAISE(FAIL,'isolated claim-receipt interruption'); END;").unwrap();
    assert!(call(core, id, "read", "business.object.read", json!({"kind":"note","id":note["id"]})).is_err());
    core.db.lock().unwrap().execute_batch("DROP TRIGGER isolate_tool_receipt_failure;").unwrap();
    note
}

#[test]
fn interrupted_club_tool_keeps_claim_without_inventing_receipt_or_active_execution() {
    let (temp, core) = crate::test_support::core();
    let note = interrupted_club_read(&core, "club-tool-boundary");
    let before: Value = serde_json::from_str(&raw_tool_run(&core, "club-tool-boundary")).unwrap();
    assert_eq!(before["state"], "running");
    assert_eq!(before["toolClaims"].as_array().unwrap().len(), 1);
    assert!(before["toolTrace"].is_null());
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let model = reopened.call("model.runs.get", json!({"workspaceId":crate::workspace_id(&reopened.root),"id":"club-tool-boundary"})).unwrap()["run"].clone();
    assert_eq!(model["active"], false);
    assert_eq!(model["state"], "running");
    assert!(call(&reopened, "club-tool-boundary", "read", "business.object.read", json!({"kind":"note","id":note["id"]})).is_err());
    assert_eq!(raw_tool_run(&reopened, "club-tool-boundary"), before.to_string());
    assert_eq!(reopened.call("notes.get", json!({"id":note["id"]})).unwrap()["note"], note);
}

fn reconcile(core: &Core, id: &str, revision: u64) -> CoreResult<Value> {
    core.call("business.tools.reconcile", json!({"workspaceId":crate::workspace_id(&core.root),"runId":id,"callId":"read","expectedRevision":revision,"confirmed":true}))
}

#[test]
fn club_tool_reconciliation_replays_only_frozen_read_and_keeps_original_unknown_result() {
    let (temp, core) = crate::test_support::core();
    let note = interrupted_club_read(&core, "club-tool-readback");
    let before: Value = serde_json::from_str(&raw_tool_run(&core, "club-tool-readback")).unwrap();
    assert!(reconcile(&core, "club-tool-readback", 1).is_err());
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let checked = reconcile(&reopened, "club-tool-readback", 1).unwrap();
    assert_eq!(checked["state"], "completed"); assert_eq!(checked["reused"], false);
    assert_eq!(checked["receipt"]["result"]["object"], note);
    assert_eq!(checked["receipt"]["recovery"]["originalResult"], "unknown");
    let mut after: Value = serde_json::from_str(&raw_tool_run(&reopened, "club-tool-readback")).unwrap();
    assert_eq!(after["toolReconciliations"].as_array().unwrap().len(), 1);
    validate_reconciliations(&after).unwrap();
    after.as_object_mut().unwrap().remove("toolReconciliations"); assert_eq!(after, before);
    let saved = raw_tool_run(&reopened, "club-tool-readback");
    let again = reconcile(&reopened, "club-tool-readback", 1).unwrap();
    assert_eq!(again["reused"], true); assert_eq!(again["receipt"], checked["receipt"]);
    assert_eq!(raw_tool_run(&reopened, "club-tool-readback"), saved);
    drop(reopened);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(reconcile(&reopened, "club-tool-readback", 1).unwrap()["receipt"], checked["receipt"]);
    assert_eq!(reopened.call("notes.get", json!({"id":note["id"]})).unwrap()["note"], note);
}

#[test]
fn club_terminal_tool_readback_preserves_result_trace_terminal_fingerprint_and_revision() {
    let (temp, core) = crate::test_support::core();
    interrupted_club_read(&core, "club-terminal-readback");
    finish(&core, "club-terminal-readback", json!({"text":"Synthetic model result; original tool outcome unknown"}), Value::Null);
    let before: Value = serde_json::from_str(&raw_tool_run(&core, "club-terminal-readback")).unwrap();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(reconcile(&reopened, "club-terminal-readback", 2).unwrap()["state"], "completed");
    let mut after: Value = serde_json::from_str(&raw_tool_run(&reopened, "club-terminal-readback")).unwrap();
    after.as_object_mut().unwrap().remove("toolReconciliations"); assert_eq!(after, before);
    let old = reopened.call("model.runs.finish", json!({"id":"club-terminal-readback","workspaceId":crate::workspace_id(&reopened.root),"expectedRevision":1,"state":"completed","result":before["result"],"proposal":Value::Null})).unwrap();
    assert_eq!(old["reused"], true);
    assert_eq!(old["run"]["terminalFingerprint"], before["terminalFingerprint"]);
}

#[test]
fn club_tool_readback_keeps_new_manual_content_and_reports_source_conflict_without_model() {
    let (temp, core) = crate::test_support::core();
    let note = interrupted_club_read(&core, "club-tool-source-conflict");
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let newer = reopened.call("notes.save", json!({"id":note["id"],"title":note["title"],"content":"New independent manual content","expectedUpdatedAt":note["updatedAt"]})).unwrap()["note"].clone();
    let checked = reconcile(&reopened, "club-tool-source-conflict", 1).unwrap();
    assert_eq!(checked["state"], "failed");
    assert_eq!(checked["receipt"]["recovery"]["sourceVerified"], false);
    assert!(text(&checked["receipt"]["error"], "message").contains("已更新"));
    assert_eq!(reopened.call("notes.get", json!({"id":note["id"]})).unwrap()["note"], newer);
    assert_eq!(reconcile(&reopened, "club-tool-source-conflict", 1).unwrap()["reused"], true);
    assert_eq!(reopened.db.lock().unwrap().query_row("SELECT COUNT(*) FROM model_runs", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
}

#[test]
fn club_tool_unknown_proposal_is_not_replayed_or_reclassified_as_failure() {
    let (temp, core) = crate::test_support::core();
    begin(&core, "club-tool-proposal-unknown", json!({"module":"journal-club","objectId":"synthetic-club"}),
        json!(["business.artifact.submit"]), Value::Null, json!([]));
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER isolate_tool_receipt_failure BEFORE UPDATE ON model_runs WHEN json_array_length(json_extract(NEW.data,'$.toolTrace')) > 0 BEGIN SELECT RAISE(FAIL,'isolated artifact receipt interruption'); END;").unwrap();
    assert!(call(&core, "club-tool-proposal-unknown", "read", "business.artifact.submit", json!({"artifactType":"report","data":{"title":"Synthetic candidate","content":"Saved only by explicit review"},"sources":[]})).is_err());
    core.db.lock().unwrap().execute_batch("DROP TRIGGER isolate_tool_receipt_failure;").unwrap();
    let before = raw_tool_run(&core, "club-tool-proposal-unknown");
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let checked = reconcile(&reopened, "club-tool-proposal-unknown", 1).unwrap();
    assert_eq!(checked["state"], "needs-attention"); assert_eq!(checked["replayed"], false);
    assert!(checked["receipt"].is_null());
    assert_eq!(raw_tool_run(&reopened, "club-tool-proposal-unknown"), before);
}

#[test]
fn club_tool_reconciliation_requires_confirmation_version_scope_and_original_claim() {
    let (temp, core) = crate::test_support::core();
    interrupted_club_read(&core, "club-tool-guards"); drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let args = json!({"workspaceId":crate::workspace_id(&reopened.root),"runId":"club-tool-guards","callId":"read","expectedRevision":1,"confirmed":true});
    let before = raw_tool_run(&reopened, "club-tool-guards");
    for (key, value) in [("confirmed", json!(false)), ("expectedRevision", json!(2)), ("workspaceId", json!("foreign")), ("callId", json!("foreign"))] {
        let mut bad = args.clone(); bad[key] = value;
        assert!(reopened.call("business.tools.reconcile", bad).is_err());
        assert_eq!(raw_tool_run(&reopened, "club-tool-guards"), before);
    }
    reconcile(&reopened, "club-tool-guards", 1).unwrap();
    let original: Value = serde_json::from_str(&raw_tool_run(&reopened, "club-tool-guards")).unwrap();
    for key in ["runId", "arguments", "startedAt"] {
        let mut forged = original.clone(); forged["toolReconciliations"][0][key] = json!("forged");
        forged["toolReconciliations"][0].as_object_mut().unwrap().remove("fingerprint");
        forged["toolReconciliations"][0]["fingerprint"] = json!(crate::model_runs::fingerprint(&forged["toolReconciliations"][0]));
        assert!(validate_reconciliations(&forged).is_err());
    }
}

#[test]
fn duplicate_club_tool_reconciliation_keeps_one_readback_receipt() {
    let (temp, core) = crate::test_support::core();
    interrupted_club_read(&core, "club-tool-duplicate"); drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| reconcile(&reopened, "club-tool-duplicate", 1));
        let second = scope.spawn(|| reconcile(&reopened, "club-tool-duplicate", 1));
        let first = first.join().unwrap().unwrap(); let second = second.join().unwrap().unwrap();
        assert_eq!(first["receipt"], second["receipt"]);
        assert!(first["reused"] == true || second["reused"] == true);
    });
    let saved: Value = serde_json::from_str(&raw_tool_run(&reopened, "club-tool-duplicate")).unwrap();
    assert_eq!(saved["toolReconciliations"].as_array().unwrap().len(), 1);
    assert_eq!(saved["toolClaims"].as_array().unwrap().len(), 1);
}

#[test]
fn club_tool_known_receipt_reuses_original_terminal_history_without_replay() {
    let (temp, core) = crate::test_support::core();
    let note = core.call("notes.save", json!({"title":"Synthetic confirmed result","content":"Read once"})).unwrap()["note"].clone();
    begin(&core, "club-tool-known", json!({"module":"journal-club","objectId":note["id"]}),
        json!(["business.object.read"]), json!({"kind":"note","id":note["id"],"expectedUpdatedAt":note["updatedAt"]}), json!([]));
    let receipt = call(&core, "club-tool-known", "read", "business.object.read", json!({"kind":"note","id":note["id"]})).unwrap();
    finish(&core, "club-tool-known", json!({"text":"Synthetic completed result","toolTrace":[receipt.clone()]}), Value::Null);
    let before = raw_tool_run(&core, "club-tool-known"); drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let checked = reconcile(&reopened, "club-tool-known", 2).unwrap();
    assert_eq!(checked["receipt"], receipt); assert_eq!(checked["reused"], true); assert_eq!(checked["replayed"], false);
    assert_eq!(raw_tool_run(&reopened, "club-tool-known"), before);
}

#[test]
fn club_tool_readback_does_not_restore_deleted_note() {
    let (temp, core) = crate::test_support::core();
    let note = interrupted_club_read(&core, "club-tool-deleted"); drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    reopened.call("notes.delete", json!({"id":note["id"],"confirmed":true,"expectedUpdatedAt":note["updatedAt"]})).unwrap();
    let checked = reconcile(&reopened, "club-tool-deleted", 1).unwrap();
    assert_eq!(checked["state"], "failed"); assert_eq!(checked["receipt"]["recovery"]["sourceVerified"], false);
    assert!(reopened.call("notes.get", json!({"id":note["id"]})).is_err());
    assert_eq!(reopened.db.lock().unwrap().query_row("SELECT COUNT(*) FROM model_runs", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
}
fn finish(core:&Core,id:&str,result:Value,proposal:Value)->Value {
    core.call("model.runs.finish",json!({"id":id,"workspaceId":crate::workspace_id(&core.root),"expectedRevision":1,"state":"completed","result":result,"proposal":proposal})).unwrap()["run"].clone()
}

fn role_tool_run(core: &Core, id: &str) -> Value {
    let workspace = crate::workspace_id(&core.root);
    let origin = json!({"module":"discovery"});
    core.call("model.runs.begin",json!({"id":id,"workspaceId":workspace,"origin":origin,"purpose":"Role proposal contract fixture; no model or network request",
        "target":{"kind":"research-role","mode":"create"},"request":{"prompt":"Create a reviewed synthetic role","route":{"kind":"agent"},
        "businessTools":{"formatVersion":1,"workspaceId":workspace,"origin":origin,"toolIds":["business.proposal.submit"],"allowNetwork":false,"maxCalls":5}}})).unwrap()["run"].clone()
}

fn role_tool_proposal() -> Value {
    json!({"kind":"research-role","mode":"create","after":{"name":"Synthetic reviewed role","question":"Distinguish calibration from independent validation",
        "queryGroups":[{"id":"core","label":"Synthetic methods","terms":["calibration validation"],"weight":1,"minimumQueries":{"OpenAlex":0,"Crossref":0}}]},
        "explanation":"Synthetic contract fixture; never execute a search"})
}

fn raw_tool_run(core:&Core,id:&str)->String {
    core.db.lock().unwrap().query_row("SELECT data FROM model_runs WHERE id=?1",[id],|row|row.get(0)).unwrap()
}

fn finish_native_role_without_proposal(core:&Core,id:&str)->Value {
    let receipt=call(core,id,"submit","business.proposal.submit",json!({"proposal":role_tool_proposal()})).unwrap();
    assert_eq!(receipt["state"],"completed");
    finish(core,id,json!({"text":"已提交待审核建议，请确认后保存。","toolMode":"native","truncated":false,"toolTrace":[receipt],"proposalError":"原最终正文不是JSON；回答已保留。"}),Value::Null)
}

#[test]
fn native_role_proposal_recovery_get_list_are_read_only_and_apply_is_explicit() {
    let (temp,core)=crate::test_support::core();
    let roles=core.call("research.roles.list",json!({})).unwrap()["items"].clone();
    let started=role_tool_run(&core,"native-role-recover");
    finish_native_role_without_proposal(&core,"native-role-recover");
    let raw=raw_tool_run(&core,"native-role-recover");
    let stored:Value=serde_json::from_str(&raw).unwrap();
    assert!(stored["proposal"].is_null());
    let args=json!({"workspaceId":started["workspaceId"],"id":started["id"]});
    let run=core.call("model.runs.get",args.clone()).unwrap()["run"].clone();
    assert_eq!(run["proposal"],stored["toolTrace"][0]["result"]["proposal"]);
    assert_eq!(run["proposalRecovery"]["callId"],"submit");
    assert_eq!(run["proposalRecovery"]["receiptFingerprint"],stored["toolTrace"][0]["fingerprint"]);
    assert_eq!(run["proposalRecovery"]["originalProposalError"],stored["result"]["proposalError"]);
    for key in ["revision","state","terminalFingerprint","result","toolTrace","toolClaims"] {assert_eq!(run[key],stored[key],"{key}");}
    let list=core.call("model.runs.list",json!({"workspaceId":started["workspaceId"],"module":"discovery","objectId":started["target"]["id"]})).unwrap();
    assert_eq!(list["items"][0]["hasProposal"],true);
    assert_eq!(list["items"][0]["proposal"]["applied"],false);
    assert_eq!(raw_tool_run(&core,"native-role-recover"),raw);
    assert_eq!(core.call("research.roles.list",json!({})).unwrap()["items"],roles);
    // An identical old finish packet remains idempotent; it cannot rewrite the terminal fingerprint.
    let retry=json!({"id":started["id"],"workspaceId":started["workspaceId"],"expectedRevision":1,"state":"completed","result":stored["result"],"proposal":null});
    assert_eq!(core.call("model.runs.finish",retry.clone()).unwrap()["reused"],true);
    let mut late=retry;late["result"]["text"]=json!("Late replacement");
    assert!(core.call("model.runs.finish",late).is_err());
    assert_eq!(raw_tool_run(&core,"native-role-recover"),raw);
    drop(core);
    let core=Core::open(temp.path()).unwrap();
    assert_eq!(core.call("model.runs.get",args).unwrap()["run"]["proposal"],run["proposal"]);
    assert_eq!(raw_tool_run(&core,"native-role-recover"),raw);
    let mut apply=json!({"workspaceId":run["workspaceId"],"id":run["id"],"expectedRevision":run["revision"],"proposalFingerprint":run["proposal"]["fingerprint"],"confirmed":true});
    for (key,value) in [("workspaceId",json!("foreign")),("expectedRevision",json!(99)),("proposalFingerprint",json!("foreign")),("confirmed",json!(false))] {
        let mut wrong=apply.clone();wrong[key]=value;assert!(core.call("model.runs.proposal.apply",wrong).is_err());
        assert_eq!(raw_tool_run(&core,"native-role-recover"),raw);
    }
    let saved=core.call("model.runs.proposal.apply",apply.clone()).unwrap();
    assert_eq!(saved["object"]["id"],started["target"]["id"]);
    assert_eq!(saved["run"]["result"],stored["result"]);
    assert_eq!(saved["run"]["terminalFingerprint"],stored["terminalFingerprint"]);
    assert_eq!(saved["run"]["revision"],3);
    assert_eq!(core.call("model.runs.proposal.apply",apply.clone()).unwrap()["reused"],true);
    apply["proposalFingerprint"]=json!("foreign");assert!(core.call("model.runs.proposal.apply",apply).is_err());
    assert_eq!(core.call("research.roles.list",json!({})).unwrap()["items"].as_array().unwrap().len(),roles.as_array().unwrap().len()+1);
}

#[test]
fn native_role_proposal_recovery_rejects_tampered_claims_receipts_and_scope() {
    let (_temp,core)=crate::test_support::core();
    let started=role_tool_run(&core,"native-role-tamper");
    finish_native_role_without_proposal(&core,"native-role-tamper");
    let raw=raw_tool_run(&core,"native-role-tamper");
    let original:Value=serde_json::from_str(&raw).unwrap();
    let apply=json!({"workspaceId":started["workspaceId"],"id":started["id"],"expectedRevision":2,"proposalFingerprint":original["toolTrace"][0]["result"]["proposal"]["fingerprint"],"confirmed":true});
    for case in ["foreign-receipt","receipt-fingerprint","claim-arguments","missing-claim","duplicate-claim","budget","target","proposal-fingerprint","applied","argument-fields","result-trace","truncated"] {
        let mut changed=original.clone();
        match case {
            "foreign-receipt"=>changed["toolTrace"][0]["workspaceId"]=json!("foreign"),
            "receipt-fingerprint"=>changed["toolTrace"][0]["fingerprint"]=json!("foreign"),
            "claim-arguments"=>changed["toolClaims"][0]["arguments"]["proposal"]["after"]["name"]=json!("Changed"),
            "missing-claim"=>changed["toolClaims"]=json!([]),
            "duplicate-claim"=>changed["toolClaims"]=json!([original["toolClaims"][0],original["toolClaims"][0]]),
            "budget"=>changed["request"]["businessTools"]["maxCalls"]=json!(0),
            "target"=>changed["target"]["id"]=json!("foreign-role"),
            "proposal-fingerprint"=>changed["toolTrace"][0]["result"]["proposal"]["fingerprint"]=json!("foreign"),
            "applied"=>changed["toolTrace"][0]["result"]["applied"]=json!(true),
            "argument-fields"=>{changed["toolTrace"][0]["arguments"]["extra"]=json!(true);changed["toolClaims"][0]["arguments"]=changed["toolTrace"][0]["arguments"].clone();},
            "result-trace"=>changed["result"]["toolTrace"]=json!([]),
            "truncated"=>changed["result"]["truncated"]=json!(true),
            _=>unreachable!(),
        }
        // Even a freshly rehashed receipt cannot authorize a changed submitted proposal.
        if matches!(case,"foreign-receipt"|"proposal-fingerprint"|"applied"|"argument-fields") {
            changed["toolTrace"][0].as_object_mut().unwrap().remove("fingerprint");
            changed["toolTrace"][0]["fingerprint"]=json!(crate::model_runs::fingerprint(&changed["toolTrace"][0]));
        }
        if case!="result-trace" {changed["result"]["toolTrace"]=changed["toolTrace"].clone();}
        core.db.lock().unwrap().execute("UPDATE model_runs SET data=?1 WHERE id=?2",rusqlite::params![changed.to_string(),started["id"].as_str().unwrap()]).unwrap();
        let frozen=raw_tool_run(&core,"native-role-tamper");
        assert!(core.call("model.runs.proposal.apply",apply.clone()).is_err(),"{case}");
        assert_eq!(raw_tool_run(&core,"native-role-tamper"),frozen,"{case}");
        core.db.lock().unwrap().execute("UPDATE model_runs SET data=?1 WHERE id=?2",rusqlite::params![raw,started["id"].as_str().unwrap()]).unwrap();
    }
    assert!(core.call("model.runs.get",json!({"workspaceId":started["workspaceId"],"id":started["id"]})).unwrap()["run"]["proposal"].is_object());
}

#[test]
fn native_role_proposal_recovery_keeps_review_and_changed_target_guards() {
    let (_temp,core)=crate::test_support::core();
    let started=role_tool_run(&core,"native-role-review");
    let run=finish_native_role_without_proposal(&core,"native-role-review");
    let args=json!({"workspaceId":started["workspaceId"],"id":started["id"],"expectedRevision":2,"proposalFingerprint":run["proposal"]["fingerprint"],"confirmed":true});
    let mut review=args.clone();review["decision"]=json!("rejected");
    assert_eq!(core.call("model.runs.proposal.review",review.clone()).unwrap()["run"]["proposal"]["reviewDecision"],"rejected");
    assert_eq!(core.call("model.runs.proposal.review",review).unwrap()["reused"],true);
    assert!(core.call("model.runs.proposal.apply",args).is_err());
    let seed=role_tool_run(&core,"native-role-update-seed");
    let seed_run=finish_native_role_without_proposal(&core,"native-role-update-seed");
    let created=core.call("model.runs.proposal.apply",json!({"workspaceId":seed["workspaceId"],"id":seed["id"],"expectedRevision":2,"proposalFingerprint":seed_run["proposal"]["fingerprint"],"confirmed":true})).unwrap()["object"].clone();
    let origin=json!({"module":"discovery","objectId":created["id"]});
    let started=core.call("model.runs.begin",json!({"id":"native-role-update","workspaceId":crate::workspace_id(&core.root),"origin":origin,"purpose":"Synthetic guarded update","target":{"kind":"research-role","mode":"update","id":created["id"],"expectedVersion":created["configVersion"],"expectedUpdatedAt":created["updatedAt"],"expectedFingerprint":created["configFingerprint"]},"request":{"prompt":"Synthetic update","route":{"kind":"agent"},"businessTools":{"formatVersion":1,"workspaceId":crate::workspace_id(&core.root),"origin":origin,"toolIds":["business.proposal.submit"],"maxCalls":5,"allowNetwork":false}}})).unwrap()["run"].clone();
    let receipt=call(&core,"native-role-update","submit","business.proposal.submit",json!({"proposal":{"kind":"research-role","mode":"update","after":{"name":"Reviewed update"},"explanation":"Synthetic"}})).unwrap();
    assert_eq!(receipt["state"],"completed");
    let run=finish(&core,"native-role-update",json!({"text":"建议已提交。","toolMode":"native","toolTrace":[receipt],"proposalError":"Non-JSON final prose"}),Value::Null);
    let mut newer=created.clone();newer["name"]=json!("Newer independent change");
    core.call("research.roles.save",json!({"role":newer,"expectedVersion":created["configVersion"],"expectedFingerprint":created["configFingerprint"]})).unwrap();
    let raw=raw_tool_run(&core,"native-role-update");
    assert!(core.call("model.runs.proposal.apply",json!({"workspaceId":started["workspaceId"],"id":started["id"],"expectedRevision":2,"proposalFingerprint":run["proposal"]["fingerprint"],"confirmed":true})).is_err());
    assert_eq!(raw_tool_run(&core,"native-role-update"),raw);
    let roles=core.call("research.roles.list",json!({})).unwrap();
    assert_eq!(roles["items"].as_array().unwrap().iter().find(|role|role["id"]==created["id"]).unwrap()["name"],"Newer independent change");
}

#[test]
fn business_role_proposal_tool_keeps_core_identity_and_requires_review_before_saving() {
    let (temp, core) = crate::test_support::core();
    let roles_before = core.call("research.roles.list", json!({})).unwrap()["items"].clone();
    let started = role_tool_run(&core, "role-tool-create");
    assert!(text(&started["target"], "id").starts_with("role-"));
    assert_eq!(started["origin"]["objectId"], started["target"]["id"]);
    let listed = core.call("business.tools.list",json!({"workspaceId":started["workspaceId"],"runId":started["id"]})).unwrap();
    let schema = &listed["tools"][0]["inputSchema"]["properties"]["proposal"];
    assert_eq!(schema["properties"]["mode"]["enum"], json!(["create"]));
    assert!(schema["properties"]["after"]["properties"].get("id").is_none());
    assert_eq!(schema["properties"]["after"]["properties"]["queryGroups"]["items"]["properties"]["minimumQueries"]["type"], "object");
    let mut proposal = role_tool_proposal();
    proposal["after"]["question"] = json!("Distinguish calibration\nfrom independent validation");
    proposal["explanation"] = json!("Synthetic contract fixture\nKeep the second paragraph; never execute a search");
    let receipt = call(&core, "role-tool-create", "submit", "business.proposal.submit", json!({"proposal":proposal})).unwrap();
    assert_eq!(receipt["state"], "completed", "{receipt}");
    assert_eq!(receipt["result"]["reviewRequired"], true);
    assert_eq!(receipt["result"]["applied"], false);
    assert_eq!(core.call("research.roles.list", json!({})).unwrap()["items"], roles_before);
    let done = finish(&core, "role-tool-create", json!({"text":"Synthetic reviewed proposal","toolTrace":[receipt.clone()]}), receipt["result"]["proposal"].clone());
    let mut apply = json!({"workspaceId":done["workspaceId"],"id":done["id"],"expectedRevision":done["revision"],"proposalFingerprint":done["proposal"]["fingerprint"],"confirmed":false});
    assert!(core.call("model.runs.proposal.apply", apply.clone()).is_err());
    apply["confirmed"] = json!(true);
    let mut foreign = apply.clone(); foreign["workspaceId"] = json!("foreign-workspace");
    assert!(core.call("model.runs.proposal.apply", foreign).is_err());
    let applied = core.call("model.runs.proposal.apply", apply.clone()).unwrap();
    assert_eq!(applied["object"]["id"], started["target"]["id"]);
    assert_eq!(applied["object"]["question"], proposal["after"]["question"]);
    assert_eq!(applied["object"]["sourceSchedule"]["registered"], false);
    assert_eq!(applied["object"]["sourceSchedule"]["status"], "PAUSED");
    assert_eq!(core.call("model.runs.proposal.apply", apply).unwrap()["reused"], true);
    assert!(core.call("tasks.list",json!({})).unwrap()["items"].as_array().unwrap().is_empty());
    let saved = core.call("research.roles.list", json!({})).unwrap()["items"].clone();
    assert_eq!(saved.as_array().unwrap().len(), roles_before.as_array().unwrap().len() + 1);
    for original in roles_before.as_array().unwrap() {
        assert_eq!(saved.as_array().unwrap().iter().find(|role| role["id"] == original["id"]), Some(original));
    }
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let restored = reopened.call("research.roles.list", json!({})).unwrap();
    assert_eq!(restored["items"], saved);
    let role = restored["items"].as_array().unwrap().iter().find(|role| role["id"] == started["target"]["id"]).unwrap();
    assert_eq!(role["queryGroups"][0]["id"], "core");
}

#[test]
fn business_role_workflow_proposal_submit_review_save_reopen_keeps_all_eight_fields() {
    let (temp, core) = crate::test_support::core();
    let source = temp.path().join("synthetic-profile.md");
    std::fs::write(&source, "Synthetic source; do not modify.").unwrap();
    let original_roles = core.call("research.roles.list", json!({})).unwrap()["items"].clone();
    let started = role_tool_run(&core, "workflow-role-create");
    let listed = core.call("business.tools.list", json!({"workspaceId":started["workspaceId"],"runId":started["id"]})).unwrap();
    let schema = &listed["tools"][0]["inputSchema"]["properties"]["proposal"];
    let keys = ["instructions", "generation", "generationByAgent", "workflowInputs", "specialRules", "calendarYears", "earlyPaperExceptions", "researchFitPolicy"];
    for key in keys {
        assert!(schema["properties"]["after"]["properties"][key].is_object(), "missing schema: {key}");
    }
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["properties"]["after"]["properties"]["specialRules"]["additionalProperties"], false);
    assert!(schema["properties"]["after"]["properties"]["specialRules"]["properties"].get("workflowInputs").is_none());
    let mut proposal = role_tool_proposal();
    let fields = json!({
        "instructions":"Synthetic workflow instructions\nKeep the final line.",
        "generation":{"model":"sol","reasoningEffort":"max","timeoutSeconds":90,"temperature":0,"maxTokens":4000},
        "generationByAgent":{"codex":{"model":"sol","reasoningEffort":"max"},"claude-code":{"model":null,"reasoningEffort":null}},
        "workflowInputs":[{"id":"profile","label":"Synthetic profile","kind":"profile","path":source,"required":true,"lineStart":1,"lineEnd":1}],
        "specialRules":{"boundaries":["Synthetic scope"],"calendarYears":7,"researchFitPolicy":{"mode":"configured"},"generation":{"model":null}},
        "calendarYears":7,"earlyPaperExceptions":[{"doi":"10.9999/synthetic-method","reason":"Synthetic early method value"}],
        "researchFitPolicy":{"mode":"configured"}
    });
    for (key, value) in fields.as_object().unwrap() { proposal["after"][key] = value.clone(); }
    let receipt = call(&core, "workflow-role-create", "submit-workflow", "business.proposal.submit", json!({"proposal":proposal})).unwrap();
    assert_eq!(receipt["state"], "completed", "{receipt}");
    assert_eq!(receipt["result"]["applied"], false);
    assert_eq!(core.call("research.roles.list", json!({})).unwrap()["items"], original_roles);
    let done = finish(&core, "workflow-role-create", json!({"text":"Synthetic reviewed workflow proposal","toolTrace":[receipt.clone()]}), receipt["result"]["proposal"].clone());
    let reviewed = core.call("model.runs.get", json!({"id":done["id"],"workspaceId":done["workspaceId"]})).unwrap()["run"].clone();
    for key in keys { assert_eq!(reviewed["proposal"]["after"][key], fields[key], "review lost {key}"); }
    assert!(reviewed["proposal"]["before"].is_null());
    let mut args = json!({"workspaceId":done["workspaceId"],"id":done["id"],"expectedRevision":done["revision"],"proposalFingerprint":done["proposal"]["fingerprint"],"confirmed":false});
    assert!(core.call("model.runs.proposal.apply", args.clone()).is_err());
    args["confirmed"] = json!(true);
    let saved = core.call("model.runs.proposal.apply", args).unwrap()["object"].clone();
    for key in keys { assert_eq!(saved[key], fields[key], "save lost {key}"); }
    assert_eq!(saved["id"], started["target"]["id"]);
    assert_eq!(saved["sourceSchedule"]["registered"], false);
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "Synthetic source; do not modify.");
    assert!(core.call("tasks.list", json!({})).unwrap()["items"].as_array().unwrap().is_empty());
    let saved_id = saved["id"].clone();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let restored = reopened.call("research.roles.list", json!({})).unwrap()["items"].clone();
    let role = restored.as_array().unwrap().iter().find(|role| role["id"] == saved_id).unwrap();
    for key in keys { assert_eq!(role[key], fields[key], "reopen lost {key}"); }
    for original in original_roles.as_array().unwrap() {
        assert_eq!(restored.as_array().unwrap().iter().find(|role| role["id"] == original["id"]), Some(original));
    }
    let workspace = crate::workspace_id(&reopened.root);
    let origin = json!({"module":"discovery","objectId":role["id"]});
    let updated_run = reopened.call("model.runs.begin", json!({"id":"workflow-role-update","workspaceId":workspace,"origin":origin,
        "purpose":"Synthetic workflow update; no inference", "target":{"kind":"research-role","mode":"update","id":role["id"],"expectedVersion":role["configVersion"],"expectedUpdatedAt":role["updatedAt"],"expectedFingerprint":role["configFingerprint"]},
        "request":{"prompt":"Update public workflow fields","route":{"kind":"agent"},"businessTools":{"formatVersion":1,"workspaceId":workspace,"origin":origin,"toolIds":["business.proposal.submit"],"allowNetwork":false,"maxCalls":5}}})).unwrap()["run"].clone();
    let mut changed = fields.clone();
    changed["instructions"] = json!("Updated synthetic instructions");
    changed["generation"]["model"] = Value::Null;
    changed["calendarYears"] = json!(8);
    let receipt = call(&reopened, "workflow-role-update", "update", "business.proposal.submit", json!({"proposal":{"kind":"research-role","mode":"update","after":changed}})).unwrap();
    assert_eq!(receipt["state"], "completed", "{receipt}");
    let done = finish(&reopened, text(&updated_run, "id"), json!({"text":"Synthetic updated workflow","toolTrace":[receipt.clone()]}), receipt["result"]["proposal"].clone());
    assert_eq!(done["proposal"]["before"], *role);
    let updated = reopened.call("model.runs.proposal.apply", json!({"id":done["id"],"workspaceId":workspace,"expectedRevision":done["revision"],"proposalFingerprint":done["proposal"]["fingerprint"],"confirmed":true})).unwrap()["object"].clone();
    for key in keys { assert_eq!(updated[key], changed[key], "update lost {key}"); }
    assert_eq!(updated["configVersion"], role["configVersion"].as_u64().unwrap() + 1);
    let history = reopened.call("research.roles.history", json!({"id":role["id"]})).unwrap();
    for key in keys { assert_eq!(history["items"][0]["configuration"][key], fields[key], "history lost {key}"); }
}

#[test]
fn business_role_workflow_proposals_reject_invalid_values_and_protected_nested_fields() {
    let (_temp, core) = crate::test_support::core();
    let original = core.call("research.roles.list", json!({})).unwrap()["items"].clone();
    let mut invalid = vec![
        json!({"instructions":5}), json!({"calendarYears":0}), json!({"researchFitPolicy":{"mode":"legacy"}}),
        json!({"researchFitPolicy":{"mode":"configured","connectionId":"foreign"}}),
        json!({"generation":{"connectionId":"foreign"}}), json!({"generation":{"model":"sk-synthetic"}}),
        json!({"generation":{"timeoutSeconds":4}}), json!({"generation":{"temperature":3}}), json!({"generation":{"maxTokens":0}}),
        json!({"generationByAgent":{"other":{"model":"m"}}}), json!({"generationByAgent":{"codex":{"adapter":"acp"}}}),
        json!({"workflowInputs":[{"id":"source","kind":"profile","path":"relative.md"}]}),
        json!({"workflowInputs":[{"id":"source","kind":"profile","path":"C:/isolated/source.md","sha256":"invented"}]}),
        json!({"workflowInputs":[{"id":"source","kind":"profile","path":"C:/isolated/source.md","lineStart":2}]}),
        json!({"earlyPaperExceptions":[{"doi":"10.9999/synthetic","reason":""}]}),
        json!({"earlyPaperExceptions":[{"title":"Synthetic","reason":"method","imported":true}]}),
        json!({"specialRules":{"calendarYears":0}}), json!({"specialRules":{"maxSourceRequests":0}}),
    ];
    for key in ["id", "origin", "configVersion", "status", "sourceSchedule", "track", "specialRules", "workflowInputs", "sourceWorkspace", "diaryPath", "localResources", "route", "connectionId"] {
        let mut rules = json!({});
        rules[key] = json!("changed");
        invalid.push(json!({"specialRules":rules}));
    }
    for (index, fields) in invalid.into_iter().enumerate() {
        let run_id = format!("workflow-invalid-{index}");
        role_tool_run(&core, &run_id);
        let mut proposal = role_tool_proposal();
        for (key, value) in fields.as_object().unwrap() { proposal["after"][key] = value.clone(); }
        if let Ok(receipt) = call(&core, &run_id, "invalid", "business.proposal.submit", json!({"proposal":proposal})) {
            assert_eq!(receipt["state"], "failed", "invalid workflow accepted: {fields} {receipt}");
        }
    }
    role_tool_run(&core, "workflow-source-compatibility");
    let mut proposal = role_tool_proposal();
    proposal["sourceCompatibility"] = json!({"validated":true});
    assert!(call(&core, "workflow-source-compatibility", "compatibility", "business.proposal.submit", json!({"proposal":proposal})).is_err());
    let done = finish(&core, "workflow-source-compatibility", json!({"text":"Synthetic raw rejected proposal"}), proposal);
    assert!(done["proposal"].is_null());
    assert!(text(&done["result"], "proposalError").contains("来源兼容性"));
    assert_eq!(core.call("research.roles.list", json!({})).unwrap()["items"], original);
}

#[test]
fn business_role_proposal_schema_names_nested_fields_and_preserves_budget_guards() {
    let (_temp, core) = crate::test_support::core();
    let started = role_tool_run(&core, "role-tool-invalid");
    let valid = role_tool_proposal();
    let mut missing_group = valid.clone(); missing_group["after"]["queryGroups"][0].as_object_mut().unwrap().remove("id");
    let problem = call(&core, "role-tool-invalid", "missing-group-id", "business.proposal.submit", json!({"proposal":missing_group})).unwrap_err();
    assert!(problem.contains("queryGroups: [0]") && problem.contains("id"), "{problem}");
    let mut missing_budget = valid.clone(); missing_budget["after"]["queryGroups"][0].as_object_mut().unwrap().remove("minimumQueries");
    assert!(call(&core, "role-tool-invalid", "missing-budget", "business.proposal.submit", json!({"proposal":missing_budget})).unwrap_err().contains("minimumQueries"));
    for (index, budget) in [json!(0), json!({"OpenAlex":0}), json!({"OpenAlex":-1,"Crossref":0})].into_iter().enumerate() {
        let mut proposal = valid.clone(); proposal["after"]["queryGroups"][0]["minimumQueries"] = budget;
        assert!(call(&core, "role-tool-invalid", &format!("budget-shape-{index}"), "business.proposal.submit", json!({"proposal":proposal})).unwrap_err().contains("minimumQueries"));
    }
    for (index, budget) in [0, 201].into_iter().enumerate() {
        let mut proposal = valid.clone(); proposal["after"]["maxSourceRequests"] = json!(budget);
        assert!(call(&core, "role-tool-invalid", &format!("source-budget-{index}"), "business.proposal.submit", json!({"proposal":proposal})).unwrap_err().contains("maxSourceRequests"));
    }
    let mut injected = valid.clone(); injected["after"]["id"] = started["target"]["id"].clone();
    assert!(call(&core, "role-tool-invalid", "role-id-injection", "business.proposal.submit", json!({"proposal":injected})).is_err());
    assert!(core.call("business.tools.call",json!({"workspaceId":"foreign-workspace","runId":started["id"],"callId":"foreign","toolId":"business.proposal.submit","arguments":{"proposal":valid}})).is_err());
    assert!(core.call("business.tools.trace",json!({"workspaceId":started["workspaceId"],"runId":started["id"]})).unwrap()["toolTrace"].as_array().unwrap().is_empty());
    let mut excessive = valid.clone(); excessive["after"]["queryGroups"][0]["minimumQueries"]["OpenAlex"] = json!(2);
    let receipt = call(&core, "role-tool-invalid", "too-many-queries", "business.proposal.submit", json!({"proposal":excessive})).unwrap();
    assert_eq!(receipt["state"], "failed");
    assert!(text(&receipt["error"], "message").contains("不能超过关键词数"));
    let mut duplicate = valid.clone(); let group = duplicate["after"]["queryGroups"][0].clone(); duplicate["after"]["queryGroups"].as_array_mut().unwrap().push(group);
    let receipt = call(&core, "role-tool-invalid", "duplicate-group", "business.proposal.submit", json!({"proposal":duplicate})).unwrap();
    assert_eq!(receipt["state"], "failed");
    assert!(text(&receipt["error"], "message").contains("检索组标识重复"));
    for budget in [1, 200] {
        let mut proposal = valid.clone(); proposal["after"]["maxSourceRequests"] = json!(budget);
        let receipt = call(&core, "role-tool-invalid", &format!("valid-source-budget-{budget}"), "business.proposal.submit", json!({"proposal":proposal})).unwrap();
        assert_eq!(receipt["state"], "completed", "{receipt}");
    }
}

#[test]
fn business_role_proposal_update_accepts_partial_changes_and_keeps_frozen_identity() {
    let (_temp, core) = crate::test_support::core();
    let original = core.call("research.roles.list", json!({})).unwrap()["items"][0].clone();
    let workspace = crate::workspace_id(&core.root);
    let origin = json!({"module":"discovery","objectId":original["id"]});
    let started = core.call("model.runs.begin", json!({"id":"role-tool-update","workspaceId":workspace,"origin":origin,
        "purpose":"Partial reviewed role update; no model or network request",
        "target":{"kind":"research-role","mode":"update","id":original["id"],"expectedVersion":original["configVersion"],"expectedUpdatedAt":original["updatedAt"],"expectedFingerprint":original["configFingerprint"]},
        "request":{"prompt":"Update only the role name","route":{"kind":"agent"},"businessTools":{"formatVersion":1,"workspaceId":workspace,"origin":origin,"toolIds":["business.proposal.submit"],"allowNetwork":false,"maxCalls":5}}})).unwrap()["run"].clone();
    let listed = core.call("business.tools.list", json!({"workspaceId":workspace,"runId":started["id"]})).unwrap();
    let schema = &listed["tools"][0]["inputSchema"]["properties"]["proposal"];
    assert_eq!(schema["properties"]["mode"]["enum"], json!(["update"]));
    assert_eq!(schema["properties"]["after"]["required"], json!([]));
    let receipt = call(&core, "role-tool-update", "partial-update", "business.proposal.submit", json!({"proposal":{"kind":"research-role","mode":"update","after":{"name":"Reviewed partial update"}}})).unwrap();
    assert_eq!(receipt["state"], "completed", "{receipt}");
    let done = finish(&core, "role-tool-update", json!({"text":"Synthetic partial update","toolTrace":[receipt.clone()]}), receipt["result"]["proposal"].clone());
    let applied = core.call("model.runs.proposal.apply", json!({"workspaceId":workspace,"id":done["id"],"expectedRevision":done["revision"],"proposalFingerprint":done["proposal"]["fingerprint"],"confirmed":true})).unwrap();
    assert_eq!(applied["object"]["id"], original["id"]);
    assert_eq!(applied["object"]["name"], "Reviewed partial update");
    assert_eq!(applied["object"]["queryGroups"], original["queryGroups"]);
    assert_eq!(applied["object"]["maxSourceRequests"], original["maxSourceRequests"]);
}

#[test]
fn business_tools_read_real_note_project_and_skill_versions_without_modifying_them() {
    let (_temp,core)=crate::test_support::core();
    let note=core.call("notes.save",json!({"title":"Tool note","content":"Retained original"})).unwrap()["note"].clone();
    let project=core.call("projects.save",json!({"name":"Tool project"})).unwrap();
    let skill=core.call("skills.list",json!({})).unwrap()["items"][0].clone();
    for (kind,record,module) in [("note",note,"notes"),("project",project,"projects"),("skill",skill,"skills")] {
        let run_id=format!("read-{kind}");
        let mut guard=json!({"kind":kind,"id":record["id"]});
        if kind=="skill"{guard["expectedVersion"]=record["revision"].clone();guard["expectedFingerprint"]=record["treeHash"].clone();}else{guard["expectedUpdatedAt"]=record["updatedAt"].clone();}
        begin(&core,&run_id,json!({"module":module,"objectId":record["id"]}),json!(["business.object.read"]),guard.clone(),json!([]));
        let receipt=call(&core,&run_id,"read","business.object.read",json!({"kind":kind,"id":record["id"]})).unwrap();
        assert_eq!(receipt["state"],"completed");assert_eq!(receipt["result"]["object"],record);
        assert_eq!(receipt_valid(&receipt),Ok(()));
        let repeated=call(&core,&run_id,"read","business.object.read",json!({"kind":kind,"id":record["id"]})).unwrap();assert_eq!(repeated,receipt);
        assert!(call(&core,&run_id,"read","business.object.read",json!({"kind":kind,"id":"another"})).is_err());
        let trace=core.call("business.tools.trace",json!({"workspaceId":crate::workspace_id(&core.root),"runId":run_id})).unwrap();assert_eq!(trace["toolTrace"].as_array().unwrap().len(),1);
    }
}

#[test]
fn business_library_and_evidence_search_filter_authorized_papers_before_returning_results() {
    let (_temp,core)=crate::test_support::core();
    let allowed=core.save_paper(json!({"id":"allowed-paper","key":"ALLOW001","title":"Scope token authorized"})).unwrap();
    let foreign=core.save_paper(json!({"id":"foreign-paper","key":"FOREIGN1","title":"Scope token foreign"})).unwrap();
    for paper in [&allowed,&foreign] {
        core.db.lock().unwrap().execute("INSERT INTO chunks(id,paper_id,text,source,fingerprint) VALUES(?1,?2,'scope token text','fixture','fixture')",params![format!("chunk-{}",text(paper,"id")),text(paper,"id")]).unwrap();
    }
    begin(&core,"paper-scope",json!({"module":"reader"}),json!(["research.library.search","research.evidence.search","research.mineru.read"]),Value::Null,json!([allowed["id"]]));
    for tool in ["research.library.search","research.evidence.search"] {
        let receipt=call(&core,"paper-scope",tool.replace('.',"_").as_str(),tool,json!({"query":"scope token","limit":1})).unwrap();
        assert_eq!(receipt["state"],"completed");let items=receipt["result"]["items"].as_array().unwrap();assert_eq!(items.len(),1);
        assert!(items.iter().all(|item|item["id"]==allowed["id"]||item["paperId"]==allowed["id"]));
        assert!(!receipt["result"].to_string().contains(text(&foreign,"id")));
    }
    let denied=call(&core,"paper-scope","foreign","research.mineru.read",json!({"paperId":foreign["id"]})).unwrap();assert_eq!(denied["state"],"failed");
}

#[test]
fn business_public_search_rejects_unscoped_local_channel_and_keeps_selected_library_reads() {
    let (_temp,core)=crate::test_support::core();
    let allowed=core.save_paper(json!({"id":"allowed-search","key":"ALLOW001","title":"Scope token authorized"})).unwrap();
    let foreign=core.save_paper(json!({"id":"foreign-search","key":"FOREIGN1","title":"Scope token foreign"})).unwrap();
    let workspace=crate::workspace_id(&core.root);
    let origin=json!({"module":"reader"});
    core.call("model.runs.begin",json!({"id":"public-search-scope","workspaceId":workspace,"origin":origin,"purpose":"Public search scope fixture","request":{"prompt":"Read selected public data","route":{"kind":"agent"},"businessTools":{"formatVersion":1,"workspaceId":workspace,"origin":origin,"toolIds":["research.search","research.library.search"],"paperIds":[allowed["id"]],"allowNetwork":true,"maxCalls":5}}})).unwrap();
    assert!(call(&core,"public-search-scope","unscoped-local","research.search",json!({"query":"scope token","channels":["local"]})).is_err());
    assert!(core.call("business.tools.trace",json!({"workspaceId":workspace,"runId":"public-search-scope"})).unwrap()["toolTrace"].as_array().unwrap().is_empty());
    let scoped=call(&core,"public-search-scope","selected","research.library.search",json!({"query":"scope token"})).unwrap();
    assert_eq!(scoped["state"],"completed");
    assert_eq!(scoped["result"]["items"].as_array().unwrap().len(),1);
    assert_eq!(scoped["result"]["items"][0]["id"],allowed["id"]);
    assert!(!scoped["result"].to_string().contains(text(&foreign,"id")));
    let manual=core.call("research.search.call",json!({"query":"scope token","channels":["local"],"maxRequests":1})).unwrap();
    assert_eq!(manual["items"].as_array().unwrap().len(),2);
}

#[test]
fn business_tools_refuse_foreign_workspace_unknown_tool_and_network_grant_before_execution() {
    let (_temp,core)=crate::test_support::core();
    let run=begin(&core,"local-grant",json!({"module":"skills","objectId":"skill-discovery"}),json!(["business.skill.list"]),Value::Null,json!([]));
    assert!(call(&core,"local-grant","network","skill.repository.search",json!({"query":"example"})).is_err());
    assert!(call(&core,"local-grant","unknown","notes.save",json!({})).is_err());
    assert!(core.call("business.tools.call",json!({"workspaceId":"foreign","runId":run["id"],"callId":"x","toolId":"business.skill.list","arguments":{}})).is_err());
    assert!(core.call("business.tools.trace",json!({"workspaceId":run["workspaceId"],"runId":run["id"]})).unwrap()["toolTrace"].as_array().unwrap().is_empty());
}

#[test]
fn business_receipts_survive_finish_and_reopen_and_cannot_be_forged_in_model_results() {
    let (temp,core)=crate::test_support::core();begin(&core,"durable-tools",json!({"module":"skills","objectId":"skill-discovery"}),json!(["business.skill.list"]),Value::Null,json!([]));
    let receipt=call(&core,"durable-tools","list","business.skill.list",json!({})).unwrap();
    let mut forged=receipt.clone();forged["result"]=json!({"items":["invented"]});
    assert!(core.call("model.runs.finish",json!({"id":"durable-tools","workspaceId":crate::workspace_id(&core.root),"expectedRevision":1,"state":"completed","result":{"text":"answer","toolTrace":[forged]}})).is_err());
    let run=finish(&core,"durable-tools",json!({"text":"answer","toolTrace":[receipt]}),Value::Null);
    assert_eq!(run["result"]["toolTrace"],run["toolTrace"]);
    assert!(call(&core,"durable-tools","late","business.skill.list",json!({})).is_err());
    drop(core);let reopened=Core::open(temp.path()).unwrap();
    let restored=reopened.call("model.runs.get",json!({"id":"durable-tools","workspaceId":crate::workspace_id(&reopened.root)})).unwrap()["run"].clone();assert_eq!(restored["toolTrace"],run["toolTrace"]);
}

#[test]
fn business_artifacts_downgrade_unproven_sources_and_keep_frozen_evidence_proof() {
    let (_temp,core)=crate::test_support::core();
    let workspace=crate::workspace_id(&core.root);let origin=json!({"module":"notes"});
    core.call("model.runs.begin",json!({"id":"artifact-proof","workspaceId":workspace,"origin":origin,"purpose":"Artifact proof fixture","request":{"prompt":"Read supplied evidence","route":{"kind":"agent"},"context":{"items":[{"reference":"E1","quote":"Actual supplied quote"}]}}})).unwrap();
    let artifact=json!({"formatVersion":1,"kind":"report","workspaceId":workspace,"runId":"artifact-proof","origin":origin,"data":{"text":"answer"},"sources":[{"id":"E1","verification":"retrieved"},{"id":"invented","url":"https://example.org/not-retrieved","verification":"retrieved"}]});
    let run=finish(&core,"artifact-proof",json!({"text":"answer","artifacts":[artifact]}),Value::Null);
    assert_eq!(run["result"]["artifacts"][0]["sources"][0]["verification"],"retrieved");assert_eq!(run["result"]["artifacts"][0]["sources"][1]["verification"],"unverified");
}

#[test]
fn business_candidate_file_read_requires_actual_same_run_inspection_before_network() {
    let (_temp,core)=crate::test_support::core();let run=json!({"id":"run","toolTrace":[]});
    assert!(github_read(&json!({"repository":"owner/repo","skillPath":"","revision":"a".repeat(40),"path":"SKILL.md"}),&run).unwrap_err().contains("本任务检查"));
    assert_eq!(candidate_metadata("---\nname: actual\ndescription: Actual description\nversion: '1.2'\n---\nbody")["version"],"1.2");
    assert_eq!(candidate_metadata("body without frontmatter")["status"],"unknown");
    drop(core);
}

#[test]
fn business_task_read_descriptor_names_current_model_and_preserves_scope() {
    let (_temp, core) = crate::test_support::core();
    let started = begin(&core, "descriptor-current-model", json!({"module":"research","objectId":"evidence-matrix"}), json!(["business.task.read"]), Value::Null, json!([]));
    let listed = core.call("business.tools.list", json!({"workspaceId":started["workspaceId"],"runId":started["id"]})).unwrap();
    let spec = &listed["tools"][0];
    assert!(text(spec, "description").contains("\"kind\":\"model\""));
    assert!(text(spec, "description").contains("\"id\":\"descriptor-current-model\""));
    let original = definitions().into_iter().find(|tool| tool["id"] == "business.task.read").unwrap();
    assert_eq!(spec["inputSchema"], original["inputSchema"]);
    assert_eq!(spec["inputSchema"]["properties"]["kind"]["enum"], json!(["model","automation","context-analysis","journal-club"]));
    let receipt = call(&core, "descriptor-current-model", "current-model", "business.task.read", json!({"kind":"model","id":started["id"]})).unwrap();
    assert_eq!(receipt["state"], "completed", "{receipt}");
    assert_eq!(receipt["result"]["run"]["id"], started["id"]);
    assert_eq!(receipt["result"]["run"]["workspaceId"], started["workspaceId"]);
    for (call_id, task_id) in [("foreign-model", "foreign-run"), ("unsupported-alias", "current")] {
        let refused = call(&core, "descriptor-current-model", call_id, "business.task.read", json!({"kind":"model","id":task_id})).unwrap();
        assert_eq!(refused["state"], "failed", "{refused}");
        assert!(text(&refused["error"], "message").contains("只能查询当前任务"));
    }
}

#[test]
fn business_task_read_forwards_workspace_to_real_context_and_journal_records() {
    let (_temp,core)=crate::test_support::core();
    let workspace=crate::workspace_id(&core.root);
    let paper=core.save_paper(json!({"id":"task-read-paper","key":"TASKREAD","title":"Task read fixture","abstract":"实际摘要用于分析与汇报测试。"})).unwrap();
    let prepared=core.call("context-analysis.prepare",json!({"workspaceId":workspace,"scope":{"kind":"selection"},"selection":{"paperTitle":"Synthetic selection","segments":[{"page":1,"quote":"实际选中原文用于任务读取测试。"}],"quote":"实际选中原文用于任务读取测试。"},"question":"分析实际选中资料","maxStepCharacters":2000})).unwrap()["prepared"].clone();
    let analysis=core.call("context-analysis.run.start",json!({"workspaceId":workspace,"id":"tool-analysis","origin":{"module":"agent","objectId":"task-entry"},"prepared":prepared,"route":{"kind":"agent","agentKind":"codex","adapter":"app-server","backendInstance":"fixture"},"cwd":core.root,"cwdAudit":{"requestedCwd":core.root,"cwd":core.root,"cwdSource":"fixture"},"generation":{"model":"fixture-model"},"generationSelection":{"modelMode":"explicit","model":"fixture-model"},"configurationSource":"fixture"})).unwrap()["run"].clone();
    let prepared=core.call("journal-club.prepare",json!({"workspaceId":workspace,"papers":[{"paperId":paper["id"],"metadataOnly":true}],"focus":"读取实际摘要"})).unwrap()["prepared"].clone();
    let club=core.call("journal-club.run.start",json!({"workspaceId":workspace,"id":"tool-club","prepared":prepared,"cwd":core.root,"cwdAudit":{"requestedCwd":core.root,"cwd":core.root,"cwdSource":"fixture"},"generation":{"model":"fixture-model"},"generationSelection":{"model":"fixture-model"},"configurationSource":"fixture","route":{"kind":"agent","agentKind":"codex","adapter":"app-server"}})).unwrap()["run"].clone();
    for (kind,record) in [("context-analysis",analysis),("journal-club",club)] {
        let run_id=format!("read-task-{kind}");
        begin(&core,&run_id,json!({"module":kind,"objectId":record["id"]}),json!(["business.task.read"]),json!({"kind":kind,"id":record["id"],"expectedUpdatedAt":record["updatedAt"],"expectedVersion":record["revision"]}),json!([]));
        let result=call(&core,&run_id,"read-task","business.task.read",json!({"kind":kind,"id":record["id"]})).unwrap();
        assert_eq!(result["state"],"completed","{result}");assert_eq!(result["result"]["run"]["workspaceId"],workspace);assert_eq!(result["result"]["run"]["id"],record["id"]);
        assert_eq!(call(&core,&run_id,"foreign-task","business.task.read",json!({"kind":kind,"id":"foreign-run"})).unwrap()["state"],"failed");
    }
}

#[test]
fn business_project_retrieval_preserves_selected_sources_and_refuses_widened_grants() {
    let (_temp,core)=crate::test_support::core();let workspace=crate::workspace_id(&core.root);
    let inside=core.call("notes.save",json!({"title":"Allowed note","content":"calibration selected actual source"})).unwrap()["note"].clone();
    let excluded=core.call("notes.save",json!({"title":"Excluded note","content":"calibration FORBIDDEN-UNSELECTED"})).unwrap()["note"].clone();
    let project=core.call("projects.save",json!({"name":"Selected project","noteIds":[inside["id"],excluded["id"]]})).unwrap();
    let origin=json!({"module":"projects","objectId":project["id"],"projectId":project["id"]});
    let scope=json!({"kind":"project","projectId":project["id"],"mode":"selected","selected":{"noteIds":[inside["id"]]}});
    let bundle=core.call("context.project.build",json!({"projectId":project["id"],"question":"calibration","scope":scope})).unwrap();
    let tools=json!({"formatVersion":1,"workspaceId":workspace,"origin":origin,"toolIds":["business.project.context"],"projectId":project["id"],"projectScope":scope,"paperIds":[],"allowNetwork":false,"maxCalls":5});
    core.call("model.runs.begin",json!({"id":"selected-project-tools","workspaceId":workspace,"origin":origin,"purpose":"Selected project tool fixture","request":{"prompt":"Read selected sources","route":{"kind":"agent"},"context":bundle,"contextQuestion":"calibration","businessTools":tools}})).unwrap();
    let result=call(&core,"selected-project-tools","selected","business.project.context",json!({"projectId":project["id"],"query":"calibration"})).unwrap();
    assert_eq!(result["state"],"completed","{result}");assert!(!result["result"].to_string().contains("FORBIDDEN-UNSELECTED"));assert_eq!(result["result"]["scope"]["mode"],"selected");
    let mut widened=tools;widened["projectScope"]["mode"]=json!("auto");
    assert!(crate::business_tools::validate_scope(&widened,&workspace,&origin).unwrap_err().contains("明确来源"));
    core.call("notes.save",json!({"id":inside["id"],"title":"Allowed note","content":"changed source"})).unwrap();
    assert_eq!(call(&core,"selected-project-tools","changed","business.project.context",json!({"projectId":project["id"],"query":"changed"})).unwrap()["state"],"failed");
}
