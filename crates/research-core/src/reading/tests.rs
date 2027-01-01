use super::*;
use crate::test_support;
use std::fs;

fn create(core: &Core, name: &str) -> Value {
    core.call(
        "reading.create",
        json!({"id":name,"title":"Neutral synthetic reading","paperId":"fixture-paper"}),
    )
    .unwrap()["session"]
        .clone()
}

fn source(version: &str) -> Value {
    json!({"workspaceId":"fixture-workspace","libraryIdentity":"fixture-library","libraryScope":"user","paperId":"fixture-paper","itemKey":"PAPER001","attachmentKey":"ATTACH01","contentSha256":version,"contentStatus":"current","extractionMethod":"pdf-text","extractionVersion":"fixture-1","checkedAt":"2026-01-01T00:00:00Z"})
}

#[test]
fn save_047_keeps_body_citations_and_sources_without_rewriting_old_evidence_blocks() {
    let (_temp, core) = test_support::core();
    create(&core, "save047-session");
    start(&core, "save047-session", "save047-old");
    event(&core, "save047-session", "save047-old", 1, "completed", "Saved original answer [E1].");
    {
        let db = core.db.lock().unwrap();
        let raw: String = db.query_row("SELECT data FROM reading_notes WHERE session_id='save047-session'", [], |row| row.get(0)).unwrap();
        let mut data: Value = serde_json::from_str(&raw).unwrap();
        let legacy = text(&data["blocks"][0], "baseContent").replace("\n\n**生成配置与状态**\n", "\n\n**对应证据**\n\n- Historical retained source text.\n\n**生成配置与状态**\n");
        data["blocks"][0]["baseContent"] = json!(legacy);
        data["blocks"][0]["content"] = json!(legacy);
        db.execute("UPDATE reading_notes SET data=?1 WHERE session_id='save047-session'", [data.to_string()]).unwrap();
    }
    let before = get(&core, "save047-session");
    start(&core, "save047-session", "save047-next");
    event(&core, "save047-session", "save047-next", 1, "completed", "New answer retains its body citation [E1].");
    let after = get(&core, "save047-session");
    assert_eq!(after["note"]["blocks"][0], before["note"]["blocks"][0]);
    assert_eq!(after["attempts"][0], before["attempts"][0]);
    assert_eq!(after["messages"][1], before["messages"][1]);
    assert!(!text(&after["note"]["blocks"][1], "content").contains("**对应证据**"));
    assert!(text(&after["note"]["blocks"][1], "content").contains("body citation [E1]"));
    assert_eq!(after["attempts"][1]["context"]["items"][0]["reference"], "E1");
    assert_eq!(after["attempts"][1]["sources"][0]["contentSha256"], "old-hash");
}

fn start(core: &Core, session_id: &str, attempt_id: &str) -> Value {
    core.call("reading.begin",json!({"sessionId":session_id,"attemptId":attempt_id,"question":"What does the neutral fixture demonstrate?","context":{"items":[{"reference":"E1","paperId":"fixture-paper","attachmentKey":"ATTACH01","quote":"A synthetic fixture has no research claim.","page":2,"pageLinkable":true,"quoteSource":"pdf-text"}]},"sources":[source("old-hash")],"generation":{"requested":{"model":"chosen-fixture","reasoningEffort":"high"}}})).unwrap()
}

fn event(
    core: &Core,
    session_id: &str,
    attempt_id: &str,
    sequence: i64,
    status: &str,
    answer: &str,
) -> Value {
    core.call("reading.event",json!({"sessionId":session_id,"attemptId":attempt_id,"sequence":sequence,"eventId":format!("event-{sequence}"),"status":status,"text":answer})).unwrap()
}

fn get(core: &Core, session_id: &str) -> Value {
    core.call("reading.get", json!({"sessionId":session_id}))
        .unwrap()
}

#[test]
fn history_exposes_reading_clues_without_changing_saved_records() {
    let (_temp, core) = test_support::core();
    let session = core.call("reading.create", json!({"id":"history-clues","title":"Saved A discussion","paperId":"fixture-paper","readerState":{"page":8,"attachment":{"paperId":"fixture-paper","attachmentKey":"ATTACH01"}}})).unwrap()["session"].clone();
    let started = start(&core, "history-clues", "history-attempt");
    event(&core, "history-clues", "history-attempt", 1, "completed", "Synthetic answer");
    let note = get(&core, "history-clues")["note"].clone();
    core.call("reading.note.update", json!({"sessionId":"history-clues","expectedRevision":note["revision"],"humanContent":"Review Table 3\n before trusting the assumption."})).unwrap();
    // Replaying the same begin does not add another question to the history count.
    assert_eq!(start(&core, "history-clues", "history-attempt")["assistantMessageId"], started["assistantMessageId"]);
    let before = get(&core, "history-clues");
    let list = core.call("reading.list", json!({"paperId":"fixture-paper"})).unwrap();
    let listed = &list["items"][0];
    assert_eq!(listed["id"], session["id"]);
    assert_eq!(listed["turnCount"], 1);
    assert_eq!(listed["lastPage"], 8);
    assert_eq!(listed["humanPreview"], "Review Table 3 before trusting the assum");
    assert_eq!(get(&core, "history-clues"), before);
    assert!(core.call("reading.list", json!({"paperId":"another-paper"})).unwrap()["items"].as_array().unwrap().is_empty());
}

#[test]
fn empty_history_keeps_an_unknown_page_distinct_from_page_one() {
    let (_temp, core) = test_support::core();
    create(&core, "empty-history");
    let listed = core.call("reading.list", json!({})).unwrap();
    assert_eq!(listed["items"][0]["turnCount"], 0);
    assert!(listed["items"][0]["lastPage"].is_null());
    assert_eq!(listed["items"][0]["humanPreview"], "");
}

#[test]
fn twenty_user_rounds_save_complete_evidence_and_reopen() {
    let (temp, core) = test_support::core();
    let session = create(&core, "twenty-rounds");
    let mut previous = String::new();
    for round in 1..=20 {
        let question = if round == 1 {
            "Explain the synthetic source.".to_string()
        } else {
            format!(
                "Continue the explanation from round {}: {previous}",
                round - 1
            )
        };
        let quote = format!(
            "Synthetic passage {round}. {} END-{round}",
            "neutral ".repeat(2000)
        );
        let context = json!({"items":[{"reference":"E1","paperId":"fixture-paper","attachmentKey":"ATTACH01","quote":quote,"page":2,"pageLinkable":true}],"previousAnswer":previous,"round":round});
        let record =
            json!({"purpose":"连续问答模拟","context":context,"sentAt":format!("round-{round}")});
        let attempt_id = format!("round-{round}");
        let began=core.call("reading.begin",json!({"sessionId":session["id"],"attemptId":attempt_id,"requestId":format!("request-{round}"),"question":question,"context":context,"contextRecord":record,"sources":[source("old-hash")],"generation":{"requested":{"model":"fixture-model","reasoningEffort":"medium"},"configurationSource":"test"}})).unwrap();
        assert_eq!(began["messages"].as_array().unwrap().len(), round * 2);
        event(
            &core,
            "twenty-rounds",
            &attempt_id,
            1,
            "generating",
            "Partial synthetic explanation.",
        );
        previous = format!("Synthetic answer {round} follows the supplied passage [E1].");
        event(
            &core,
            "twenty-rounds",
            &attempt_id,
            2,
            "completed",
            &previous,
        );
        let saved = get(&core, "twenty-rounds");
        assert_eq!(saved["attempts"][round - 1]["context"], context);
        assert_eq!(saved["attempts"][round - 1]["contextRecord"], record);
        assert_eq!(saved["note"]["blocks"].as_array().unwrap().len(), round);
        assert_eq!(saved["messages"][round * 2 - 1]["status"], "completed");
    }
    core.call("reading.save",json!({"sessionId":"twenty-rounds","draft":"Next question draft","providerThreadId":"provider-fixture-thread","readerState":{"attachmentKey":"ATTACH01","page":7,"scroll":0.4},"layout":{"agentWidth":410}})).unwrap();
    let before = get(&core, "twenty-rounds");
    let note_id = before["note"]["id"].clone();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(
        reopened.call("reading.recover", json!({})).unwrap()["recovered"],
        0
    );
    let after = get(&reopened, "twenty-rounds");
    assert_eq!(
        after["messages"].as_array().unwrap().len(),
        40,
        "20 user questions and 20 responses"
    );
    assert_eq!(after["attempts"].as_array().unwrap().len(), 20);
    assert_eq!(after["messages"], before["messages"]);
    assert_eq!(after["attempts"], before["attempts"]);
    assert_eq!(after["note"]["id"], note_id);
    assert_eq!(after["session"]["draft"], "Next question draft");
    assert_eq!(after["session"]["readerState"]["page"], 7);
    assert_eq!(
        after["session"]["providerThreadId"],
        "provider-fixture-thread"
    );
    assert!(text(&after["attempts"][0]["context"]["items"][0], "quote").contains("END-1"), "old evidence was not shortened");
    assert!(text(&after["attempts"][19]["context"]["items"][0], "quote").contains("END-20"));
    assert!(!text(&after["note"], "content").contains("**对应证据**"));
    assert!(text(&after["note"], "content").contains("Synthetic answer 20 follows the supplied passage [E1]."));
    assert_eq!(after["note"]["projectionStatus"], "saved");
}

