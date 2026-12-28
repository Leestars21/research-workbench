//! Explicitly save one durable reading turn as one new Zotero child note.
//! Operation reservations live in the existing session JSON and survive process exits.
use crate::{
    err, hash, id, now, reading,
    secrets::redact,
    summaries::zotero_write::{markdown_to_html, secret_name, unusable_target},
    text, zotero, Core, CoreResult,
};
use rusqlite::TransactionBehavior;
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

const NOTE_TAG: &str = "RWB-Agent-QA";
const NOTICE: &str = "保存本轮问题、对应回答和证据，在所选文献下新建一条子笔记。";
const DISABLED: &str = "保存到 Zotero 默认关闭。请在“AI 总结模板”设置中开启“保存到 Zotero”；开启后仍要逐次预览并确认。";

struct Turn {
    session: Value,
    message: Value,
    attempt: Value,
    question: String,
}
struct Draft {
    turn: Turn,
    target: Value,
    document: String,
    html: String,
    fingerprint: String,
    operation_id: String,
    marker: String,
}

fn required<'a>(args: &'a Value, name: &str) -> CoreResult<&'a str> {
    let value = text(args, name);
    if reading::valid_id(value) {
        Ok(value)
    } else {
        Err(format!("保存问答：{name} 标识无效。"))
    }
}
fn exports(session: &Value) -> CoreResult<Vec<Value>> {
    match session.get("zoteroExports") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) if items.iter().all(Value::is_object) => Ok(items.clone()),
        _ => Err("保存问答：既有保存记录格式无效，未覆盖原记录。".into()),
    }
}
fn operation(session: &Value, operation_id: &str) -> CoreResult<Option<Value>> {
    Ok(exports(session)?
        .into_iter()
        .find(|entry| text(entry, "id") == operation_id))
}
fn uncertain(entry: &Value) -> bool {
    matches!(text(entry, "state"), "unknown" | "creating" | "authorizing")
}
fn shown(value: &Value, key: &str) -> String {
    let value = text(value, key).trim();
    if value.is_empty() {
        "未知".into()
    } else {
        value.to_string()
    }
}
fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn content_hashes(html: &str) -> (String, String) {
    let content = crate::html_notes::note_from_html(html);
    (
        hash(content.text.replace("\r\n", "\n").trim().as_bytes()),
        hash(content.markdown.replace("\r\n", "\n").trim().as_bytes()),
    )
}

