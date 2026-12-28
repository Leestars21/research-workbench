//! Exact saved-message reads are local navigation, separate from paper evidence.
use super::*;

const READ_CHARACTERS: usize = 6_000;
const TASK_CHARACTERS: usize = 24_000;

impl Core {
    pub(crate) fn reading_navigation_message(&self, args: &Value, scope: &Value, run: &Value) -> CoreResult<Value> {
        let grant = &scope["readingSession"];
        let session_id = required_id(args, "sessionId")?;
        let message_id = required_id(args, "messageId")?;
        if grant["sessionId"] != session_id || run["request"]["contextRecord"]["sessionId"] != session_id {
            return Err("原消息不属于本任务冻结的本地讨论，未读取其他会话。".into());
        }
        let db = self.db.lock().map_err(|_| "SQLite锁失效")?;
        let session = session_row(&db, session_id)?;
        let summary = &session["continuation"];
        let active = &session["continuationActive"];
        if session["workspaceId"] != run["workspaceId"] || summary["workspaceId"] != run["workspaceId"]
            || summary["sessionId"] != session_id || summary["evidenceRole"] != "navigation-only"
            || !matches!(text(active, "status"), "prepared" | "confirmed")
            || active["summaryId"] != summary["id"] || active["summaryVersion"] != summary["version"]
            || grant["summaryId"] != summary["id"] || grant["summaryVersion"] != summary["version"]
            || grant["inputFingerprint"] != summary["inputFingerprint"] || grant["messageRefs"] != summary["messageRefs"] {
            return Err("原消息读取的工作区、已保存摘要或版本已变化，请重新准备；原讨论保留。".into());
        }
        continuation::check_request(&session, &session["latestSources"])?;
        let expected = grant["messageRefs"].as_array().into_iter().flatten()
            .find(|value| value["messageId"] == message_id).ok_or("消息ID不在本任务已保存摘要的原消息范围内。")?;
        let message = message_row(&db, message_id)?.ok_or("摘要定位的原消息不存在；请回到本地讨论核对。")?;
        let body = text(&message, "text");
        if message["sessionId"] != session_id || expected["contentSha256"] != hash(body.as_bytes())
            || ["attemptId", "ordinal", "role"].iter().any(|key| expected[*key] != message[*key])
            || text(&message, "role") == "assistant" && message["status"] != "completed" {
            return Err("摘要定位的原消息内容或身份已变化，未把新正文绑定到旧摘要。".into());
        }
        let characters: Vec<char> = body.chars().collect();
        let offset = args["offset"].as_u64().unwrap_or(0) as usize;
        if offset >= characters.len() { return Err("原消息分页起点超出正文，请调整offset；原记录保留。".into()); }
        let limit = args["maxCharacters"].as_u64().unwrap_or(4_000).clamp(200, READ_CHARACTERS as u64) as usize;
        let end = characters.len().min(offset.saturating_add(limit));
        let prior: Vec<&Value> = run["toolTrace"].as_array().into_iter().flatten()
            .filter(|receipt| receipt["state"] == "completed" && receipt["toolId"] == "business.reading.message")
            .map(|receipt| &receipt["result"]).collect();
        let used: usize = prior.iter().map(|result| result["characters"].as_u64().unwrap_or(0) as usize).sum();
        let covered: Vec<(usize, usize)> = prior.iter().filter(|result| result["message"]["id"] == message_id
            && result["message"]["contentSha256"] == expected["contentSha256"])
            .flat_map(|result| result["message"]["fragments"].as_array().into_iter().flatten())
            .filter_map(|part| Some((part["start"].as_u64()? as usize, part["end"].as_u64()? as usize))).collect();
        let available = TASK_CHARACTERS.saturating_sub(used);
        let mut parts = Vec::<(usize, usize, String)>::new();
        let mut supplied = 0usize;
        let mut reused = 0usize;
        let mut omitted = 0usize;
        let mut first_omitted = None;
        for index in offset..end {
            if covered.iter().any(|(start, end)| (*start..*end).contains(&index)) { reused += 1; continue; }
            if supplied == available { omitted += 1; first_omitted.get_or_insert(index); continue; }
            if parts.last().is_none_or(|part| part.1 != index) {
                parts.push((index, index, String::new()));
            }
            let part = parts.last_mut().unwrap();
            part.2.push(characters[index]);
            part.1 = index + 1;
            supplied += 1;
        }
        if supplied == 0 && reused == 0 { return Err("本任务本地历史读取已达24,000 Unicode字符，请使用已读定位或新建明确任务；论文正文预算独立。".into()); }
        let fragments:Vec<_> = parts.into_iter().map(|(start,end,text)|json!({"start":start,"end":end,"text":text})).collect();
        Ok(json!({"message":{"id":message_id,"sessionId":session_id,"attemptId":message["attemptId"],"ordinal":message["ordinal"],
            "role":message["role"],"contentSha256":expected["contentSha256"],"fragments":fragments},
            "characters":supplied,"reusedCharacters":reused,"requestedRange":{"start":offset,"end":end},
            "coverage":{"totalCharacters":characters.len(),"omittedByBudget":omitted,
                "nextOffset":first_omitted.or(if end < characters.len() { Some(end) } else { None })},
            "budget":{"unit":"Unicode characters","perRead":limit,"total":TASK_CHARACTERS,"used":used+supplied,
                "remaining":TASK_CHARACTERS.saturating_sub(used+supplied)},
            "evidence":false,"evidenceRole":"navigation-only",
            "notice":"本地原消息仅用于核对用户决策和讨论导航，不是论文原文，不生成P引用。具体论文事实需重新读取原文。"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(bodies: Vec<String>) -> (tempfile::TempDir, Core, Value, Value) {
        let (temp, core) = crate::test_support::core();
        core.call("reading.create", json!({"id":"navigation-session","title":"Synthetic local navigation"})).unwrap();
        {
            let db = core.db.lock().unwrap();
            for (ordinal, body) in bodies.into_iter().enumerate() {
                store_message(&db, &json!({"id":format!("navigation-message-{ordinal}"),"sessionId":"navigation-session",
                    "role":"user","ordinal":ordinal,"text":body})).unwrap();
            }
        }
        let input = core.call("reading.continuation.prepare", json!({"sessionId":"navigation-session"})).unwrap();
        let saved = core.call("reading.continuation.save", json!({"sessionId":"navigation-session","operationId":"navigation-summary",
            "kind":"manual","text":"Decision: use configuration A. Outstanding: verify equation 2. Read navigation-message-0.",
            "expectedRevision":input["expectedRevision"],"expectedSummaryVersion":input["expectedSummaryVersion"],"inputFingerprint":input["inputFingerprint"]})).unwrap();
        core.call("reading.continuation.activate", json!({"sessionId":"navigation-session","operationId":"navigation-switch",
            "expectedRevision":saved["session"]["revision"],"summaryVersion":saved["summary"]["version"],"confirmed":true})).unwrap();
        let summary = saved["summary"].clone();
        let workspace = crate::workspace_id(&core.root);
        let origin = json!({"module":"reader","objectId":"navigation-session"});
        let run = core.call("model.runs.begin", json!({"id":"navigation-run","workspaceId":workspace,"origin":origin,
            "purpose":"Synthetic message navigation; zero inference","request":{"route":{"kind":"agent"},"prompt":"Read the original local decision",
                "contextRecord":{"sessionId":"navigation-session"},"businessTools":{"formatVersion":1,"workspaceId":workspace,"origin":origin,
                    "toolIds":["business.reading.message"],"allowNetwork":false,"maxCalls":12,
                    "readingSession":{"sessionId":"navigation-session","summaryId":summary["id"],"summaryVersion":summary["version"],
                        "inputFingerprint":summary["inputFingerprint"],"messageRefs":summary["messageRefs"]}}}})).unwrap()["run"].clone();
        (temp, core, run, summary)
    }

    fn read(core: &Core, run: &Value, call_id: &str, args: Value) -> Value {
        core.call("business.tools.call", json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":call_id,
            "toolId":"business.reading.message","arguments":args})).unwrap()
    }

    #[test]
    fn original_decision_read_overlap_reuse_and_reopen_keep_navigation_separate() {
        let body = format!("用户决定使用配置A；未完成核验公式2。{}", "中性😀".repeat(150));
        let (temp, core, run, summary) = fixture(vec![body.clone()]);
        let before = core.call("reading.get", json!({"sessionId":"navigation-session"})).unwrap();
        let first = read(&core, &run, "first", json!({"sessionId":"navigation-session","messageId":"navigation-message-0","maxCharacters":200}));
        assert_eq!(first["state"], "completed", "{first}");
        assert_eq!(first["result"]["characters"], 200);
        assert!(text(&first["result"]["message"]["fragments"][0], "text").contains("配置A"));
        assert_eq!(first["result"]["evidence"], false);
        assert_eq!(first["result"]["evidenceRole"], "navigation-only");
        assert!(first["result"].get("items").is_none());
        assert!(first["result"]["message"].get("reference").is_none());
        let overlap = read(&core, &run, "overlap", json!({"sessionId":"navigation-session","messageId":"navigation-message-0","offset":100,"maxCharacters":200}));
        assert_eq!(overlap["result"]["characters"], 100);
        assert_eq!(overlap["result"]["reusedCharacters"], 100);
        assert_eq!(overlap["result"]["message"]["fragments"][0]["start"], 200);
        assert_eq!(overlap["result"]["budget"]["used"], 300);
        let repeat = read(&core, &run, "repeat", json!({"sessionId":"navigation-session","messageId":"navigation-message-0","maxCharacters":200}));
        assert_eq!(repeat["result"]["characters"], 0);
        assert_eq!(repeat["result"]["reusedCharacters"], 200);
        assert_eq!(repeat["result"]["budget"]["used"], 300);
        assert_eq!(core.call("reading.get", json!({"sessionId":"navigation-session"})).unwrap()["messages"], before["messages"]);
        drop(core);
        let reopened = Core::open(temp.path()).unwrap();
        let stored = reopened.call("reading.get", json!({"sessionId":"navigation-session"})).unwrap();
        assert_eq!(stored["messages"], before["messages"]);
        assert_eq!(stored["session"]["continuation"], summary);
    }

    #[test]
    fn wrong_workspace_run_session_message_and_summary_version_are_rejected() {
        let (_temp, core, run, _summary) = fixture(vec!["Decision A; verify equation 2.".repeat(20)]);
        let args = json!({"sessionId":"navigation-session","messageId":"navigation-message-0"});
        let first = read(&core, &run, "first", args.clone());
        assert_eq!(first["state"], "completed");
        assert_eq!(read(&core, &run, "first", args.clone()), first);
        for (key, value) in [("workspaceId", "foreign"), ("runId", "foreign")] {
            let mut packet = json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":"foreign",
                "toolId":"business.reading.message","arguments":args});
            packet[key] = json!(value);
            assert!(core.call("business.tools.call", packet).is_err());
        }
        for (call_id, patch) in [("foreign-session", json!({"sessionId":"foreign","messageId":"navigation-message-0"})),
            ("foreign-message", json!({"sessionId":"navigation-session","messageId":"foreign-message"}))] {
            let rejected = read(&core, &run, call_id, patch);
            assert_eq!(rejected["state"], "failed");
            assert!(rejected.get("result").is_none());
        }
        let input = core.call("reading.continuation.prepare", json!({"sessionId":"navigation-session"})).unwrap();
        core.call("reading.continuation.save", json!({"sessionId":"navigation-session","operationId":"new-summary",
            "kind":"manual","text":"New manual summary","expectedRevision":input["expectedRevision"],
            "expectedSummaryVersion":input["expectedSummaryVersion"],"inputFingerprint":input["inputFingerprint"]})).unwrap();
        let stale = read(&core, &run, "stale-summary", args);
        assert_eq!(stale["state"], "failed");
        assert!(text(&stale["error"], "message").contains("摘要"));
        let cached = core.call("business.tools.call", json!({"workspaceId":run["workspaceId"],"runId":run["id"],
            "callId":"first","toolId":"business.reading.message","arguments":first["arguments"]}));
        assert!(cached.unwrap_err().contains("摘要"));
        let stored = core.call("model.runs.get", json!({"id":run["id"],"workspaceId":run["workspaceId"]})).unwrap();
        assert!(stored["run"]["toolTrace"].as_array().unwrap().contains(&first));
    }