#[test]
fn cancellation_keeps_partial_and_late_completion_cannot_reverse_it() {
    let (_temp, core) = test_support::core();
    create(&core, "cancel-session");
    start(&core, "cancel-session", "cancel-attempt");
    event(
        &core,
        "cancel-session",
        "cancel-attempt",
        1,
        "generating",
        "Saved partial response",
    );
    let stopped = core
        .call(
            "reading.cancel",
            json!({"sessionId":"cancel-session","attemptId":"cancel-attempt"}),
        )
        .unwrap();
    assert_eq!(stopped["attempt"]["status"], "cancelled");
    assert_eq!(
        event(
            &core,
            "cancel-session",
            "cancel-attempt",
            999,
            "completed",
            "Late response"
        )["applied"],
        false
    );
    let saved = get(&core, "cancel-session");
    assert_eq!(saved["attempts"][0]["text"], "Saved partial response");
    assert_eq!(saved["messages"][1]["status"], "cancelled");
    assert!(text(&saved["note"], "content").contains("已取消，部分内容"));
}

#[test]
fn duplicate_and_out_of_order_events_do_not_repeat_or_replace_text() {
    let (_temp, core) = test_support::core();
    create(&core, "sequence-session");
    start(&core, "sequence-session", "sequence-attempt");
    event(
        &core,
        "sequence-session",
        "sequence-attempt",
        2,
        "generating",
        "abc",
    );
    assert_eq!(
        event(
            &core,
            "sequence-session",
            "sequence-attempt",
            1,
            "generating",
            "older"
        )["applied"],
        false
    );
    let duplicate=core.call("reading.event",json!({"sessionId":"sequence-session","attemptId":"sequence-attempt","sequence":3,"eventId":"event-2","text":"abcabc"})).unwrap();
    assert_eq!(duplicate["reason"], "duplicate-event");
    assert_eq!(get(&core, "sequence-session")["attempts"][0]["text"], "abc");
    event(
        &core,
        "sequence-session",
        "sequence-attempt",
        4,
        "completed",
        "abc final",
    );
    assert_eq!(
        event(
            &core,
            "sequence-session",
            "sequence-attempt",
            5,
            "failed",
            "bad"
        )["applied"],
        false
    );
}

#[test]
fn retry_reuses_logical_messages_and_preserves_failed_attempt() {
    let (_temp, core) = test_support::core();
    create(&core, "retry-session");
    let began = start(&core, "retry-session", "first-attempt");
    event(
        &core,
        "retry-session",
        "first-attempt",
        1,
        "failed",
        "Partial before network failure",
    );
    let next=core.call("reading.begin",json!({"sessionId":"retry-session","attemptId":"second-attempt","retryMessageId":began["assistantMessageId"],"context":{"items":[]},"sources":[source("new-hash")]})).unwrap();
    assert_eq!(next["assistantMessageId"], began["assistantMessageId"]);
    assert_eq!(next["messages"].as_array().unwrap().len(), 2);
    assert_eq!(
        event(
            &core,
            "retry-session",
            "first-attempt",
            99,
            "completed",
            "late old answer"
        )["applied"],
        false
    );
    event(
        &core,
        "retry-session",
        "second-attempt",
        1,
        "completed",
        "new answer",
    );
    let saved = get(&core, "retry-session");
    assert_eq!(saved["attempts"].as_array().unwrap().len(), 2);
    assert_eq!(saved["attempts"][0]["status"], "failed");
    assert_eq!(saved["attempts"][0]["supersededBy"], "second-attempt");
    assert_eq!(
        saved["attempts"][0]["sources"][0]["contentSha256"],
        "old-hash"
    );
    assert_eq!(
        saved["attempts"][1]["sources"][0]["contentSha256"],
        "new-hash"
    );
    assert_eq!(saved["note"]["blocks"].as_array().unwrap().len(), 1);
    assert_eq!(saved["messages"][1]["text"], "new answer");
}

#[test]
fn orphan_recovery_preserves_text_and_never_interrupts_live_owner() {
    let (temp, core) = test_support::core();
    create(&core, "orphan-session");
    create(&core, "live-session");
    start(&core, "orphan-session", "orphan-attempt");
    start(&core, "live-session", "live-attempt");
    event(
        &core,
        "orphan-session",
        "orphan-attempt",
        1,
        "generating",
        "partial before exit",
    );
    core.db.lock().unwrap().execute("UPDATE reading_attempts SET data=json_set(data,'$.ownerPid',0) WHERE id='orphan-attempt'",[]).unwrap();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let recovered = reopened.call("reading.recover", json!({})).unwrap();
    assert_eq!(recovered["recovered"], 1);
    assert_eq!(recovered["inferenceRestarted"], false);
    assert_eq!(
        get(&reopened, "orphan-session")["messages"][1]["status"],
        "interrupted"
    );
    assert_eq!(
        get(&reopened, "orphan-session")["messages"][1]["text"],
        "partial before exit"
    );
    assert_eq!(
        get(&reopened, "live-session")["messages"][1]["status"],
        "generating"
    );
    assert_eq!(
        reopened.call("reading.recover", json!({})).unwrap()["recovered"],
        0
    );
}

#[test]
fn managed_block_conflict_retains_human_additions_and_both_answers() {
    let (_temp, core) = test_support::core();
    create(&core, "human-session");
    let began = start(&core, "human-session", "human-first");
    event(
        &core,
        "human-session",
        "human-first",
        1,
        "completed",
        "first generated answer",
    );
    core.call(
        "reading.note.update",
        json!({"sessionId":"human-session","humanContent":"My research question remains."}),
    )
    .unwrap();
    core.call("reading.note.update",json!({"sessionId":"human-session","messageId":began["assistantMessageId"],"content":"My corrected block."})).unwrap();
    core.call("reading.begin",json!({"sessionId":"human-session","attemptId":"human-second","retryMessageId":began["assistantMessageId"],"context":{},"sources":[]})).unwrap();
    event(
        &core,
        "human-session",
        "human-second",
        1,
        "completed",
        "new generated answer",
    );
    let saved = get(&core, "human-session");
    assert_eq!(saved["note"]["blocks"][0]["content"], "My corrected block.");
    assert!(
        text(&saved["note"]["blocks"][0]["conflict"], "incoming").contains("new generated answer")
    );
    assert_eq!(
        saved["note"]["humanContent"],
        "My research question remains."
    );
    core.call("reading.note.update",json!({"sessionId":"human-session","messageId":began["assistantMessageId"],"resolution":"merge","content":"Human merged version."})).unwrap();
    let resolved = get(&core, "human-session");
    assert_eq!(
        resolved["note"]["blocks"][0]["content"],
        "Human merged version."
    );
    assert!(resolved["note"]["blocks"][0]["conflict"].is_null());
    assert!(resolved["note"]["blocks"][0]["resolvedConflict"].is_object());
}

#[test]
fn independent_note_edit_is_never_overwritten_by_new_generation() {
    let (_temp, core) = test_support::core();
    let session = create(&core, "document-session");
    start(&core, "document-session", "document-first");
    event(
        &core,
        "document-session",
        "document-first",
        1,
        "completed",
        "first answer",
    );
    core.call("notes.save",json!({"id":session["noteId"],"paperId":"fixture-paper","title":"My note","content":"Independent document edit."})).unwrap();
    start(&core, "document-session", "document-second");
    event(
        &core,
        "document-session",
        "document-second",
        1,
        "completed",
        "second answer",
    );
    let conflict = get(&core, "document-session");
    assert_eq!(conflict["note"]["content"], "Independent document edit.");
    assert!(text(&conflict["note"]["contentConflict"], "incoming").contains("second answer"));
    core.call(
        "reading.note.update",
        json!({"sessionId":"document-session","resolution":"local"}),
    )
    .unwrap();
    assert!(get(&core, "document-session")["note"]["contentConflict"].is_null());
    start(&core, "document-session", "document-third");
    event(
        &core,
        "document-session",
        "document-third",
        1,
        "completed",
        "third answer",
    );
    assert_eq!(
        get(&core, "document-session")["note"]["content"],
        "Independent document edit."
    );
}

