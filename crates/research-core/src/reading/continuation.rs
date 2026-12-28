//! Bounded navigation summaries live beside the complete, unmodified reading journal.
use super::*;

const SUMMARY_CHARACTERS: usize = 8_000;
const INPUT_CHARACTERS: usize = 24_000;
const MAX_MESSAGE_REFS: usize = 128;

fn source_key(value: &Value) -> String {
    hash(json!([value["workspaceId"],value["libraryIdentity"],value["libraryScope"],value["paperId"],value["itemKey"],value["attachmentKey"],value["sourceId"],value["contentSha256"],value["extractionMethod"],value["extractionVersion"],value["extractionFingerprint"],value["version"]]).to_string().as_bytes())
}

fn source_refs(session: &Value) -> Vec<Value> {
    session["latestSources"].as_array().or_else(|| session["sources"].as_array())
        .into_iter().flatten().take(128).map(|source| {
            let mut value = json!({});
            for key in ["workspaceId", "libraryIdentity", "libraryScope", "paperId", "itemKey", "attachmentKey", "sourceId", "contentSha256", "extractionMethod", "extractionFingerprint", "extractionVersion", "version", "page", "pageLinkable"] {
                if let Some(field) = source.get(key) { value[key] = field.clone(); }
            }
            value
        }).collect()
}

fn message_ref(message: &Value) -> Value {
    json!({"messageId":message["id"],"attemptId":message["attemptId"],"ordinal":message["ordinal"],"role":message["role"],"contentSha256":hash(text(message,"text").as_bytes())})
}

fn input_for(session: &Value, messages: &[Value]) -> Value {
    // Preserve early decisions and the newest discussion. The omitted middle is explicit.
    let usable: Vec<&Value> = messages.iter().filter(|message| !text(message,"text").trim().is_empty()
        && (text(message,"role") != "assistant" || text(message,"status") == "completed")).collect();
    let mut selected: Vec<&Value> = Vec::new();
    let mut remaining = INPUT_CHARACTERS;
    for message in usable.iter().take(8) {
        let count = text(message,"text").chars().count();
        if count <= remaining.min(8_000) { selected.push(message); remaining -= count; }
    }
    for message in usable.iter().rev() {
        if selected.len() >= MAX_MESSAGE_REFS { break; }
        if selected.iter().any(|old| old["id"] == message["id"]) { continue; }
        let count = text(message,"text").chars().count();
        if count <= remaining { selected.push(message); remaining -= count; }
    }
    selected.sort_by_key(|message| message["ordinal"].as_i64().unwrap_or(0));
    let refs: Vec<Value> = selected.iter().map(|message| message_ref(message)).collect();
    let input: Vec<Value> = selected.iter().map(|message| json!({"id":message["id"],"attemptId":message["attemptId"],"role":message["role"],"text":message["text"]})).collect();
    let sources = source_refs(session);
    let source_total=session["latestSources"].as_array().or_else(||session["sources"].as_array()).map_or(0,Vec::len);
    let fingerprint = hash(json!({"messageRefs":refs,"sourceRefs":sources,"scope":session["scope"]}).to_string().as_bytes());
    json!({"formatVersion":1,"sessionId":session["id"],"workspaceId":session["workspaceId"],"expectedRevision":session["revision"],
        "inputFingerprint":fingerprint,"scopeFingerprint":hash(session["scope"].to_string().as_bytes()),"messageRefs":refs,"sourceRefs":sources,
        "messages":input,"coverage":{"included":selected.len(),"omitted":messages.len()-selected.len(),"characters":INPUT_CHARACTERS-remaining,"maxCharacters":INPUT_CHARACTERS,"sourceIncluded":sources.len(),"sourceOmitted":source_total-sources.len()},
        "expectedSummaryVersion":session["continuation"]["version"].as_u64().unwrap_or(0)})
}

fn check_active(record: &Value, session: &Value) -> CoreResult<()> {
    if record["scopeFingerprint"] != hash(session["scope"].to_string().as_bytes()) {
        return Err("续接资料范围已变化，请重新准备摘要；原摘要和讨论仍保留。".into());
    }
    let mut expected:Vec<String> = record["sourceRefs"].as_array().into_iter().flatten().map(source_key).collect();
    let mut current:Vec<String> = source_refs(session).iter().map(source_key).collect();
    expected.sort();current.sort();
    if expected != current {
        return Err("续接来源版本已变化，请重新核验受影响资料；原摘要和讨论仍保留。".into());
    }
    Ok(())
}