    #[test]
    fn changed_original_message_hash_is_not_reused_as_old_navigation() {
        let (_temp, core, run, summary) = fixture(vec!["Original decision A.".repeat(20)]);
        let before = core.call("reading.get", json!({"sessionId":"navigation-session"})).unwrap();
        let first = read(&core, &run, "before-change", json!({"sessionId":"navigation-session","messageId":"navigation-message-0"}));
        assert_eq!(first["state"], "completed");
        {
            let db = core.db.lock().unwrap();
            let mut message = message_row(&db, "navigation-message-0").unwrap().unwrap();
            message["text"] = json!("Changed decision B.");
            store_message(&db, &message).unwrap();
        }
        let rejected = read(&core, &run, "changed-message", json!({"sessionId":"navigation-session","messageId":"navigation-message-0"}));
        assert_eq!(rejected["state"], "failed");
        assert!(text(&rejected["error"], "message").contains("原消息内容"));
        assert!(core.call("business.tools.call", json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":"before-change",
            "toolId":"business.reading.message","arguments":first["arguments"]})).unwrap_err().contains("原消息内容"));
        let after = core.call("reading.get", json!({"sessionId":"navigation-session"})).unwrap();
        assert_eq!(after["session"]["continuation"], summary);
        assert_eq!(before["session"]["revision"], after["session"]["revision"]);
    }

    #[test]
    fn changed_source_or_scope_rejects_cached_navigation_and_preserves_original_summary() {
        for key in ["latestSources", "scope"] {
            let (_temp, core, run, summary) = fixture(vec!["Decision A; verify equation 2.".repeat(20)]);
            let first = read(&core, &run, "first", json!({"sessionId":"navigation-session","messageId":"navigation-message-0"}));
            assert_eq!(first["state"], "completed");
            {
                let db = core.db.lock().unwrap();
                let mut session = session_row(&db,"navigation-session").unwrap();
                session[key] = if key == "latestSources" { json!([{"sourceId":"changed-source","version":"v2"}]) }
                    else { json!({"kind":"selection","text":"Changed scope"}) };
                store_session(&db,&mut session).unwrap();
            }
            let rejected = read(&core, &run, "changed-context", first["arguments"].clone());
            assert_eq!(rejected["state"], "failed");
            let cached = core.call("business.tools.call", json!({"workspaceId":run["workspaceId"],"runId":run["id"],
                "callId":"first","toolId":"business.reading.message","arguments":first["arguments"]}));
            assert!(cached.is_err());
            let stored = core.call("reading.get", json!({"sessionId":"navigation-session"})).unwrap();
            assert_eq!(stored["session"]["continuation"],summary);
        }
    }

    #[test]
    fn exact_navigation_budget_uses_unicode_and_keeps_repeat_reads_free() {
        let (_temp, core, run, _summary) = fixture((0..7).map(|_| "字😀".repeat(2_000)).collect());
        for index in 0..6 {
            let receipt = read(&core, &run, &format!("page-{index}"), json!({"sessionId":"navigation-session",
                "messageId":format!("navigation-message-{index}"),"maxCharacters":4000}));
            assert_eq!(receipt["state"], "completed", "{receipt}");
            assert_eq!(receipt["result"]["characters"], 4000);
            assert_eq!(receipt["result"]["budget"]["used"], (index + 1) * 4000);
        }
        let repeat = read(&core, &run, "budget-repeat", json!({"sessionId":"navigation-session","messageId":"navigation-message-0","maxCharacters":4000}));
        assert_eq!(repeat["result"]["characters"], 0);
        assert_eq!(repeat["result"]["budget"]["remaining"], 0);
        let over = read(&core, &run, "budget-over", json!({"sessionId":"navigation-session","messageId":"navigation-message-6","maxCharacters":200}));
        assert_eq!(over["state"], "failed");
        assert!(text(&over["error"], "message").contains("原消息范围"));
        assert!(core.call("business.tools.call", json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":"oversized",
            "toolId":"business.reading.message","arguments":{"sessionId":"navigation-session","messageId":"navigation-message-0","maxCharacters":6001}})).is_err());
        core.call("model.runs.finish", json!({"id":run["id"],"workspaceId":run["workspaceId"],"expectedRevision":1,
            "state":"cancelled","result":{"text":""}})).unwrap();
        assert!(core.call("business.tools.call", json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":"after-cancel",
            "toolId":"business.reading.message","arguments":{"sessionId":"navigation-session","messageId":"navigation-message-0"}})).is_err());
    }
}