#[test]
fn database_save_succeeds_when_markdown_projection_fails_and_reopen_repairs() {
    let (temp, core) = test_support::core();
    let session = create(&core, "projection-session");
    start(&core, "projection-session", "projection-attempt");
    let path = core
        .paths
        .notes()
        .join(format!("{}.md", text(&session, "noteId")));
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let saved = event(
        &core,
        "projection-session",
        "projection-attempt",
        1,
        "completed",
        "Database reliable answer.",
    );
    assert_eq!(saved["localSaved"], true);
    assert_eq!(saved["projection"]["status"], "failed");
    assert_eq!(
        get(&core, "projection-session")["attempts"][0]["status"],
        "completed"
    );
    fs::remove_dir(&path).unwrap();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert!(fs::read_to_string(&path)
        .unwrap()
        .contains("Database reliable answer."));
    assert_eq!(
        get(&reopened, "projection-session")["note"]["projectionStatus"],
        "saved"
    );
}

#[test]
fn independent_markdown_edit_is_retained_as_projection_conflict() {
    let (_temp, core) = test_support::core();
    let session = create(&core, "file-session");
    start(&core, "file-session", "file-attempt");
    let path = core
        .paths
        .notes()
        .join(format!("{}.md", text(&session, "noteId")));
    fs::write(&path, "Independent Markdown text.").unwrap();
    let saved = event(
        &core,
        "file-session",
        "file-attempt",
        1,
        "completed",
        "New database answer.",
    );
    assert_eq!(saved["projection"]["status"], "conflict");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "Independent Markdown text."
    );
    assert!(text(&get(&core, "file-session")["note"], "content").contains("New database answer."));
}

#[test]
fn failed_transaction_rolls_back_event_identity_and_can_retry_same_change() {
    let (_temp, core) = test_support::core();
    create(&core, "rollback-session");
    start(&core, "rollback-session", "rollback-attempt");
    event(
        &core,
        "rollback-session",
        "rollback-attempt",
        1,
        "generating",
        "Committed partial.",
    );
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fixture_note_failure BEFORE UPDATE ON notes BEGIN SELECT RAISE(ABORT,'fixture failure'); END;").unwrap();
    assert!(core.call("reading.event",json!({"sessionId":"rollback-session","attemptId":"rollback-attempt","sequence":2,"eventId":"stable-event","text":"Complete text.","status":"completed"})).is_err());
    assert_eq!(
        get(&core, "rollback-session")["attempts"][0]["text"],
        "Committed partial."
    );
    core.db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fixture_note_failure;")
        .unwrap();
    let retried=core.call("reading.event",json!({"sessionId":"rollback-session","attemptId":"rollback-attempt","sequence":2,"eventId":"stable-event","text":"Complete text.","status":"completed"})).unwrap();
    assert_eq!(retried["applied"], true);
}

#[test]
fn stale_session_revision_cannot_replace_another_windows_draft() {
    let (_temp, core) = test_support::core();
    let session = create(&core, "draft-session");
    core.call("reading.save",json!({"sessionId":"draft-session","expectedRevision":session["revision"],"draft":"first window"})).unwrap();
    assert!(core.call("reading.save",json!({"sessionId":"draft-session","expectedRevision":session["revision"],"draft":"stale second window"})).is_err());
    assert_eq!(
        get(&core, "draft-session")["session"]["draft"],
        "first window"
    );
}

#[test]
fn invalidated_sources_cannot_start_new_requests_and_old_snapshots_remain() {
    let (_temp, core) = test_support::core();
    create(&core, "source-session");
    for status in ["deleted", "replaced", "unavailable", "unverified"] {
        let mut snapshot = source("old-hash");
        snapshot["contentStatus"] = json!(status);
        assert!(core.call("reading.begin",json!({"sessionId":"source-session","attemptId":format!("source-{status}"),"question":"question","context":{},"sources":[snapshot]})).is_err());
    }
    assert!(get(&core, "source-session")["messages"]
        .as_array()
        .unwrap()
        .is_empty());
    start(&core, "source-session", "source-first");
    event(
        &core,
        "source-session",
        "source-first",
        1,
        "completed",
        "old evidence answer",
    );
    assert_eq!(
        get(&core, "source-session")["attempts"][0]["sources"][0]["contentSha256"],
        "old-hash"
    );
}

#[test]
fn generation_audit_keeps_requested_sent_and_unknown_confirmation_distinct() {
    let (_temp, core) = test_support::core();
    create(&core, "audit-session");
    start(&core, "audit-session", "audit-attempt");
    let saved=core.call("reading.event",json!({"sessionId":"audit-session","attemptId":"audit-attempt","sequence":1,"text":"answer","status":"completed","generation":{"requested":{"model":"wrong-new-choice"},"sent":{"model":"sent-fixture","reasoningEffort":"high"},"confirmed":{"model":null,"reasoningEffort":null},"capabilitySource":"fixture protocol"}})).unwrap();
    assert_eq!(
        saved["attempt"]["generation"]["requested"]["model"],
        "chosen-fixture"
    );
    assert_eq!(
        saved["attempt"]["generation"]["sent"]["model"],
        "sent-fixture"
    );
    assert!(saved["attempt"]["generation"]["confirmed"]["model"].is_null());
}