pub(super) fn check_request(session: &Value, sources: &Value) -> CoreResult<()> {
    let active=&session["continuationActive"];
    let summary=&session["continuation"];
    if matches!(text(active,"status"),"prepared"|"confirmed") && active["summaryId"] == summary["id"] && active["summaryVersion"] == summary["version"] {
        let mut current=session.clone();
        current["latestSources"]=sources.clone();
        check_active(summary,&current)?;
    }
    Ok(())
}

impl Core {
    pub(super) fn reading_continuation_native_save(&self,args:&Value)->CoreResult<Value> {
        let session_id=required_id(args,"sessionId")?;
        let receipt=&args["receipt"];
        let operation_id=required_id(receipt,"operationId")?;
        if !matches!(text(receipt,"status"),"requested"|"completed"|"failed"|"cancelled") || receipt.to_string().len()>32*1024 {
            return Err("原生压缩回执格式或大小无效，原讨论保留。".into());
        }
        if receipt["status"]=="completed" && (receipt["confirmation"]!="item/completed:contextCompaction" || text(receipt,"itemId").is_empty()) {
            return Err("原生压缩没有实际完成事件，不能记录为已完成。".into());
        }
        let mut db=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("原生压缩回执保存锁",error))?;
        let mut session=session_row(&tx,session_id)?;
        let conversation=crate::agent_identity::conversation(&args["conversation"]).ok_or("原生压缩回执缺少可核验的原连接身份；原回执和讨论保留。")?;
        let expected=crate::agent_identity::conversation(&session["providerConversation"])
            .or_else(||crate::agent_identity::conversation(&session["sourceConversation"]))
            .ok_or("本地讨论尚无可核验的原生线程身份，不能绑定压缩回执。")?;
        if session["continuationActive"]["status"]=="prepared" || text(&session,"providerThreadId").is_empty()
            || receipt["threadId"]!=session["providerThreadId"] || expected["threadId"]!=receipt["threadId"]
            || conversation["threadId"]!=receipt["threadId"] || expected["adapter"]!="app-server" || conversation["adapter"]!="app-server"
            || expected["agentKind"]!=conversation["agentKind"]
            || (!text(&expected,"backendInstance").is_empty() && expected["backendInstance"]!=conversation["backendInstance"]) {
            return Err("原生压缩回执的线程或连接不属于当前本地讨论；未绑定其他线程，原回执和讨论保留。".into());
        }
        let normalize_home=|value:&Value| text(value,"codexHome").replace('\\',"/").trim_end_matches('/').to_lowercase();
        if !text(&expected,"codexHome").is_empty() && !text(&conversation,"codexHome").is_empty() && normalize_home(&expected)!=normalize_home(&conversation) {
            return Err("原生压缩回执来自其他 Codex 连接，原讨论保留。".into());
        }
        let mut records=session["nativeCompactions"].as_array().cloned().unwrap_or_default();
        let mut saved=json!({"formatVersion":1,"savedAt":now(),"conversation":conversation});
        for key in ["operationId","threadId","status","confirmation","itemId","turnId","tokenUsage","error"] {
            if let Some(value)=receipt.get(key){saved[key]=value.clone();}
        }
        if let Some(old)=records.iter_mut().find(|old|old["operationId"]==operation_id) {
            if old["threadId"]!=saved["threadId"] || (old["conversation"].is_object() && old["conversation"]!=saved["conversation"]) {
                return Err("原生压缩操作身份已变化，未覆盖原回执。".into());
            }
            if old["status"]=="completed" && saved["status"]!="completed" {return Ok(json!({"session":session,"saved":true,"reused":true}));}
            *old=saved;
        } else {records.push(saved);}
        session["nativeCompactions"]=json!(records);
        store_session(&tx,&mut session)?;
        tx.commit().map_err(|error|err("原生压缩回执保存提交",error))?;
        Ok(json!({"session":session,"saved":true}))
    }

    pub(super) fn reading_continuation_prepare(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args,"sessionId")?;
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let session = session_row(&db,session_id)?;
        Ok(input_for(&session,&messages(&db,session_id)?))
    }

    pub(super) fn reading_continuation_save(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args,"sessionId")?;
        let operation_id = required_id(args,"operationId")?;
        let summary = args["text"].as_str().filter(|value| !value.trim().is_empty()).ok_or("续接摘要不能为空。")?;
        if summary.chars().count() > SUMMARY_CHARACTERS || args.to_string().len() > 64*1024 { return Err("续接摘要超过8,000 Unicode字符或64 KiB保存包，请缩小摘要；原记录保留。".into()); }
        let expected = expected_revision(args)?;
        let expected_version = args["expectedSummaryVersion"].as_u64().ok_or("续接摘要版本无效。")?;
        let kind = text(args,"kind");
        if !matches!(kind,"manual"|"model") { return Err("续接摘要生成方式无效。".into()); }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("续接摘要保存锁",error))?;
        let mut session = session_row(&tx,session_id)?;
        if session["continuation"]["operationId"] == operation_id && session["continuation"]["text"] == summary {
            return Ok(json!({"session":session,"summary":session["continuation"],"saved":true,"reused":true}));
        }
        check_revision(&session,expected)?;
        if session["continuation"]["version"].as_u64().unwrap_or(0) != expected_version { return Err("续接摘要已被其他窗口更新，请重新读取；当前编辑仍保留。".into()); }
        let input = input_for(&session,&messages(&tx,session_id)?);
        if input["inputFingerprint"] != args["inputFingerprint"] { return Err("摘要依据的消息、来源或范围已变化，请重新准备；原摘要和历史保留。".into()); }
        let mut generation = Value::Null;
        if kind == "model" {
            let run_id = required_id(args,"generationRunId")?;
            let stored: Option<String> = tx.query_row("SELECT data FROM model_runs WHERE id=?1",[run_id],|row|row.get(0)).optional().map_err(|error|err("摘要模型运行读取",error))?;
            let run: Value = serde_json::from_str(&stored.ok_or("摘要模型运行尚未保存，请只重试保存。")?).map_err(|error|err("摘要模型运行记录",error))?;
            if run["workspaceId"] != session["workspaceId"] || run["origin"]["objectId"] != session_id || run["state"] != "completed"
                || run["purpose"] != "生成续接摘要" || run["result"]["text"] != summary
                || run["request"]["contextRecord"]["continuationInputFingerprint"] != input["inputFingerprint"] {
                return Err("摘要与已保存的独立模型运行不匹配，原历史保留。".into());
            }
            generation = json!({"runId":run_id,"generation":run["result"]["generation"],"usage":run["result"]["usage"],"activity":run["result"]["activity"]});
        }
        let mut history = session["continuationHistory"].as_array().cloned().unwrap_or_default();
        if session["continuation"].is_object() { history.push(session["continuation"].clone()); }
        let record = json!({"formatVersion":1,"id":operation_id,"operationId":operation_id,"version":expected_version+1,"workspaceId":session["workspaceId"],
            "sessionId":session_id,"text":summary,"kind":kind,"createdAt":now(),"inputFingerprint":input["inputFingerprint"],"scopeFingerprint":input["scopeFingerprint"],
            "messageRefs":input["messageRefs"],"sourceRefs":input["sourceRefs"],"coverage":input["coverage"],"generation":generation,"evidenceRole":"navigation-only"});
        session["continuationHistory"] = json!(history);
        session["continuation"] = record.clone();
        store_session(&tx,&mut session)?;
        tx.commit().map_err(|error|err("续接摘要保存提交",error))?;
        Ok(json!({"session":session,"summary":record,"saved":true}))
    }

    pub(super) fn reading_continuation_activate(&self, args: &Value) -> CoreResult<Value> {
        let session_id = required_id(args,"sessionId")?;
        let operation_id = required_id(args,"operationId")?;
        if args["confirmed"] != true { return Err("请明确选择新线程续接；原生线程未变化。".into()); }
        let expected = expected_revision(args)?;
        let version = args["summaryVersion"].as_u64().ok_or("续接摘要版本无效。")?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("续接切换锁",error))?;
        let mut session = session_row(&tx,session_id)?;
        if session["continuationActive"]["operationId"] == operation_id { return Ok(json!({"session":session,"reused":true})); }
        check_revision(&session,expected)?;
        let summary = session["continuation"].clone();
        if !summary.is_object() || summary["version"] != version { return Err("请选择当前已保存的摘要版本。".into()); }
        check_active(&summary,&session)?;
        let active: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM reading_attempts WHERE session_id=?1 AND status='generating')",[session_id],|row|row.get(0)).map_err(|error|err("续接活动检查",error))?;
        if active { return Err("当前回答仍在运行，请完成或停止后切换线程。".into()); }
        let transition = json!({"formatVersion":1,"operationId":operation_id,"summaryId":summary["id"],"summaryVersion":version,"activatedAt":now(),
            "previousThreadId":session["providerThreadId"],"previousConversation":session["providerConversation"],"newConversation":null,"status":"prepared","strategy":"new-native-thread","nativeCompaction":false});
        let mut switches = session["continuationSwitches"].as_array().cloned().unwrap_or_default();
        switches.push(transition.clone());
        session["continuationSwitches"] = json!(switches);
        session["continuationActive"] = transition;
        session["providerThreadId"] = json!("");
        session["providerConversation"] = Value::Null;
        session["historyReplayRequired"] = json!(true);
        store_session(&tx,&mut session)?;
        tx.commit().map_err(|error|err("续接切换提交",error))?;
        Ok(json!({"session":session,"prepared":true,"threadCreated":false}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support;

    fn prepare_fixture(core: &Core) -> Value {
        core.call("reading.create",json!({"id":"continuation-fixture","title":"Synthetic continuation"})).unwrap();
        let db = core.db.lock().unwrap();
        for ordinal in 0..50 {
            let body = if ordinal==0 { "Decision: use fixture configuration A. Outstanding: verify equation 2.".to_string() } else {format!("Unrelated neutral discussion {ordinal}. {}","x".repeat(900))};
            store_message(&db,&json!({"id":format!("message-{ordinal}"),"sessionId":"continuation-fixture","ordinal":ordinal,"role":"user","text":body})).unwrap();
        }
        drop(db);
        core.call("reading.continuation.prepare",json!({"sessionId":"continuation-fixture"})).unwrap()
    }
    fn save_args(input: &Value) -> Value {
        json!({"sessionId":"continuation-fixture","operationId":"summary-first","expectedRevision":input["expectedRevision"],"expectedSummaryVersion":input["expectedSummaryVersion"],"inputFingerprint":input["inputFingerprint"],"kind":"manual","text":"Decision: configuration A. Outstanding: verify equation 2. Original message: message-0."})
    }
    #[test]
    fn bounded_early_decision_summary_save_reopen_and_explicit_transition() {
        let (temp,core)=test_support::core();
        let input=prepare_fixture(&core);
        assert_eq!(input["messages"][0]["id"],"message-0");
        assert!(input["coverage"]["characters"].as_u64().unwrap()<=24_000);
        assert!(input["coverage"]["omitted"].as_u64().unwrap()>0);
        let before=core.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap();
        let saved=core.call("reading.continuation.save",save_args(&input)).unwrap();
        assert_eq!(saved["summary"]["evidenceRole"],"navigation-only");
        assert_eq!(core.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap()["messages"],before["messages"]);
        assert_eq!(core.call("reading.continuation.save",save_args(&input)).unwrap()["reused"],true);
        let args=json!({"sessionId":"continuation-fixture","operationId":"switch-first","expectedRevision":saved["session"]["revision"],"summaryVersion":1,"confirmed":true});
        let switched=core.call("reading.continuation.activate",args).unwrap();
        assert_eq!(switched["session"]["continuationActive"]["status"],"prepared");
        assert_eq!(switched["threadCreated"],false);
        let backup=core.call("backup",json!({})).unwrap();
        core.call("reading.save",json!({"sessionId":"continuation-fixture","title":"Later temporary edit"})).unwrap();
        assert_eq!(core.call("backup.restore",json!({"path":backup["path"],"confirmed":true})).unwrap()["databaseRestored"],true);
        let root=core.paths.root.clone();
        drop(core);
        let reopened=Core::open(root).unwrap();
        let after=reopened.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap();
        assert_eq!(after["messages"],before["messages"]);
        assert_eq!(after["session"]["continuation"],saved["summary"]);
        drop(temp);
    }
    #[test]
    fn each_continuation_question_checks_its_actual_sources_and_scope_before_begin() {
        for state in ["prepared","confirmed"] {
            let (_temp,core)=test_support::core();prepare_fixture(&core);
            let source=json!({"paperId":"fixture-paper","sourceId":"fixture-source","contentSha256":"original-version","version":"v1","contentStatus":"current"});
            let scope=json!({"kind":"selection","page":1});
            {
                let db=core.db.lock().unwrap();let mut session=session_row(&db,"continuation-fixture").unwrap();
                session["latestSources"]=json!([source]);session["scope"]=scope.clone();store_session(&db,&mut session).unwrap();
            }
            let input=core.call("reading.continuation.prepare",json!({"sessionId":"continuation-fixture"})).unwrap();
            let saved=core.call("reading.continuation.save",save_args(&input)).unwrap();
            core.call("reading.continuation.activate",json!({"sessionId":"continuation-fixture","operationId":"request-check-switch","expectedRevision":saved["session"]["revision"],"summaryVersion":1,"confirmed":true})).unwrap();
            if state=="confirmed" {
                core.call("reading.begin",json!({"sessionId":"continuation-fixture","attemptId":"first-continuation-attempt","question":"Same source","context":{},"sources":[source],"scope":scope})).unwrap();
                core.call("reading.receipt",json!({"sessionId":"continuation-fixture","attemptId":"first-continuation-attempt","receipt":{"threadId":"new-confirmed-thread"}})).unwrap();
                core.call("reading.cancel",json!({"sessionId":"continuation-fixture","attemptId":"first-continuation-attempt"})).unwrap();
            }
            let before=core.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap();
            let mut changed=source.clone();changed["contentSha256"]=json!("changed-version");changed["version"]=json!("v2");
            for (label,sources,next_scope) in [("version",json!([changed]),scope.clone()),("removed",json!([]),scope.clone()),("scope",json!([source]),json!({"kind":"selection","page":2}))] {
                let error=core.call("reading.begin",json!({"sessionId":"continuation-fixture","attemptId":format!("rejected-{state}-{label}"),"question":"Changed selection","context":{},"sources":sources,"scope":next_scope})).unwrap_err();
                assert!(error.contains("续接"));
                let after=core.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap();
                for key in ["session","messages","attempts"] {assert_eq!(after[key],before[key],"{state}/{label}/{key}");}
            }
            assert!(core.call("reading.begin",json!({"sessionId":"continuation-fixture","attemptId":format!("accepted-{state}"),"question":"Same source and range","context":{},"sources":[source],"scope":scope})).is_ok());
        }
    }
    #[test]
    fn new_thread_confirmation_binds_next_attempt_and_preserves_previous_identity() {
        let (_temp,core)=test_support::core();prepare_fixture(&core);
        let old_conversation=json!({"adapter":"app-server","threadId":"previous-native-thread","retention":"retained"});
        core.call("reading.save",json!({"sessionId":"continuation-fixture","providerThreadId":"previous-native-thread","providerConversation":old_conversation})).unwrap();
        core.call("reading.begin",json!({"sessionId":"continuation-fixture","attemptId":"previous-attempt","question":"Earlier question","context":{},"sources":[]})).unwrap();
        core.call("reading.cancel",json!({"sessionId":"continuation-fixture","attemptId":"previous-attempt"})).unwrap();
        let input=core.call("reading.continuation.prepare",json!({"sessionId":"continuation-fixture"})).unwrap();
        let saved=core.call("reading.continuation.save",save_args(&input)).unwrap();
        let original=core.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap();
        core.call("reading.continuation.activate",json!({"sessionId":"continuation-fixture","operationId":"switch-confirmation","expectedRevision":saved["session"]["revision"],"summaryVersion":1,"confirmed":true})).unwrap();
        let begun=core.call("reading.begin",json!({"sessionId":"continuation-fixture","attemptId":"continuation-attempt","question":"What was the earlier decision?","context":{},"sources":[]})).unwrap();
        assert_eq!(begun["session"]["continuationActive"]["requestedAttemptId"],"continuation-attempt");
        let delayed=core.call("reading.receipt",json!({"sessionId":"continuation-fixture","attemptId":"previous-attempt","receipt":{"threadId":"different-delayed-thread"}})).unwrap();
        assert_eq!(delayed["session"]["continuationActive"]["status"],"prepared");
        let rejected=core.call("reading.receipt",json!({"sessionId":"continuation-fixture","attemptId":"continuation-attempt","receipt":{"threadId":"previous-native-thread"}})).unwrap_err();
        assert!(rejected.contains("旧原生线程身份"));
        let unchanged=core.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap();
        assert_eq!(unchanged["session"]["continuationActive"]["status"],"prepared");
        assert!(unchanged["attempts"][1]["requestReceipt"].is_null());
        let new_conversation=json!({"adapter":"app-server","threadId":"new-native-thread","retention":"retained"});
        let confirmed=core.call("reading.receipt",json!({"sessionId":"continuation-fixture","attemptId":"continuation-attempt","receipt":{"threadId":"new-native-thread","conversation":new_conversation}})).unwrap();
        let transition=&confirmed["session"]["continuationActive"];
        assert_eq!(transition["status"],"confirmed");
        assert_eq!(transition["previousThreadId"],"previous-native-thread");
        assert_eq!(transition["previousConversation"],old_conversation);
        assert_eq!(transition["newThreadId"],"new-native-thread");
        assert_eq!(transition["newAttemptId"],"continuation-attempt");
        assert_eq!(transition["newConversation"]["threadId"],"new-native-thread");
        assert_eq!(confirmed["session"]["continuationSwitches"][0],*transition);
        let after=core.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap();
        let original_messages=original["messages"].as_array().unwrap();
        assert_eq!(&after["messages"].as_array().unwrap()[..original_messages.len()],original_messages.as_slice());
    }
    #[test]
    fn summary_conflicts_source_change_failure_preserve_history() {
        let (_temp,core)=test_support::core();
        let input=prepare_fixture(&core);
        let mut args=save_args(&input);args["text"]=json!("x".repeat(8001));
        assert!(core.call("reading.continuation.save",args).is_err());
        let saved=core.call("reading.continuation.save",save_args(&input)).unwrap();
        let mut stale=save_args(&input);stale["operationId"]=json!("stale-edit");stale["text"]=json!("newer overwrite");
        assert!(core.call("reading.continuation.save",stale).is_err());
        let changed=core.call("reading.save",json!({"sessionId":"continuation-fixture","expectedRevision":saved["session"]["revision"],"scope":{"kind":"selection","page":2}})).unwrap();
        assert!(core.call("reading.continuation.activate",json!({"sessionId":"continuation-fixture","operationId":"switch-changed","expectedRevision":changed["session"]["revision"],"summaryVersion":1,"confirmed":true})).is_err());
        assert_eq!(core.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap()["session"]["continuation"],saved["summary"]);
    }

    #[test]
    fn model_summary_binds_actual_saved_run_and_native_completion_keeps_unknown_usage() {
        let (_temp,core)=test_support::core();
        let input=prepare_fixture(&core);
        let summary="Decision: configuration A. Outstanding: verify equation 2. Original message: message-0.";
        let begun=core.call("model.runs.begin",json!({"id":"summary-run","workspaceId":input["workspaceId"],"origin":{"module":"agent","objectId":"continuation-fixture"},"purpose":"生成续接摘要",
            "request":{"route":{"kind":"agent"},"prompt":"Synthetic summary request","contextRecord":{"continuationInputFingerprint":input["inputFingerprint"]}}})).unwrap();
        core.call("model.runs.finish",json!({"id":"summary-run","workspaceId":input["workspaceId"],"expectedRevision":begun["run"]["revision"],"state":"completed","result":{"text":summary,"usage":null},"inferenceStarted":false})).unwrap();
        let mut args=save_args(&input);args["kind"]=json!("model");args["generationRunId"]=json!("summary-run");
        let saved=core.call("reading.continuation.save",args).unwrap();assert_eq!(saved["summary"]["generation"]["runId"],"summary-run");
        let incomplete=json!({"sessionId":"continuation-fixture","receipt":{"operationId":"native-fixture","threadId":"thread-fixture","status":"completed"}});
        assert!(core.call("reading.continuation.native.save",incomplete).is_err());
        let conversation=json!({"agentKind":"codex","adapter":"app-server","threadId":"thread-fixture","retention":"retained","backendInstance":"native-backend-fixture"});
        core.call("reading.save",json!({"sessionId":"continuation-fixture","providerThreadId":"thread-fixture","providerConversation":conversation})).unwrap();
        let receipt=json!({"sessionId":"continuation-fixture","conversation":conversation,"receipt":{"operationId":"native-fixture","threadId":"thread-fixture","status":"completed","itemId":"compact-item","confirmation":"item/completed:contextCompaction","tokenUsage":null}});
        let native=core.call("reading.continuation.native.save",receipt).unwrap();assert_eq!(native["session"]["nativeCompactions"][0]["tokenUsage"],Value::Null);
    }
    #[test]
    fn native_compaction_cannot_bind_another_discussion_thread_or_backend_and_save_retries_preserve_completion() {
        let (_temp,core)=test_support::core();prepare_fixture(&core);
        let conversation=json!({"agentKind":"codex","adapter":"app-server","threadId":"local-native-thread","retention":"retained","backendInstance":"local-native-backend"});
        core.call("reading.save",json!({"sessionId":"continuation-fixture","providerThreadId":"local-native-thread","providerConversation":conversation})).unwrap();
        let packet=json!({"sessionId":"continuation-fixture","conversation":conversation,"receipt":{"operationId":"local-native-operation","threadId":"local-native-thread","status":"completed","itemId":"native-completed-item","confirmation":"item/completed:contextCompaction","tokenUsage":null}});
        for changed in ["thread","backend","missing"] {
            let mut bad=packet.clone();
            if changed=="thread" {bad["receipt"]["threadId"]=json!("other-discussion-thread");bad["conversation"]["threadId"]=json!("other-discussion-thread");}
            else if changed=="backend" {bad["conversation"]["backendInstance"]=json!("other-native-backend");}
            else {bad["conversation"]=Value::Null;}
            assert!(core.call("reading.continuation.native.save",bad).is_err());
        }
        assert!(core.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap()["session"]["nativeCompactions"].is_null());
        let completed=core.call("reading.continuation.native.save",packet.clone()).unwrap();
        let mut late=packet.clone();late["receipt"]["status"]=json!("failed");
        let reused=core.call("reading.continuation.native.save",late).unwrap();assert_eq!(reused["reused"],true);
        assert_eq!(reused["session"]["nativeCompactions"],completed["session"]["nativeCompactions"]);
        let reopened=Core::open(core.paths.root.clone()).unwrap();
        assert_eq!(reopened.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap()["session"]["nativeCompactions"],completed["session"]["nativeCompactions"]);
        let input=core.call("reading.continuation.prepare",json!({"sessionId":"continuation-fixture"})).unwrap();
        let saved=core.call("reading.continuation.save",save_args(&input)).unwrap();
        core.call("reading.continuation.activate",json!({"sessionId":"continuation-fixture","operationId":"native-save-switch","expectedRevision":saved["session"]["revision"],"summaryVersion":1,"confirmed":true})).unwrap();
        assert!(core.call("reading.continuation.native.save",packet).is_err());
    }
    #[test]
    fn changed_source_version_invalidates_summary_reuse_without_rebinding_old_explanation() {
        let (_temp,core)=test_support::core();prepare_fixture(&core);
        {
            let db=core.db.lock().unwrap();let mut session=session_row(&db,"continuation-fixture").unwrap();
            session["latestSources"]=json!([{"sourceId":"fixture-source","paperId":"fixture-paper","version":"v1","contentSha256":"original-version"}]);
            store_session(&db,&mut session).unwrap();
        }
        let input=core.call("reading.continuation.prepare",json!({"sessionId":"continuation-fixture"})).unwrap();
        let saved=core.call("reading.continuation.save",save_args(&input)).unwrap();
        {
            let db=core.db.lock().unwrap();let mut session=session_row(&db,"continuation-fixture").unwrap();
            session["latestSources"][0]["version"]=json!("v2");session["latestSources"][0]["contentSha256"]=json!("changed-version");
            store_session(&db,&mut session).unwrap();
        }
        let current=core.call("reading.get",json!({"sessionId":"continuation-fixture"})).unwrap();
        let error=core.call("reading.continuation.activate",json!({"sessionId":"continuation-fixture","operationId":"source-change-switch","expectedRevision":current["session"]["revision"],"summaryVersion":1,"confirmed":true})).unwrap_err();
        assert!(error.contains("来源版本已变化"));assert_eq!(current["session"]["continuation"],saved["summary"]);
        assert_eq!(current["session"]["continuation"]["sourceRefs"][0]["version"],"v1");
    }
}