impl Core {
    pub(crate) fn reading_zotero_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "reading.zotero.status" => self.reading_zotero_status(args),
            "reading.zotero.preview" => self.reading_zotero_preview(args),
            "reading.zotero.write" => self.reading_zotero_write(args),
            "reading.zotero.reconcile" => self.reading_zotero_reconcile(args),
            _ => return None,
        })
    }

    fn reading_zotero_status(&self, args: &Value) -> CoreResult<Value> {
        if !text(args, "sessionId").is_empty() {
            let session_id = required(args, "sessionId")?;
            let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
            let session = reading::session_row(&db, session_id)?;
            if session["workspaceId"] != crate::workspace_descriptor(&self.paths)["id"] {
                return Err("保存问答：会话不属于当前工作区。".into());
            }
            let items = exports(&session)?.into_iter().map(|entry|json!({
                "operationId":entry["id"],"messageId":entry["messageId"],"attemptId":entry["attemptId"],
                "targetPaperId":entry["targetPaperId"],"parentKey":entry["parentKey"],"state":entry["state"],
                "noteKey":entry["noteKey"],"updatedAt":entry["updatedAt"],"lastStatus":entry["outcome"]["status"],
                "lastVerified":entry["outcome"]["verified"],"needsVerification":uncertain(&entry)||entry["outcome"]["needsVerification"]==true
            })).collect::<Vec<_>>();
            return Ok(
                json!({"sessionId":session_id,"items":items,"mode":"local-history","remoteChecked":false}),
            );
        }
        let (capability, server) = self.zotero_write_capability();
        Ok(
            json!({"enabled":self.zotero_write_enabled(),"capability":capability,
            "authorizationStored":server.as_deref().is_some_and(|server|self.secrets.exists(&secret_name(server))),
            "risks":Self::zotero_risks(&capability),"notice":NOTICE,"mode":"manual-create-only"}),
        )
    }

    fn reading_zotero_turn(&self, args: &Value) -> CoreResult<Turn> {
        let session_id = required(args, "sessionId")?;
        let message_id = required(args, "messageId")?;
        let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let session = reading::session_row(&db, session_id)?;
        if session["workspaceId"] != crate::workspace_descriptor(&self.paths)["id"] {
            return Err("保存问答：会话不属于当前工作区，未保存到其他文献库。".into());
        }
        let message = reading::message_row(&db, message_id)?.ok_or("保存问答：没有找到回答。")?;
        if text(&message, "sessionId") != session_id || text(&message, "role") != "assistant" {
            return Err("保存问答：所选消息不属于此会话的回答。".into());
        }
        let attempt_id = if text(args, "attemptId").is_empty() {
            text(&message, "currentAttemptId")
        } else {
            required(args, "attemptId")?
        };
        let attempt =
            reading::attempt_row(&db, attempt_id)?.ok_or("保存问答：没有找到生成尝试。")?;
        if text(&attempt, "sessionId") != session_id
            || text(&attempt, "messageId") != message_id
            || text(&attempt, "userMessageId") != text(&message, "parentMessageId")
        {
            return Err("保存问答：生成尝试和所选问题、回答不一致，未改绑来源。".into());
        }
        if !reading::terminal(text(&attempt, "status")) || text(&attempt, "text").trim().is_empty()
        {
            return Err("保存问答：请等待回答结束；没有正文的回答不能保存到 Zotero。".into());
        }
        let question = reading::message_row(&db, text(&attempt, "userMessageId"))?
            .filter(|user| text(user, "sessionId") == session_id && text(user, "role") == "user")
            .ok_or("保存问答：对应的原问题不存在。")?;
        if question["text"] != attempt["question"] {
            return Err("保存问答：原问题和生成时快照不一致，未拼接其他问题。".into());
        }
        Ok(Turn {
            session,
            message,
            attempt,
            question: text(&question, "text").to_string(),
        })
    }

    fn reading_zotero_candidates(&self, turn: &Turn) -> CoreResult<(Vec<Value>, Vec<Value>, bool)> {
        let mut ids = BTreeSet::new();
        for source in turn.attempt["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(
                turn.attempt["context"]["items"]
                    .as_array()
                    .into_iter()
                    .flatten(),
            )
        {
            if !text(source, "paperId").is_empty() {
                ids.insert(text(source, "paperId").to_string());
            }
        }
        let unambiguous = ids.len() == 1;
        if ids.is_empty() && !text(&turn.session, "paperId").is_empty() {
            ids.insert(text(&turn.session, "paperId").to_string());
        }
        let describe = |paper: Value| {
            json!({"paperId":paper["id"],"parentKey":paper["key"],
            "title":paper["title"],"authors":paper["authors"],"year":paper["year"],
            "libraryIdentity":paper["libraryIdentity"]})
        };
        let candidates = ids
            .into_iter()
            .filter_map(|paper_id| self.paper(&paper_id).ok())
            .filter(|paper| zotero::valid_key(text(paper, "key")))
            .map(describe)
            .collect::<Vec<_>>();
        let available = self.cached_papers(&json!({"zoteroOnly":true}))?["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|paper| zotero::valid_key(text(paper, "key")))
            .cloned()
            .map(describe)
            .collect();
        Ok((candidates, available, unambiguous))
    }

    fn reading_zotero_draft(&self, turn: Turn, paper_id: &str) -> CoreResult<Draft> {
        let paper = self.paper(paper_id)?;
        let parent_key = text(&paper, "key");
        if !zotero::valid_key(parent_key) {
            return Err("保存问答：目标必须是已读取的 Zotero 文献主条目。".into());
        }
        let library = self
            .get_setting("zoteroLibraryBinding")?
            .unwrap_or(Value::Null);
        let library_identity = text(&library, "identity");
        if !text(&paper, "libraryIdentity").is_empty()
            && text(&paper, "libraryIdentity") != library_identity
        {
            return Err("保存问答：目标来自其他 Zotero 文献库，未跨库保存。".into());
        }
        let mut document = format!("# Agent 问答 · {}\n\n目标文献：{}\n\nZotero 主条目：{}\n\n生成开始：{}\n\n生成结束：{}\n\n会话：{}\n\n回答：{}\n\n生成尝试：{}\n\n",
            shown(&paper, "title"), shown(&paper, "title"), parent_key,
            shown(&turn.attempt, "startedAt"), shown(&turn.attempt, "endedAt"),
            text(&turn.session, "id"), text(&turn.message, "id"), text(&turn.attempt, "id"));
        document.push_str("## 本轮问题、回答和证据\n\n");
        document.push_str(&reading::notes::block_content(
            &turn.attempt,
            &turn.question,
        ));
        document.push_str("\n## 生成时的来源\n\n");
        let mut source_count = 0;
        for source in turn.attempt["sources"].as_array().into_iter().flatten() {
            source_count += 1;
            document.push_str(&format!(
                "- 文献 {} · 附件 {} · 文献库 {} · PDF 内容版本 {} · 生成时状态 {} · 提取方式 {}\n",
                shown(source, "paperId"),
                shown(source, "attachmentKey"),
                shown(source, "libraryIdentity"),
                shown(source, "contentSha256"),
                shown(source, "contentStatus"),
                shown(source, "extractionMethod")
            ));
        }
        if source_count == 0 {
            document.push_str("生成记录未保存已核验的附件身份与内容版本，保持未知。\n");
        }
        let operation_id = format!(
            "agent-zotero-{}",
            hash(
                json!([
                    turn.session["workspaceId"],
                    library_identity,
                    turn.session["id"],
                    turn.message["id"],
                    turn.attempt["id"],
                    parent_key
                ])
                .to_string()
                .as_bytes()
            )
        );
        let fingerprint = hash(
            json!([library_identity, parent_key, &document])
                .to_string()
                .as_bytes(),
        );
        let marker = format!("rwb-agent/{}/{}", &operation_id[13..], &fingerprint[..16]);
        let html = format!(
            "{}<hr>\n<p>由 Research Workbench 保存的 Agent 问答 · 标识 {}</p>",
            markdown_to_html(&document, 0),
            escape(&marker)
        );
        if html.len() > 5 * 1024 * 1024 {
            return Err("保存问答：本轮子笔记超过可完整核对的 5MB 上限，本地问答仍保留。".into());
        }
        let target = json!({"paperId":paper["id"],"parentKey":parent_key,"title":paper["title"],
            "authors":paper["authors"],"year":paper["year"],"libraryIdentity":library_identity});
        Ok(Draft {
            turn,
            target,
            document,
            html,
            fingerprint,
            operation_id,
            marker,
        })
    }

    fn reading_zotero_note_verified(
        &self,
        draft: &Draft,
        previous: Option<&Value>,
        note_key: &str,
    ) -> CoreResult<bool> {
        if !zotero::valid_key(note_key) {
            return Ok(false);
        }
        let fingerprint = previous
            .map(|entry| text(entry, "fingerprint"))
            .unwrap_or(&draft.fingerprint);
        if fingerprint.len() != 64 || !fingerprint.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(false);
        }
        let marker = format!(
            "rwb-agent/{}/{}",
            &draft.operation_id[13..],
            &fingerprint[..16]
        );
        if previous.is_some_and(|entry| text(entry, "marker") != marker) {
            return Ok(false);
        }
        let (item, _) = self.zotero_get(&format!("items/{note_key}"))?;
        if text(&item, "key") != note_key
            || item["data"]["itemType"] != "note"
            || text(&item["data"], "parentItem") != text(&draft.target, "parentKey")
            || !item["data"]["note"].is_string()
            || item["data"]["deleted"] == 1
            || item["data"]["deleted"] == true
        {
            return Ok(false);
        }
        let html = text(&item["data"], "note");
        let content = crate::html_notes::note_from_html(html);
        if content.truncated || !content.text.contains(&marker) {
            return Ok(false);
        }
        let raw_hash = previous
            .map(|entry| text(entry, "noteHtmlSha256").to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| hash(draft.html.as_bytes()));
        if hash(html.as_bytes()) == raw_hash {
            return Ok(true);
        }
        let (expected_text, expected_markdown) = content_hashes(&draft.html);
        let expected_text = previous
            .map(|entry| text(entry, "noteTextSha256"))
            .filter(|value| !value.is_empty())
            .unwrap_or(&expected_text);
        let expected_markdown = previous
            .map(|entry| text(entry, "noteMarkdownSha256"))
            .filter(|value| !value.is_empty())
            .unwrap_or(&expected_markdown);
        let (actual_text, actual_markdown) = content_hashes(html);
        Ok(actual_text == expected_text && actual_markdown == expected_markdown)
    }

    fn reading_zotero_children(&self, draft: &Draft) -> CoreResult<Value> {
        let listing = self.zotero_attachments(text(&draft.target, "paperId"))?;
        if listing["source"] != "zotero-local-api"
            || listing["complete"] != true
            || listing["truncated"] == true
        {
            return Err("保存问答：没有完整读到 Zotero 子笔记列表，不能排除重复创建。".into());
        }
        let notes = listing["notes"]
            .as_array()
            .ok_or("保存问答：子笔记响应不完整。")?;
        if notes.iter().any(|note| note["truncated"] == true) {
            return Err("保存问答：既有子笔记内容未完整读取，不能可靠核对保存标识。".into());
        }
        let previous = operation(&draft.turn.session, &draft.operation_id)?;
        let marker_prefix = format!("rwb-agent/{}/", &draft.operation_id[13..]);
        let found = notes.iter().find(|note| {
            text(note, "text").contains(&marker_prefix)
                || text(note, "markdown").contains(&marker_prefix)
                || previous
                    .as_ref()
                    .is_some_and(|entry| text(entry, "noteKey") == text(note, "key"))
        });
        let verified = found.filter(|note| {
            self.reading_zotero_note_verified(draft, previous.as_ref(), text(note, "key"))
                .unwrap_or(false)
        });
        Ok(
            json!({"checked":true,"complete":true,"childNotes":notes.len(),
            "duplicateNoteKey":found.map(|note|note["key"].clone()),
            "verifiedNoteKey":verified.map(|note|note["key"].clone()),"previous":previous}),
        )
    }

    fn reading_zotero_target(&self, parent_key: &str) -> CoreResult<Value> {
        let (item, _) = self.zotero_get(&format!("items/{parent_key}"))?;
        if text(&item, "key") != parent_key || text(&item["data"], "itemType").is_empty() {
            return Err("保存问答：Zotero 返回的目标身份或条目类型不完整，未写入。".into());
        }
        if item["data"]["parentItem"].is_string() {
            return Err("保存问答：目标不是文献主条目，未写入。".into());
        }
        if let Some(reason) = unusable_target(&item) {
            return Err(format!("保存问答：{reason}，未写入。"));
        }
        Ok(item)
    }

    fn reading_zotero_preview(&self, args: &Value) -> CoreResult<Value> {
        let turn = self.reading_zotero_turn(args)?;
        let session_id = turn.session["id"].clone();
        let message_id = turn.message["id"].clone();
        let attempt_id = turn.attempt["id"].clone();
        let (candidates, available, unambiguous) = self.reading_zotero_candidates(&turn)?;
        let paper_id =
            if text(args, "targetPaperId").is_empty() && unambiguous && candidates.len() == 1 {
                text(&candidates[0], "paperId")
            } else {
                text(args, "targetPaperId")
            };
        let enabled = self.zotero_write_enabled();
        let (capability, server) = self.zotero_write_capability();
        let mut reasons = Vec::new();
        if !enabled {
            reasons.push(DISABLED.to_string());
        }
        if paper_id.is_empty() {
            reasons.push("请先选择要保存到的 Zotero 文献主条目。".into());
            return Ok(
                json!({"sessionId":session_id,"messageId":message_id,"attemptId":attempt_id,
                "targetCandidates":candidates,"availableTargets":available,"target":null,
                "requiresTargetSelection":true,"enabled":enabled,"capability":capability,
                "canWrite":false,"blockedReasons":reasons,"note":null,"notice":NOTICE,
                "risks":Self::zotero_risks(&capability)}),
            );
        }
        let mut draft = self.reading_zotero_draft(turn, paper_id)?;
        let mut existing = json!({"checked":false});
        if server.is_none() {
            reasons.push(shown(&capability, "message"));
        } else {
            match self.reading_zotero_target(text(&draft.target, "parentKey")) {
                Ok(item) => {
                    draft.target["confirmedInZotero"] = json!(true);
                    draft.target["title"] = item["data"]["title"].clone();
                    draft.target["itemType"] = item["data"]["itemType"].clone();
                    match self.reading_zotero_children(&draft) {
                        Ok(value) => existing = value,
                        Err(error) => reasons.push(error),
                    }
                }
                Err(error) => reasons.push(format!("无法在 Zotero 中确认目标主条目：{error}")),
            }
        }
        let prior = operation(&draft.turn.session, &draft.operation_id)?;
        let duplicate = existing["duplicateNoteKey"].is_string()
            || prior
                .as_ref()
                .is_some_and(|entry| text(entry, "state") == "written");
        let needs_verification = prior.as_ref().is_some_and(uncertain)
            || prior
                .as_ref()
                .is_some_and(|entry| entry["outcome"]["needsVerification"] == true)
            || existing["duplicateNoteKey"].is_string() && !existing["verifiedNoteKey"].is_string();
        if duplicate {
            reasons.push("本轮回答已保存过，不会重复创建子笔记。".into());
        }
        if needs_verification {
            reasons.push("上次保存尚未确认，请先核对保存结果，不会自动重发。".into());
        }
        let recorded_preview = prior
            .as_ref()
            .is_some_and(|entry| uncertain(entry) || text(entry, "state") == "written");
        let preview_fingerprint = if recorded_preview {
            prior
                .as_ref()
                .map(|p| p["fingerprint"].clone())
                .unwrap_or(json!(draft.fingerprint))
        } else {
            json!(draft.fingerprint)
        };
        let preview_document = if recorded_preview {
            prior
                .as_ref()
                .and_then(|p| p.get("noteMarkdown"))
                .cloned()
                .unwrap_or(json!(draft.document))
        } else {
            json!(draft.document)
        };
        let preview_marker = if recorded_preview {
            prior
                .as_ref()
                .map(|p| p["marker"].clone())
                .unwrap_or(json!(draft.marker))
        } else {
            json!(draft.marker)
        };
        let preview_bytes = if recorded_preview {
            prior
                .as_ref()
                .map(|p| p["noteHtmlBytes"].clone())
                .unwrap_or(json!(draft.html.len()))
        } else {
            json!(draft.html.len())
        };
        Ok(
            json!({"sessionId":session_id,"messageId":message_id,"attemptId":attempt_id,
            "operationId":draft.operation_id,"fingerprint":preview_fingerprint,
            "targetCandidates":candidates,"availableTargets":available,
            "target":draft.target,"requiresTargetSelection":false,"enabled":enabled,
            "capability":capability,"canWrite":reasons.is_empty(),"blockedReasons":reasons,
            "note":{"markdown":preview_document,"tag":NOTE_TAG,"marker":preview_marker,"htmlBytes":preview_bytes},
            "existing":existing,"duplicate":duplicate,"needsVerification":needs_verification,
            "operation":prior,"authorizationStored":server.as_deref().is_some_and(|s|self.secrets.exists(&secret_name(s))),
            "risks":Self::zotero_risks(&capability),"notice":NOTICE,"mode":"manual-create-only"}),
        )
    }

    fn reading_zotero_reserve(&self, draft: &Draft) -> CoreResult<Option<Value>> {
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("问答保存登记", e))?;
        let mut session = reading::session_row(&tx, text(&draft.turn.session, "id"))?;
        let mut entries = exports(&session)?;
        let previous = entries
            .iter()
            .find(|entry| text(entry, "id") == draft.operation_id);
        if let Some(previous) = previous {
            if text(previous, "state") == "written" || uncertain(previous) {
                return Ok(Some(previous.clone()));
            }
        }
        entries.retain(|entry| text(entry, "id") != draft.operation_id);
        let (text_hash, markdown_hash) = content_hashes(&draft.html);
        let mut entry = json!({"id":draft.operation_id,"sessionId":session["id"],
            "messageId":draft.turn.message["id"],"attemptId":draft.turn.attempt["id"],
            "targetPaperId":draft.target["paperId"],"parentKey":draft.target["parentKey"],
            "libraryIdentity":draft.target["libraryIdentity"],"fingerprint":draft.fingerprint,
            "marker":draft.marker,"noteMarkdown":draft.document,"noteHtmlSha256":hash(draft.html.as_bytes()),"noteHtmlBytes":draft.html.len(),
            "noteTextSha256":text_hash,"noteMarkdownSha256":markdown_hash,
            "state":"authorizing","ownerToken":id("save"),
            "startedAt":now(),"updatedAt":now(),"noteKey":null,"outcome":null});
        let owner = reading::owner_snapshot();
        entry["ownerPid"] = owner["ownerPid"].clone();
        entry["ownerProcessStartedAt"] = owner["ownerProcessStartedAt"].clone();
        entries.push(entry);
        session["zoteroExports"] = json!(entries);
        reading::store_session(&tx, &mut session)?;
        tx.commit().map_err(|e| err("问答保存登记提交", e))?;
        Ok(None)
    }

    fn reading_zotero_record(&self, draft: &Draft, state: &str, outcome: &Value) -> CoreResult<()> {
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("问答保存状态", e))?;
        let mut session = reading::session_row(&tx, text(&draft.turn.session, "id"))?;
        let mut entries = exports(&session)?;
        let index = entries
            .iter()
            .position(|entry| text(entry, "id") == draft.operation_id);
        let Some(index) = index else {
            return Err("保存问答：本地写入登记不存在，未继续发送。".into());
        };
        if text(&entries[index], "fingerprint") != draft.fingerprint {
            return Err("保存问答：本地写入登记的内容指纹不一致，未覆盖原记录。".into());
        }
        if text(&entries[index], "state") == "written" && state != "written" {
            return Err("保存问答：此写入已被确认，未回退保存状态。".into());
        }
        entries[index]["state"] = json!(state);
        entries[index]["updatedAt"] = json!(now());
        entries[index]["outcome"] = outcome.clone();
        if outcome["noteKey"].is_string() {
            entries[index]["noteKey"] = outcome["noteKey"].clone();
        }
        session["zoteroExports"] = json!(entries);
        reading::store_session(&tx, &mut session)?;
        tx.commit().map_err(|e| err("问答保存状态提交", e))?;
        Ok(())
    }

    fn reading_zotero_write(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("保存问答：需要先预览并逐次确认。没有发送任何请求。".into());
        }
        if !self.zotero_write_enabled() {
            return Err("保存问答：功能默认关闭。没有发送任何请求。".into());
        }
        let turn = self.reading_zotero_turn(args)?;
        let draft = self.reading_zotero_draft(turn, required(args, "targetPaperId")?)?;
        let kept = |mut outcome: Value| {
            outcome["sessionId"] = draft.turn.session["id"].clone();
            outcome["messageId"] = draft.turn.message["id"].clone();
            outcome["attemptId"] = draft.turn.attempt["id"].clone();
            outcome["operationId"] = json!(draft.operation_id);
            outcome["localKept"] = json!(true);
            outcome
        };
        if let Some(prior) = operation(&draft.turn.session, &draft.operation_id)? {
            if text(&prior, "state") == "written" {
                return Ok(kept(
                    json!({"status":"duplicate","noteKey":prior["noteKey"],
                    "verified":prior["outcome"]["verified"],"remoteChecked":false,
                    "message":"本地记录显示本轮回答已保存过，没有重复创建；此结果没有重新核对远端。"}),
                ));
            }
            if uncertain(&prior) {
                return Ok(kept(json!({"status":"unknown","needsVerification":true,
                    "message":"上次保存尚未确认，请先核对保存结果，没有重新发出创建请求。"})));
            }
        }
        if text(args, "fingerprint") != draft.fingerprint {
            return Err("保存问答：问题、回答、目标或生成资料与预览不同，请重新预览并确认。没有发送任何请求。".into());
        }
        let (capability, server) = self.zotero_write_capability();
        let Some(server_id) = server else {
            return Ok(kept(
                json!({"status":"unsupported","message":capability["message"]}),
            ));
        };
        let parent_key = text(&draft.target, "parentKey");
        self.reading_zotero_target(parent_key)?;
        let existing = self.reading_zotero_children(&draft)?;
        if existing["duplicateNoteKey"].is_string() {
            let verified = existing["verifiedNoteKey"].is_string();
            return Ok(kept(
                json!({"status":if verified{"duplicate"}else{"unknown"},"noteKey":existing["duplicateNoteKey"],
                "verified":verified,"duplicate":true,"needsVerification":!verified,
                "message":if verified{"Zotero 中已有本轮回答的相同内容，没有重复创建。"}else{"Zotero 中存在本轮操作标识，但完整指纹或正文未确认，没有重新创建。"}}),
            ));
        }
        if let Some(prior) = self.reading_zotero_reserve(&draft)? {
            return Ok(kept(
                json!({"status":if text(&prior,"state")=="written"{"duplicate"}else{"unknown"},
                "noteKey":prior["noteKey"],"needsVerification":uncertain(&prior),
                "message":"另一个窗口已登记本轮保存，没有重复发出请求。"}),
            ));
        }
        let name = secret_name(&server_id);
        let (key, authorization) = match self.secrets.get(&name).ok().flatten() {
            Some(key) => (key, "stored"),
            None => match self.zotero_authorize(&server_id) {
                Ok((key, true)) => (key, "remembered"),
                Ok((key, false)) => (key, "single-use"),
                Err(outcome) => {
                    self.reading_zotero_record(&draft, "failed", &outcome)?;
                    return Ok(kept(outcome));
                }
            },
        };
        // The durable phase precedes the only create request. A crash here remains uncertain.
        self.reading_zotero_record(&draft, "creating", &json!({"status":"pending"}))?;
        let created =
            self.zotero_create_child_note(&server_id, &key, parent_key, &draft.html, NOTE_TAG);
        let refused = matches!(&created, Err((_, true)));
        let mut warnings =
            self.zotero_finish_authorization(&server_id, &key, authorization, refused);
        let mut outcome = match created {
            Ok(note_key) => json!({"status":"written","noteKey":note_key,"verified":false,
                "parentKey":parent_key,"fingerprint":draft.fingerprint,"authorization":authorization,
                "message":"Zotero 已返回新子笔记的标识，正在核对。"}),
            Err((mut outcome, _)) => {
                outcome["message"] = json!(redact(text(&outcome, "message"), &[&key]));
                if matches!(
                    text(&outcome, "category"),
                    "timeout" | "network" | "service" | "unexpected-response"
                ) {
                    outcome["status"] = json!("unknown");
                    outcome["needsVerification"] = json!(true);
                    outcome["message"] = json!(
                        "保存结果尚未确认，本地问答已保留。请核对保存结果；不会自动重发创建请求。"
                    );
                }
                outcome
            }
        };
        if text(&outcome, "status") == "written" || text(&outcome, "status") == "unknown" {
            if let Ok(existing) = self.reading_zotero_children(&draft) {
                if existing["verifiedNoteKey"].is_string() {
                    outcome["status"] = json!("written");
                    outcome["noteKey"] = existing["verifiedNoteKey"].clone();
                    outcome["verified"] = json!(true);
                    outcome["needsVerification"] = json!(false);
                    outcome["message"] = json!("已在 Zotero 中新建子笔记，并在重新读取时确认。");
                } else if existing["duplicateNoteKey"].is_string() {
                    outcome["noteKey"] = existing["duplicateNoteKey"].clone();
                    outcome["verified"] = json!(false);
                    outcome["needsVerification"] = json!(true);
                    outcome["message"] = json!("已发现本轮操作标识，但原指纹或正文尚未确认。没有重新创建，请核对保存结果。");
                }
            }
        }
        let state = match text(&outcome, "status") {
            "written" => "written",
            "unknown" => "unknown",
            _ => "failed",
        };
        let recorded = match self.reading_zotero_record(&draft, state, &outcome) {
            Ok(()) => true,
            Err(error) => {
                warnings.push(format!(
                    "本地保存状态未能确认：{error}。再次打开时请先核对 Zotero 中的笔记标识。"
                ));
                false
            }
        };
        outcome["recorded"] = json!(recorded);
        outcome["warnings"] = json!(warnings);
        Ok(kept(outcome))
    }

    fn reading_zotero_reconcile(&self, args: &Value) -> CoreResult<Value> {
        let turn = self.reading_zotero_turn(args)?;
        let mut draft = self.reading_zotero_draft(turn, required(args, "targetPaperId")?)?;
        let prior = operation(&draft.turn.session, &draft.operation_id)?;
        if let Some(prior) = &prior {
            let fingerprint = text(prior, "fingerprint");
            if fingerprint.len() != 64 || !fingerprint.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err("保存问答：上次操作指纹格式无效，未覆盖原保存记录。".into());
            }
            // Reconcile the original create, even if a late receipt updated model metadata.
            draft.fingerprint = fingerprint.to_string();
            draft.marker = text(prior, "marker").to_string();
        }
        let kept = |mut outcome: Value| {
            outcome["localKept"] = json!(true);
            outcome["operationId"] = json!(draft.operation_id);
            outcome["sessionId"] = draft.turn.session["id"].clone();
            outcome["messageId"] = draft.turn.message["id"].clone();
            outcome["attemptId"] = draft.turn.attempt["id"].clone();
            outcome
        };
        let (capability, server) = self.zotero_write_capability();
        if server.is_none() {
            return Ok(kept(
                json!({"status":"unknown","needsVerification":true,"message":capability["message"]}),
            ));
        }
        let existing = self.reading_zotero_children(&draft)?;
        if existing["verifiedNoteKey"].is_string() {
            let outcome = json!({"status":"written","noteKey":existing["verifiedNoteKey"],
                "verified":true,"needsVerification":false,"message":"已在 Zotero 中核对到本轮回答的子笔记，没有重新写入。"});
            if prior.is_some() {
                self.reading_zotero_record(&draft, "written", &outcome)?;
            }
            return Ok(kept(outcome));
        }
        if existing["duplicateNoteKey"].is_string() {
            let outcome = json!({"status":"unknown","noteKey":existing["duplicateNoteKey"],"verified":false,
                "needsVerification":true,"message":"已找到本轮操作标识，但原完整指纹或正文未匹配，不能确认是预览内容。没有重新创建。"});
            if let Some(prior) = &prior {
                self.reading_zotero_record(
                    &draft,
                    if text(prior, "state") == "written" {
                        "written"
                    } else {
                        "unknown"
                    },
                    &outcome,
                )?;
            }
            return Ok(kept(outcome));
        }
        let Some(prior) = prior else {
            return Ok(kept(
                json!({"status":"not-attempted","needsVerification":false,
                "message":"本轮没有创建请求记录，Zotero 中也没有相应笔记标识。"}),
            ));
        };
        if text(&prior, "state") == "authorizing" && reading::owner_alive(&prior) == Some(false) {
            let outcome = json!({"status":"not-created","needsVerification":false,
                "message":"上次进程在发出创建请求前已退出，完整子笔记列表也未发现对应标识。请重新预览并逐次确认。"});
            self.reading_zotero_record(&draft, "failed", &outcome)?;
            return Ok(kept(outcome));
        }
        if text(&prior, "state") == "failed" {
            return Ok(kept(
                json!({"status":"not-created","needsVerification":false,
                "message":"上次请求已明确未创建笔记；本地问答保持完整。"}),
            ));
        }
        Ok(kept(
            json!({"status":"unknown","needsVerification":true,"noteKey":prior["noteKey"],
            "message":"完整子笔记列表中尚未发现相应标识，仍不能确认上次创建结果。没有重发请求；请在 Zotero 中核对。"}),
        ))
    }
}