#[test]
fn legacy_import_is_idempotent_and_does_not_invent_evidence_or_completion() {
    let (_temp, core) = test_support::core();
    let args = json!({"id":"legacy-session","title":"Imported conversation","legacyMessages":[{"role":"user","text":"old question"},{"role":"assistant","text":"old partial answer"}],"legacyContext":{"paperId":"old-paper","page":99},"sources":[]});
    core.call("reading.create", args.clone()).unwrap();
    assert_eq!(core.call("reading.create", args).unwrap()["reused"], true);
    let saved = get(&core, "legacy-session");
    assert_eq!(saved["messages"].as_array().unwrap().len(), 2);
    assert_eq!(saved["messages"][1]["status"], "interrupted");
    assert_eq!(saved["session"]["legacyContextCandidate"]["page"], 99);
    assert!(saved["attempts"][0]["context"].is_null());
    assert!(saved["attempts"][0]["sources"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!text(&saved["note"], "content").contains("/page/99"));
}

#[test]
fn repeated_begin_is_idempotent_but_different_request_cannot_reuse_attempt() {
    let (_temp, core) = test_support::core();
    create(&core, "begin-session");
    start(&core, "begin-session", "stable-attempt");
    assert_eq!(
        start(&core, "begin-session", "stable-attempt")["reused"],
        true
    );
    assert_eq!(
        get(&core, "begin-session")["messages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(core.call("reading.begin",json!({"sessionId":"begin-session","attemptId":"stable-attempt","question":"different question","context":{},"sources":[]})).is_err());
}

#[test]
fn request_prompt_and_history_range_are_saved_without_changing_the_question() {
    let (_temp, core) = test_support::core();
    create(&core, "prompt-session");
    let prompt="[Local history window: message-1 through message-5]\nEarlier complete exchange.\n[Current user question]\nWhat follows?";
    core.call("reading.begin",json!({"sessionId":"prompt-session","attemptId":"prompt-attempt","question":"What follows?","requestPrompt":prompt,"context":{"items":[],"historyRange":{"messageIds":["message-1","message-5"],"version":2}},"sources":[]})).unwrap();
    let saved = get(&core, "prompt-session");
    assert_eq!(saved["messages"][0]["text"], "What follows?");
    assert_eq!(saved["attempts"][0]["requestPrompt"], prompt);
    assert_eq!(
        saved["attempts"][0]["context"]["historyRange"]["version"],
        2
    );
}

#[test]
fn legacy_user_receipt_is_preserved_without_using_current_context_candidates() {
    let (_temp, core) = test_support::core();
    let record = json!({"context":{"items":[{"quote":"Original saved user evidence.","page":4,"pageLinkable":true,"paperId":"old-paper","attachmentKey":"OLDATT01"}]},"receipt":{"promptCharacters":300}});
    core.call("reading.create",json!({"id":"legacy-evidence","legacyMessages":[{"role":"user","text":"question","contextRecord":record},{"role":"assistant","text":"answer"}],"legacyContext":{"page":99}})).unwrap();
    let saved = get(&core, "legacy-evidence");
    assert_eq!(saved["attempts"][0]["contextRecord"], record);
    assert_eq!(saved["messages"][1]["contextRecord"], record);
    assert_eq!(saved["attempts"][0]["contextRecord"]["context"]["items"][0]["quote"], "Original saved user evidence.");
    assert!(!text(&saved["note"], "content").contains("**对应证据**"));
    assert!(!text(&saved["note"], "content").contains("/page/4"));
}

#[test]
fn concurrent_stream_and_cancel_leave_a_terminal_cancelled_attempt() {
    let (_temp, core) = test_support::core();
    create(&core, "concurrent-session");
    start(&core, "concurrent-session", "concurrent-attempt");
    let core = std::sync::Arc::new(core);
    let writer = core.clone();
    let thread = std::thread::spawn(move || {
        for sequence in 1..=40 {
            writer.call("reading.event",json!({"sessionId":"concurrent-session","attemptId":"concurrent-attempt","sequence":sequence,"text":format!("partial {sequence}")})).unwrap();
        }
    });
    core.call(
        "reading.cancel",
        json!({"sessionId":"concurrent-session","attemptId":"concurrent-attempt"}),
    )
    .unwrap();
    thread.join().unwrap();
    assert_eq!(
        get(&core, "concurrent-session")["attempts"][0]["status"],
        "cancelled"
    );
    assert_eq!(
        event(
            &core,
            "concurrent-session",
            "concurrent-attempt",
            999,
            "completed",
            "late completion"
        )["applied"],
        false
    );
}

#[test]
fn empty_completed_answer_is_saved_as_failure_with_original_question() {
    let (_temp, core) = test_support::core();
    create(&core, "empty-session");
    start(&core, "empty-session", "empty-attempt");
    let result = event(&core, "empty-session", "empty-attempt", 1, "completed", "");
    assert_eq!(result["attempt"]["status"], "failed");
    assert_eq!(
        get(&core, "empty-session")["messages"][0]["text"],
        "What does the neutral fixture demonstrate?"
    );
}

#[test]
fn a_page_without_a_pinned_content_snapshot_remains_unlinkable() {
    let (_temp, core) = test_support::core();
    create(&core, "page-session");
    core.call("reading.begin",json!({"sessionId":"page-session","attemptId":"page-attempt","question":"Question","context":{"items":[{"reference":"E1","paperId":"fixture-paper","attachmentKey":"ATTACH01","quote":"unverified source version","page":8,"pageLinkable":true}]},"sources":[]})).unwrap();
    event(
        &core,
        "page-session",
        "page-attempt",
        1,
        "completed",
        "answer",
    );
    let saved = get(&core, "page-session");
    assert_eq!(saved["attempts"][0]["context"]["items"][0]["page"], 8);
    assert!(!text(&saved["note"], "content").contains("/page/8"));
}

#[test]
fn creation_preserves_legacy_unsent_draft_and_initial_reader_state_on_reopen() {
    let (temp, core) = test_support::core();
    let workspace = json!({"messages":[{"role":"user","text":"previous question"},{"role":"assistant","text":"previous answer","status":"completed"}],"prompt":"Unsent draft from the old workspace.","readerState":{"attachmentKey":"OLDATT01","page":9,"scroll":0.3}});
    core.call("reading.create",json!({"id":"legacy-initial-state","legacyMessages":workspace["messages"],"draft":workspace["prompt"],"readerState":workspace["readerState"]})).unwrap();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let saved = get(&reopened, "legacy-initial-state");
    assert_eq!(saved["session"]["draft"], workspace["prompt"]);
    assert_eq!(saved["session"]["readerState"], workspace["readerState"]);
    assert_eq!(saved["messages"].as_array().unwrap().len(), 2);
    let repeated = reopened
        .call(
            "reading.create",
            json!({"id":"legacy-initial-state","draft":"different import draft"}),
        )
        .unwrap();
    assert_eq!(repeated["session"]["draft"], workspace["prompt"]);
}

#[test]
fn creation_rejects_invalid_initial_draft_or_reader_state_without_creating_notes() {
    let (_temp, core) = test_support::core();
    assert!(core
        .call("reading.create", json!({"id":"invalid-draft","draft":7}))
        .is_err());
    assert!(core
        .call(
            "reading.create",
            json!({"id":"invalid-position","readerState":[1,2]})
        )
        .is_err());
    assert!(core.call("reading.list", json!({})).unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(core.call("notes.list", json!({})).unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn receipt_after_cancel_archives_actual_parameters_without_reviving_output() {
    let (_temp, core) = test_support::core();
    create(&core, "receipt-cancel");
    start(&core, "receipt-cancel", "receipt-cancel-attempt");
    event(
        &core,
        "receipt-cancel",
        "receipt-cancel-attempt",
        1,
        "generating",
        "Cancelled partial remains.",
    );
    core.call(
        "reading.cancel",
        json!({"sessionId":"receipt-cancel","attemptId":"receipt-cancel-attempt"}),
    )
    .unwrap();
    let before = get(&core, "receipt-cancel");
    let result=core.call("reading.receipt",json!({"sessionId":"receipt-cancel","attemptId":"receipt-cancel-attempt","receipt":{"threadId":"actual-thread","turn":{"id":"actual-turn","status":"running"},"uiOperationId":"receipt-cancel-attempt","promptCharacters":345,"model":"raw-reported-model","text":"Late output must not revive.","authorization":"fixture-sensitive-value"},"generation":{"requested":{"model":"different-late-choice"},"sent":{"model":"actual-sent-model","reasoningEffort":"high"},"confirmed":{"model":null,"reasoningEffort":null}},"contextRecord":{"context":before["attempts"][0]["context"],"receipt":{"promptCharacters":345}}})).unwrap();
    assert_eq!(result["applied"], true);
    assert_eq!(result["attempt"]["status"], "cancelled");
    assert_eq!(result["attempt"]["text"], before["attempts"][0]["text"]);
    assert_eq!(
        result["attempt"]["sequence"],
        before["attempts"][0]["sequence"]
    );
    assert_eq!(
        result["attempt"]["generation"]["requested"]["model"],
        "chosen-fixture"
    );
    assert_eq!(
        result["attempt"]["generation"]["sent"]["model"],
        "actual-sent-model"
    );
    assert!(result["attempt"]["generation"]["confirmed"]["model"].is_null());
    assert_eq!(result["attempt"]["providerThreadId"], "actual-thread");
    assert_eq!(result["attempt"]["providerTurnId"], "actual-turn");
    assert!(result["attempt"]["requestReceipt"].get("text").is_none());
    assert!(result["attempt"]["requestReceipt"]
        .get("authorization")
        .is_none());
    assert!(text(&result["note"], "content").contains("actual-sent-model"));
    assert!(text(&result["note"], "content").contains("Cancelled partial remains."));
    assert_eq!(result["attempt"]["sources"][0]["libraryIdentity"], "fixture-library");
}

#[test]
fn receipt_for_superseded_attempt_cannot_change_new_attempt_or_managed_note() {
    let (_temp, core) = test_support::core();
    create(&core, "receipt-retry");
    let first = start(&core, "receipt-retry", "receipt-old");
    event(
        &core,
        "receipt-retry",
        "receipt-old",
        1,
        "failed",
        "old partial",
    );
    core.call("reading.begin",json!({"sessionId":"receipt-retry","attemptId":"receipt-new","retryMessageId":first["assistantMessageId"],"context":{},"sources":[]})).unwrap();
    event(
        &core,
        "receipt-retry",
        "receipt-new",
        1,
        "completed",
        "new completed answer",
    );
    let before = get(&core, "receipt-retry");
    let persisted_before: String = core.db.lock().unwrap().query_row(
        "SELECT data FROM reading_notes WHERE session_id='receipt-retry'", [], |row| row.get(0),
    ).unwrap();
    let result=core.call("reading.receipt",json!({"sessionId":"receipt-retry","attemptId":"receipt-old","receipt":{"threadId":"old-provider-thread","turnId":"old-provider-turn"},"generation":{"sent":{"model":"old-sent-model"}}})).unwrap();
    assert_eq!(result["currentAttempt"], false);
    assert!(result["note"].is_null());
    let after = get(&core, "receipt-retry");
    assert_eq!(after["attempts"][1], before["attempts"][1]);
    assert_eq!(after["messages"][1], before["messages"][1]);
    let persisted_after: String = core.db.lock().unwrap().query_row(
        "SELECT data FROM reading_notes WHERE session_id='receipt-retry'", [], |row| row.get(0),
    ).unwrap();
    assert_eq!(persisted_after, persisted_before);
    let mut before_note = before["note"].clone();
    let mut after_note = after["note"].clone();
    before_note.as_object_mut().unwrap().remove("attempts");
    after_note.as_object_mut().unwrap().remove("attempts");
    assert_eq!(after_note, before_note);
    assert_eq!(after["note"]["attempts"][1], before["note"]["attempts"][1]);
    assert_eq!(after["note"]["attempts"][0]["generation"]["sent"]["model"], "old-sent-model");
    assert_eq!(
        after["attempts"][0]["generation"]["sent"]["model"],
        "old-sent-model"
    );
    assert_eq!(after["attempts"][0]["status"], "failed");
}

#[test]
fn receipt_duplicates_do_not_increment_attempt_or_note_revision() {
    let (_temp, core) = test_support::core();
    create(&core, "receipt-repeat");
    start(&core, "receipt-repeat", "receipt-repeat-attempt");
    let args = json!({"sessionId":"receipt-repeat","attemptId":"receipt-repeat-attempt","receipt":{"threadId":"thread","turnId":"turn"},"generation":{"sent":{"model":"sent-model"}}});
    core.call("reading.receipt", args.clone()).unwrap();
    let before = get(&core, "receipt-repeat");
    let repeat = core.call("reading.receipt", args).unwrap();
    assert_eq!(repeat["applied"], false);
    assert_eq!(repeat["reason"], "duplicate-receipt");
    let after = get(&core, "receipt-repeat");
    assert_eq!(after["attempts"], before["attempts"]);
    assert_eq!(after["note"], before["note"]);
    assert_eq!(
        after["attempts"][0]["receiptHistory"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[cfg(windows)]
#[test]
fn owner_birth_mismatch_recovers_only_the_old_owner_even_when_pid_is_alive() {
    let (_temp, core) = test_support::core();
    create(&core, "birth-old");
    create(&core, "birth-live");
    start(&core, "birth-old", "birth-old-attempt");
    start(&core, "birth-live", "birth-live-attempt");
    event(
        &core,
        "birth-old",
        "birth-old-attempt",
        1,
        "generating",
        "partial from old owner",
    );
    let observed = process_owner(std::process::id()).started_at.unwrap();
    let birth = observed
        .strip_prefix("windows-filetime:")
        .unwrap()
        .parse::<u64>()
        .unwrap();
    let different = format!("windows-filetime:{}", birth + 1);
    core.db.lock().unwrap().execute("UPDATE reading_attempts SET data=json_set(data,'$.ownerProcessStartedAt',?1) WHERE id='birth-old-attempt'",[different]).unwrap();
    let live_before = get(&core, "birth-live")["attempts"].clone();
    let result = core.call("reading.recover", json!({})).unwrap();
    assert_eq!(result["recovered"], 1);
    assert_eq!(
        get(&core, "birth-old")["attempts"][0]["status"],
        "interrupted"
    );
    assert_eq!(
        get(&core, "birth-old")["attempts"][0]["text"],
        "partial from old owner"
    );
    assert_eq!(
        get(&core, "birth-old")["attempts"][0]["ownerRecoveryReason"],
        "process-id-reused"
    );
    assert_eq!(get(&core, "birth-live")["attempts"], live_before);
    assert_eq!(result["liveOwners"], json!(["birth-live-attempt"]));
}

#[cfg(windows)]
#[test]
fn owner_birth_matching_current_process_is_preserved_without_revision_changes() {
    let (_temp, core) = test_support::core();
    create(&core, "birth-match");
    start(&core, "birth-match", "birth-match-attempt");
    let before = get(&core, "birth-match");
    assert_eq!(
        before["attempts"][0]["ownerProcessStartedAt"],
        json!(process_owner(std::process::id()).started_at)
    );
    assert!(before["attempts"][0]["ownerProcessStartedAt"].is_string());
    let result = core
        .call("reading.recover", json!({"sessionId":"birth-match"}))
        .unwrap();
    assert_eq!(result["recovered"], 0);
    assert!(result["unknownOwners"].as_array().unwrap().is_empty());
    assert_eq!(get(&core, "birth-match")["attempts"], before["attempts"]);
}

#[cfg(windows)]
#[test]
fn owner_birth_unknown_for_alive_pid_is_reported_without_interrupting() {
    let (_temp, core) = test_support::core();
    create(&core, "birth-unknown");
    start(&core, "birth-unknown", "birth-unknown-attempt");
    core.db.lock().unwrap().execute("UPDATE reading_attempts SET data=json_remove(data,'$.ownerProcessStartedAt') WHERE id='birth-unknown-attempt'",[]).unwrap();
    let before = get(&core, "birth-unknown")["attempts"].clone();
    let result = core
        .call("reading.recover", json!({"sessionId":"birth-unknown"}))
        .unwrap();
    assert_eq!(result["recovered"], 0);
    assert_eq!(result["unknownOwners"][0]["verification"], "unknown");
    assert_eq!(
        result["unknownOwners"][0]["reason"],
        "process-start-marker-unavailable"
    );
    assert_eq!(get(&core, "birth-unknown")["attempts"], before);
}

fn save_draft_fields(core: &Core, session_id: &str, fields: &Value) -> Value {
    let mut args = fields.clone();
    args["sessionId"] = json!(session_id);
    core.call("reading.save", args).unwrap()["session"].clone()
}

fn draft_conflict_request(core: &Core, session_id: &str, conflict_id: &str) -> Value {
    create(core, session_id);
    let session = get(core, session_id)["session"].clone();
    let baseline: Value = DRAFT_FIELDS
        .iter()
        .map(|key| ((*key).to_string(), session[key].clone()))
        .collect();
    let mut local = baseline.clone();
    local["draft"] = json!("Unsent input in this window.");
    local["title"] = json!("This window title");
    local["scope"] = json!({"kind":"selection","attachmentKey":"ATTACH01","page":9});
    local["readerState"] = json!({"page":9,"scroll":0.7});
    local["providerThreadId"] = json!("local-provider-thread");
    local["historyReplayRequired"] = json!(true);
    let mut remote = baseline.clone();
    remote["draft"] = json!("Draft committed by another window.");
    remote["title"] = json!("Other window title");
    remote["scope"] = json!({"kind":"attachment","attachmentKey":"ATTACH01"});
    remote["readerState"] = json!({"page":4,"scroll":0.2});
    remote["providerThreadId"] = json!("remote-provider-thread");
    remote["historyReplayRequired"] = json!(false);
    let saved = save_draft_fields(core, session_id, &remote);
    json!({"sessionId":session_id,"id":conflict_id,"expectedRevision":saved["revision"],"baseline":baseline,"local":local,"remote":remote,"fields":DRAFT_FIELDS})
}

#[test]
fn reading_list_excludes_old_provider_rows_and_create_refuses_their_ids() {
    let (temp, core) = test_support::core();
    let reading = create(&core, "bound-reading");
    let provider = json!({"id":"old-provider","paperId":"fixture-paper","noteId":"unbound-note","threadId":"old-thread","draft":"Provider-owned record"}).to_string();
    {
        let db = core.db.lock().unwrap();
        db.execute(
            "INSERT INTO agent_sessions(id,data,updated_at) VALUES(?1,?2,?3)",
            params!["old-provider", provider, "2099-01-01"],
        )
        .unwrap();
        db.execute(
            "INSERT INTO agent_sessions(id,data,updated_at) VALUES(?1,?2,?3)",
            params![
                "old-unparsed-provider",
                "legacy non-JSON provider record",
                "2099-01-02"
            ],
        )
        .unwrap();
    }
    for args in [json!({}), json!({"paperId":"fixture-paper"})] {
        let list = core.call("reading.list", args).unwrap();
        assert_eq!(list["items"].as_array().unwrap().len(), 1);
        assert_eq!(list["items"][0]["id"], reading["id"]);
    }
    let error = core
        .call(
            "reading.create",
            json!({"id":"old-provider","draft":"new reading"}),
        )
        .unwrap_err();
    assert!(error.contains("旧提供方会话"));
    {
        let db = core.db.lock().unwrap();
        let stored: String = db
            .query_row(
                "SELECT data FROM agent_sessions WHERE id='old-provider'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, provider);
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM reading_notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }
    assert_eq!(
        core.call("reading.list", json!({"paperId":"another-paper"}))
            .unwrap()["items"],
        json!([])
    );
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    assert_eq!(
        reopened.call("reading.list", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let stored: String = reopened
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT data FROM agent_sessions WHERE id='old-provider'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, provider);
}

#[test]
fn begin_saves_explicit_scope_and_reader_state_with_each_source_version() {
    let (temp, core) = test_support::core();
    let session = create(&core, "scope-versions");
    let first_scope = json!({"kind":"selection","attachmentKey":"ATTACH01","page":2});
    let first_reader = json!({"attachmentKey":"ATTACH01","page":2,"scroll":0.1});
    let first_source = source("same-pdf-hash");
    let first_args = json!({"sessionId":"scope-versions","attemptId":"scope-first","expectedRevision":session["revision"],"question":"First question","context":{},"sources":[first_source],"scope":first_scope,"readerState":first_reader});
    let began = core.call("reading.begin", first_args.clone()).unwrap();
    assert_eq!(
        began["session"]["revision"].as_u64().unwrap(),
        session["revision"].as_u64().unwrap() + 1
    );
    assert_eq!(began["session"]["scope"], first_scope);
    assert_eq!(began["attempt"]["scope"], first_scope);
    assert_eq!(began["attempt"]["readerState"], first_reader);
    event(
        &core,
        "scope-versions",
        "scope-first",
        1,
        "completed",
        "First answer.",
    );
    let first_attempt = get(&core, "scope-versions")["attempts"][0].clone();
    let second_scope = json!({"kind":"attachment","attachmentKey":"ATTACH01"});
    let second_reader = json!({"attachmentKey":"ATTACH01","page":5,"scroll":0.4});
    let mut second_source = first_source.clone();
    second_source["extractionVersion"] = json!("fixture-2");
    let current = get(&core, "scope-versions")["session"].clone();
    core.call("reading.begin", json!({"sessionId":"scope-versions","attemptId":"scope-second","expectedRevision":current["revision"],"question":"Second question","context":{},"sources":[second_source],"scope":second_scope,"readerState":second_reader})).unwrap();
    event(
        &core,
        "scope-versions",
        "scope-second",
        1,
        "completed",
        "Second answer.",
    );
    let mut duplicate_source = second_source.clone();
    duplicate_source["checkedAt"] = json!("2026-01-02T00:00:00Z");
    core.call("reading.begin", json!({"sessionId":"scope-versions","attemptId":"scope-third","question":"Repeated extraction version","context":{},"sources":[duplicate_source]})).unwrap();
    event(
        &core,
        "scope-versions",
        "scope-third",
        1,
        "completed",
        "Third answer.",
    );
    let mut replaced_source = second_source.clone();
    replaced_source["contentSha256"] = json!("replacement-pdf-hash");
    core.call("reading.begin", json!({"sessionId":"scope-versions","attemptId":"scope-fourth","question":"Replacement version","context":{},"sources":[replaced_source]})).unwrap();
    event(
        &core,
        "scope-versions",
        "scope-fourth",
        1,
        "completed",
        "Fourth answer.",
    );
    let saved = get(&core, "scope-versions");
    assert_eq!(saved["attempts"][0], first_attempt);
    assert_eq!(saved["attempts"][1]["scope"], second_scope);
    assert_eq!(saved["attempts"][2]["readerState"], second_reader);
    assert_eq!(
        saved["session"]["sources"],
        json!([first_source, second_source, replaced_source])
    );
    assert_eq!(saved["session"]["latestSources"], json!([replaced_source]));
    assert_eq!(saved["session"]["scope"], second_scope);
    let duplicate = core.call("reading.begin", first_args).unwrap();
    assert_eq!(duplicate["reused"], true);
    assert_eq!(duplicate["session"], saved["session"]);
    assert_eq!(duplicate["attempt"], first_attempt);
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let after = get(&reopened, "scope-versions");
    assert_eq!(after["session"], saved["session"]);
    assert_eq!(after["attempts"], saved["attempts"]);
}

#[test]
fn begin_invalid_state_stale_revision_and_failed_transaction_preserve_prior_state() {
    let (_temp, core) = test_support::core();
    let initial = create(&core, "scope-rollback");
    core.call(
        "reading.save",
        json!({"sessionId":"scope-rollback","draft":"Keep this draft"}),
    )
    .unwrap();
    let before = get(&core, "scope-rollback");
    let args = json!({"sessionId":"scope-rollback","attemptId":"scope-retryable","question":"New question","context":{},"sources":[source("new-hash")],"scope":{"kind":"attachment","attachmentKey":"ATTACH01"},"readerState":{"page":8},"expectedRevision":before["session"]["revision"]});
    let mut stale = args.clone();
    stale["expectedRevision"] = initial["revision"].clone();
    assert!(core
        .call("reading.begin", stale)
        .unwrap_err()
        .contains("其他窗口"));
    for (key, value) in [("scope", json!("invalid")), ("readerState", json!([1, 2]))] {
        let mut invalid = args.clone();
        invalid[key] = value;
        assert!(core.call("reading.begin", invalid).is_err());
    }
    assert_eq!(get(&core, "scope-rollback"), before);
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fixture_begin_note_failure BEFORE UPDATE ON notes BEGIN SELECT RAISE(ABORT,'fixture begin failure'); END;").unwrap();
    assert!(core.call("reading.begin", args.clone()).is_err());
    assert_eq!(get(&core, "scope-rollback"), before);
    core.db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fixture_begin_note_failure;")
        .unwrap();
    let retried = core.call("reading.begin", args).unwrap();
    assert_eq!(retried["reused"], false);
    assert_eq!(retried["attempt"]["readerState"]["page"], 8);
    assert_eq!(retried["session"]["draft"], "Keep this draft");
    assert_eq!(retried["messages"].as_array().unwrap().len(), 2);
}

#[test]
fn draft_conflict_preserves_all_sides_and_current_draft_across_restart() {
    let (temp, core) = test_support::core();
    create(&core, "draft-restart");
    start(&core, "draft-restart", "draft-history");
    event(
        &core,
        "draft-restart",
        "draft-history",
        1,
        "completed",
        "Saved research answer.",
    );
    let args = draft_conflict_request(&core, "draft-restart", "conflict-restart");
    let before = get(&core, "draft-restart");
    let saved = core.call("reading.draft.conflict", args.clone()).unwrap();
    assert_eq!(saved["reused"], false);
    assert_eq!(saved["localSaved"], true);
    assert_eq!(
        saved["session"]["revision"].as_u64().unwrap(),
        before["session"]["revision"].as_u64().unwrap() + 1
    );
    for key in DRAFT_FIELDS {
        assert_eq!(saved["session"][key], args["remote"][key]);
    }
    for key in ["baseline", "local", "remote"] {
        assert_eq!(saved["conflict"][key], args[key]);
    }
    assert_eq!(saved["conflict"]["status"], "pending");
    assert_eq!(
        saved["conflict"]["remoteRevision"],
        before["session"]["revision"]
    );
    assert_eq!(
        saved["conflict"]["recordedRevision"],
        saved["session"]["revision"]
    );
    let after = get(&core, "draft-restart");
    for key in ["messages", "attempts", "note"] {
        assert_eq!(after[key], before[key]);
    }
    assert_eq!(after["session"]["sources"], before["session"]["sources"]);
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let restored = get(&reopened, "draft-restart");
    assert_eq!(restored["session"], after["session"]);
    assert_eq!(
        restored["session"]["draftConflicts"][0]["local"],
        args["local"]
    );
    assert_eq!(
        restored["session"]["draftConflicts"][0]["remote"],
        args["remote"]
    );
    assert_eq!(restored["note"]["content"], before["note"]["content"]);
    assert_eq!(restored["attempts"], before["attempts"]);
}

#[test]
fn duplicate_conflict_id_is_idempotent_after_later_edits_and_rejects_changed_payload() {
    let (_temp, core) = test_support::core();
    let args = draft_conflict_request(&core, "duplicate-conflict", "stable-conflict");
    core.call("reading.draft.conflict", args.clone()).unwrap();
    core.call(
        "reading.save",
        json!({"sessionId":"duplicate-conflict","draft":"A later draft"}),
    )
    .unwrap();
    let before = get(&core, "duplicate-conflict");
    let mut replay = args.clone();
    replay["fields"].as_array_mut().unwrap().reverse();
    let reused = core.call("reading.draft.conflict", replay.clone()).unwrap();
    assert_eq!(reused["reused"], true);
    assert_eq!(reused["session"], before["session"]);
    replay["expectedRevision"] = before["session"]["revision"].clone();
    assert_eq!(
        core.call("reading.draft.conflict", replay).unwrap()["reused"],
        true
    );
    let mut contradictory = args;
    contradictory["local"]["draft"] = json!("Different input under the same id");
    assert!(core
        .call("reading.draft.conflict", contradictory)
        .unwrap_err()
        .contains("不同内容"));
    assert_eq!(get(&core, "duplicate-conflict"), before);
}

#[test]
fn conflict_cas_remote_and_field_validation_never_changes_current_state() {
    let (_temp, core) = test_support::core();
    let args = draft_conflict_request(&core, "invalid-conflict", "never-stored");
    let before = get(&core, "invalid-conflict");
    let mut cases = Vec::new();
    let mut stale = args.clone();
    stale["expectedRevision"] = json!(args["expectedRevision"].as_u64().unwrap() - 1);
    cases.push(stale);
    let mut wrong_remote = args.clone();
    wrong_remote["fields"] = json!(["draft"]);
    wrong_remote["remote"]["title"] = json!("Unverified remote title outside the conflict subset");
    cases.push(wrong_remote);
    let mut unknown = args.clone();
    for side in ["baseline", "local", "remote"] {
        unknown[side]["sources"] = json!([]);
    }
    cases.push(unknown);
    let mut mismatched = args.clone();
    mismatched["baseline"]
        .as_object_mut()
        .unwrap()
        .remove("scope");
    cases.push(mismatched);
    for invalid_fields in [
        json!([]),
        json!(["draft", "draft"]),
        json!(["layout"]),
        json!([1]),
    ] {
        let mut invalid = args.clone();
        invalid["fields"] = invalid_fields;
        cases.push(invalid);
    }
    for invalid_revision in [Value::Null, json!(-1), json!(1.5)] {
        let mut invalid = args.clone();
        invalid["expectedRevision"] = invalid_revision;
        cases.push(invalid);
    }
    let mut invalid_type = args.clone();
    invalid_type["local"]["readerState"] = json!(4);
    cases.push(invalid_type);
    for invalid in cases {
        assert!(core.call("reading.draft.conflict", invalid).is_err());
        assert_eq!(get(&core, "invalid-conflict"), before);
    }
}

#[test]
fn failed_conflict_transaction_keeps_every_copy_and_identity_retryable() {
    let (_temp, core) = test_support::core();
    let args = draft_conflict_request(&core, "conflict-rollback", "retryable-conflict");
    let before = get(&core, "conflict-rollback");
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fixture_conflict_failure BEFORE UPDATE ON agent_sessions BEGIN SELECT RAISE(ABORT,'fixture conflict failure'); END;").unwrap();
    assert!(core.call("reading.draft.conflict", args.clone()).is_err());
    assert_eq!(get(&core, "conflict-rollback"), before);
    core.db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fixture_conflict_failure;")
        .unwrap();
    let retried = core.call("reading.draft.conflict", args).unwrap();
    assert_eq!(retried["reused"], false);
    assert_eq!(
        retried["session"]["draftConflicts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn explicit_local_incoming_and_merge_choices_preserve_sources_notes_and_all_copies() {
    let (_temp, core) = test_support::core();
    for choice in ["local", "incoming", "merge"] {
        let session_id = format!("choice-{choice}");
        let attempt_id = format!("history-{choice}");
        create(&core, &session_id);
        start(&core, &session_id, &attempt_id);
        event(
            &core,
            &session_id,
            &attempt_id,
            1,
            "completed",
            "Existing research answer.",
        );
        let args = draft_conflict_request(&core, &session_id, "choice-conflict");
        let saved = core.call("reading.draft.conflict", args.clone()).unwrap();
        let before = get(&core, &session_id);
        let selected = match choice {
            "incoming" => args["remote"].clone(),
            "merge" => {
                let mut merged = args["local"].clone();
                merged["draft"] = json!("Human merged input containing both versions.");
                merged["readerState"] = args["remote"]["readerState"].clone();
                merged
            }
            _ => args["local"].clone(),
        };
        let mut resolve = json!({"sessionId":session_id,"conflictId":"choice-conflict","operationId":format!("choose-{choice}"),"expectedRevision":saved["session"]["revision"],"resolution":choice});
        if choice == "merge" {
            resolve["fields"] = selected.clone();
        }
        let result = core.call("reading.draft.resolve", resolve).unwrap();
        assert_eq!(result["reused"], false);
        assert_eq!(result["localSaved"], true);
        for key in DRAFT_FIELDS {
            assert_eq!(result["session"][key], selected[key]);
        }
        assert_eq!(result["conflict"]["status"], "resolved");
        assert_eq!(result["resolution"]["resolution"], choice);
        assert_eq!(result["resolution"]["fields"], selected);
        assert_eq!(
            result["resolution"]["expectedRevision"],
            before["session"]["revision"]
        );
        assert_eq!(
            result["resolution"]["revision"],
            result["session"]["revision"]
        );
        for side in ["baseline", "local", "remote"] {
            assert_eq!(result["conflict"][side], args[side]);
        }
        let after = get(&core, &session_id);
        for key in ["note", "messages", "attempts"] {
            assert_eq!(after[key], before[key]);
        }
        for key in ["sources", "latestSources", "noteId"] {
            assert_eq!(after["session"][key], before["session"][key]);
        }
    }
}

#[test]
fn resolved_operation_replays_original_receipt_after_restart_without_restoring_old_input() {
    let (temp, core) = test_support::core();
    let args = draft_conflict_request(&core, "operation-restart", "durable-conflict");
    let saved = core.call("reading.draft.conflict", args.clone()).unwrap();
    let resolve = json!({"sessionId":"operation-restart","conflictId":"durable-conflict","operationId":"durable-operation","expectedRevision":saved["session"]["revision"],"resolution":"local"});
    let result = core.call("reading.draft.resolve", resolve.clone()).unwrap();
    core.call("reading.save", json!({"sessionId":"operation-restart","draft":"New input after the resolution","title":"Later title"})).unwrap();
    let before = get(&core, "operation-restart");
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let replay = reopened
        .call("reading.draft.resolve", resolve.clone())
        .unwrap();
    assert_eq!(replay["reused"], true);
    assert_eq!(replay["resolution"], result["resolution"]);
    assert_eq!(replay["session"], before["session"]);
    let duplicate = reopened.call("reading.draft.conflict", args).unwrap();
    assert_eq!(duplicate["reused"], true);
    assert_eq!(duplicate["conflict"]["status"], "resolved");
    let mut contradictory = resolve;
    contradictory["resolution"] = json!("incoming");
    contradictory["expectedRevision"] = before["session"]["revision"].clone();
    assert!(reopened
        .call("reading.draft.resolve", contradictory)
        .unwrap_err()
        .contains("不同处理内容"));
    assert_eq!(get(&reopened, "operation-restart"), before);
}

#[test]
fn resolution_cas_and_later_related_field_changes_keep_the_conflict_pending() {
    let (_temp, core) = test_support::core();
    let args = draft_conflict_request(&core, "resolve-race", "pending-race");
    let saved = core.call("reading.draft.conflict", args.clone()).unwrap();
    let mut resolve = json!({"sessionId":"resolve-race","conflictId":"pending-race","operationId":"race-operation","expectedRevision":args["expectedRevision"],"resolution":"local"});
    let before = get(&core, "resolve-race");
    assert!(core
        .call("reading.draft.resolve", resolve.clone())
        .unwrap_err()
        .contains("其他窗口"));
    assert_eq!(get(&core, "resolve-race"), before);
    core.call("reading.save", json!({"sessionId":"resolve-race","readerState":{"page":18},"draft":"Even newer remote input"})).unwrap();
    let later = get(&core, "resolve-race");
    resolve["expectedRevision"] = later["session"]["revision"].clone();
    assert!(core
        .call("reading.draft.resolve", resolve)
        .unwrap_err()
        .contains("已再次变化"));
    assert_eq!(get(&core, "resolve-race"), later);
    assert_eq!(later["session"]["draftConflicts"][0]["status"], "pending");
    assert_eq!(
        later["session"]["draftConflicts"][0]["local"],
        saved["conflict"]["local"]
    );
}

#[test]
fn late_resolution_and_operation_id_reuse_for_other_conflicts_cannot_overwrite_input() {
    let (_temp, core) = test_support::core();
    let first = draft_conflict_request(&core, "late-resolution", "first-conflict");
    let saved = core.call("reading.draft.conflict", first).unwrap();
    let first_operation = json!({"sessionId":"late-resolution","conflictId":"first-conflict","operationId":"shared-operation","expectedRevision":saved["session"]["revision"],"resolution":"incoming"});
    core.call("reading.draft.resolve", first_operation.clone())
        .unwrap();
    let before = get(&core, "late-resolution");
    let mut late = first_operation;
    late["operationId"] = json!("late-operation");
    late["expectedRevision"] = before["session"]["revision"].clone();
    late["resolution"] = json!("local");
    assert!(core
        .call("reading.draft.resolve", late)
        .unwrap_err()
        .contains("已经处理"));
    assert_eq!(get(&core, "late-resolution"), before);
    let second = draft_conflict_request(&core, "late-resolution", "second-conflict");
    let saved = core.call("reading.draft.conflict", second).unwrap();
    let before = get(&core, "late-resolution");
    assert!(core.call("reading.draft.resolve", json!({"sessionId":"late-resolution","conflictId":"second-conflict","operationId":"shared-operation","expectedRevision":saved["session"]["revision"],"resolution":"local"})).unwrap_err().contains("另一条冲突"));
    assert_eq!(get(&core, "late-resolution"), before);
    assert_eq!(before["session"]["draftConflicts"][1]["status"], "pending");
}

#[test]
fn resolution_requires_a_complete_typed_packet_and_a_matching_explicit_choice() {
    let (_temp, core) = test_support::core();
    let args = draft_conflict_request(&core, "invalid-resolution", "typed-conflict");
    let saved = core.call("reading.draft.conflict", args.clone()).unwrap();
    let resolve = json!({"sessionId":"invalid-resolution","conflictId":"typed-conflict","operationId":"typed-operation","expectedRevision":saved["session"]["revision"],"resolution":"merge","fields":args["local"]});
    let before = get(&core, "invalid-resolution");
    for fields in [
        Value::Null,
        json!({"draft":"Incomplete merge"}),
        json!({"draft":"Unknown","notes":"forbidden"}),
    ] {
        let mut invalid = resolve.clone();
        invalid["fields"] = fields;
        assert!(core.call("reading.draft.resolve", invalid).is_err());
        assert_eq!(get(&core, "invalid-resolution"), before);
    }
    let mut override_choice = resolve.clone();
    override_choice["resolution"] = json!("incoming");
    assert!(core.call("reading.draft.resolve", override_choice).is_err());
    let mut invalid_choice = resolve.clone();
    invalid_choice["resolution"] = json!("remote");
    assert!(core.call("reading.draft.resolve", invalid_choice).is_err());
    assert_eq!(get(&core, "invalid-resolution"), before);
    let mut identical_choice = resolve;
    identical_choice["resolution"] = json!("local");
    let result = core
        .call("reading.draft.resolve", identical_choice.clone())
        .unwrap();
    identical_choice.as_object_mut().unwrap().remove("fields");
    let replay = core
        .call("reading.draft.resolve", identical_choice)
        .unwrap();
    assert_eq!(replay["reused"], true);
    assert_eq!(replay["resolution"], result["resolution"]);
}

#[test]
fn failed_resolution_transaction_keeps_pending_status_and_operation_retryable() {
    let (_temp, core) = test_support::core();
    let args = draft_conflict_request(&core, "resolve-rollback", "rollback-conflict");
    let saved = core.call("reading.draft.conflict", args.clone()).unwrap();
    let resolve = json!({"sessionId":"resolve-rollback","conflictId":"rollback-conflict","operationId":"retryable-resolution","expectedRevision":saved["session"]["revision"],"resolution":"merge","fields":args["local"]});
    let before = get(&core, "resolve-rollback");
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fixture_resolution_failure BEFORE UPDATE ON agent_sessions BEGIN SELECT RAISE(ABORT,'fixture resolution failure'); END;").unwrap();
    assert!(core.call("reading.draft.resolve", resolve.clone()).is_err());
    assert_eq!(get(&core, "resolve-rollback"), before);
    core.db
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER fixture_resolution_failure;")
        .unwrap();
    let retried = core.call("reading.draft.resolve", resolve.clone()).unwrap();
    assert_eq!(retried["reused"], false);
    let replay = core.call("reading.draft.resolve", resolve).unwrap();
    assert_eq!(replay["reused"], true);
    assert_eq!(
        replay["session"]["revision"],
        retried["session"]["revision"]
    );
}

#[test]
fn two_database_connections_only_commit_one_conflict_for_the_same_revision() {
    let (temp, core) = test_support::core();
    let first_args = draft_conflict_request(&core, "connection-conflict", "first-window-conflict");
    let second = Core::open(temp.path()).unwrap();
    let mut second_args = first_args.clone();
    second_args["id"] = json!("second-window-conflict");
    let barrier = std::sync::Barrier::new(2);
    let (first, other) = std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            barrier.wait();
            core.call("reading.draft.conflict", first_args.clone())
        });
        let other = scope.spawn(|| {
            barrier.wait();
            second.call("reading.draft.conflict", second_args)
        });
        (first.join().unwrap(), other.join().unwrap())
    });
    assert_eq!(usize::from(first.is_ok()) + usize::from(other.is_ok()), 1);
    let saved = get(&core, "connection-conflict");
    assert_eq!(
        saved["session"]["draftConflicts"].as_array().unwrap().len(),
        1
    );
    assert_eq!(saved["session"]["draft"], first_args["remote"]["draft"]);
    assert_eq!(
        saved["session"]["revision"].as_u64().unwrap(),
        first_args["expectedRevision"].as_u64().unwrap() + 1
    );
}

#[test]
fn note_view_attempt_history_is_read_only_and_available_for_a_retained_note() {
    let (_temp, core) = test_support::core();
    create(&core, "note-view-history");
    let began = start(&core, "note-view-history", "history-failed");
    event(&core, "note-view-history", "history-failed", 1, "failed", "Preserve the original partial answer.");
    core.call("reading.begin", json!({"sessionId":"note-view-history","attemptId":"history-current","retryMessageId":began["assistantMessageId"],"context":{},"sources":[]})).unwrap();
    event(&core, "note-view-history", "history-current", 1, "completed", "Preserve the complete answer.");
    let saved = get(&core, "note-view-history");
    let display_attempts = json!(saved["attempts"].as_array().unwrap().iter().map(|attempt| {
        json!({
            "id":attempt["id"],"messageId":attempt["messageId"],"status":attempt["status"],
            "text":attempt["text"],"generation":attempt["generation"],"error":attempt["error"]
        })
    }).collect::<Vec<_>>());
    assert!(saved["attempts"][0]["context"].is_object());
    assert!(saved["attempts"][0]["sources"].as_array().unwrap().len() > 0);
    assert!(saved["attempts"][0].get("requestPrompt").is_some());
    assert!(saved["attempts"][0].get("requestText").is_some());
    let note_id = text(&saved["note"], "id");
    let before: String = core.db.lock().unwrap().query_row(
        "SELECT data FROM reading_notes WHERE session_id='note-view-history'", [], |row| row.get(0),
    ).unwrap();
    let note = core.call("notes.get", json!({"id":note_id})).unwrap();
    assert_eq!(note["note"]["attempts"], display_attempts);
    for attempt in note["note"]["attempts"].as_array().unwrap() {
        assert_eq!(attempt.as_object().unwrap().len(), 6);
        for field in ["context", "contextRecord", "requestPrompt", "requestText", "sources", "requestReceipt", "scope", "readerState"] {
            assert!(attempt.get(field).is_none(), "note attempt unexpectedly includes {field}");
        }
    }
    assert_eq!(note["note"]["content"], saved["note"]["content"]);
    assert_eq!(note["note"]["managedBlocks"].as_array().unwrap().len(), 1);
    let after: String = core.db.lock().unwrap().query_row(
        "SELECT data FROM reading_notes WHERE session_id='note-view-history'", [], |row| row.get(0),
    ).unwrap();
    assert_eq!(after, before);
    assert!(serde_json::from_str::<Value>(&after).unwrap()["attempts"].is_null());
    let reread = get(&core, "note-view-history");
    assert_eq!(reread["messages"], saved["messages"]);
    assert_eq!(reread["attempts"], saved["attempts"]);
    core.call("reading.delete", json!({"sessionId":"note-view-history","confirmed":true,"expectedRevision":reread["session"]["revision"]})).unwrap();
    assert!(core.call("reading.get", json!({"sessionId":"note-view-history"})).is_err());
    let retained = core.call("notes.get", json!({"id":note_id})).unwrap();
    assert!(retained["managedSessionId"].is_null());
    assert_eq!(retained["note"]["attempts"], display_attempts);
    assert_eq!(retained["note"]["content"], saved["note"]["content"]);
}

#[test]
fn new_note_projection_omits_outer_round_numbers_and_preserves_block_bytes() {
    let (_temp, core) = test_support::core();
    create(&core, "unnumbered-note");
    start(&core, "unnumbered-note", "unnumbered-attempt");
    let original_answer = "Keep the author's 第 8 轮 wording and $\\sigma_1 = 12$ unchanged.";
    event(&core, "unnumbered-note", "unnumbered-attempt", 1, "completed", original_answer);
    let saved = get(&core, "unnumbered-note");
    let note = &saved["note"];
    let block = &note["managedBlocks"][0];
    let outer = format!("### 问答\n\n<!-- rwb:block:{} revision:{} -->\n{}\n<!-- /rwb:block -->", text(block,"id"), block["revision"], text(block,"content"));
    assert!(text(note, "content").contains(&outer));
    assert!(!text(note, "content").contains("### 第 1 轮\n"));
    assert_eq!(block["content"], block["baseContent"]);
    assert!(text(block, "content").contains(original_answer));
    assert_eq!(saved["messages"][1]["text"], original_answer);
    assert_eq!(saved["attempts"][0]["text"], original_answer);
}
