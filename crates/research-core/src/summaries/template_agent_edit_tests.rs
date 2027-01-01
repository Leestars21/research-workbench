use super::*;
use crate::test_support::core;

fn reviewed(original: &Value, changed: Value) -> Value {
    json!({"template":changed,"agentEdit":true,"confirmed":true,"expectedVersion":original["version"],"expectedUpdatedAt":original["updatedAt"],"expectedFingerprint":original["fingerprint"]})
}

fn original(core: &Core) -> Value {
    core.call("summaries.templates.get", json!({"id":"builtin-quick"})).unwrap()
}

#[test]
fn template_agent_edit_requires_confirmation_and_rejects_stale_original_atomically() {
    let (_temp, core) = core();
    let before = original(&core);
    let mut changed = export_fields(&before);
    changed["name"] = json!("Reviewed template");
    let mut args = reviewed(&before, changed.clone());
    args["confirmed"] = json!(false);
    assert!(core.call("summaries.templates.save", args).is_err());
    assert_eq!(original(&core), before);
    let saved = core.call("summaries.templates.save", reviewed(&before, changed.clone())).unwrap();
    assert_eq!(saved["name"], "Reviewed template");
    assert_eq!(saved["history"][0]["template"]["name"], before["name"]);
    changed["name"] = json!("Stale suggestion");
    assert!(core.call("summaries.templates.save", reviewed(&before, changed)).unwrap_err().contains("其他窗口"));
    assert_eq!(original(&core), saved);
    let mut invalid = export_fields(&saved);
    invalid["steps"][0]["prompt"] = json!("Missing evidence variable");
    assert!(core.call("summaries.templates.save", reviewed(&saved, invalid)).is_err());
    assert_eq!(original(&core), saved);
}

#[test]
fn template_history_reopens_and_restore_requires_current_version_and_preserves_current_content() {
    let (temp, core) = core();
    let before = original(&core);
    let mut changed = export_fields(&before);
    changed["name"] = json!("User wording");
    let saved = core.call("summaries.templates.save", reviewed(&before, changed)).unwrap();
    let history_id = saved["history"][0]["id"].clone();
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let current = original(&reopened);
    assert_eq!(current["name"], "User wording");
    assert_eq!(current["history"], saved["history"]);
    let mut restore = json!({"id":"builtin-quick","restoreHistoryId":history_id,"expectedVersion":current["version"],"expectedUpdatedAt":current["updatedAt"],"expectedFingerprint":current["fingerprint"]});
    assert!(reopened.call("summaries.templates.save", restore.clone()).is_err());
    assert_eq!(original(&reopened), current);
    restore["confirmed"] = json!(true);
    let restored = reopened.call("summaries.templates.save", restore.clone()).unwrap();
    assert_eq!(restored["name"], before["name"]);
    assert_eq!(restored["history"].as_array().unwrap().len(), 2);
    assert_eq!(restored["history"][1]["template"]["name"], "User wording");
    assert!(reopened.call("summaries.templates.save", restore).is_err());
    assert_eq!(original(&reopened), restored);
}

#[test]
fn legacy_template_guard_and_history_keep_original_json_without_schema_change() {
    let (_temp, core) = core();
    let mut legacy = builtins()[0].clone();
    legacy["id"] = json!("legacy-template");
    legacy["customField"] = json!({"original":true});
    core.db.lock().unwrap().execute("INSERT INTO summary_templates(id,data,updated_at) VALUES(?1,?2,'legacy')", params!["legacy-template",legacy.to_string()]).unwrap();
    let old_schema: i64 = core.db.lock().unwrap().query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
    let before = core.call("summaries.templates.get", json!({"id":"legacy-template"})).unwrap();
    assert!(before["updatedAt"].is_null());
    let mut changed = export_fields(&before);
    changed["name"] = json!("Changed legacy");
    let saved = core.call("summaries.templates.save", reviewed(&before, changed)).unwrap();
    assert_eq!(saved["history"][0]["template"], legacy);
    assert_eq!(core.db.lock().unwrap().query_row("PRAGMA user_version", [], |row| row.get::<_,i64>(0)).unwrap(), old_schema);
}

#[test]
fn failed_history_write_rolls_back_template_and_keeps_original_history() {
    let (_temp, core) = core();
    let before = original(&core);
    core.db.lock().unwrap().execute_batch("CREATE TRIGGER fail_template_history BEFORE INSERT ON settings WHEN NEW.key LIKE 'summaryTemplateHistory:%' BEGIN SELECT RAISE(ABORT,'history write failed'); END;").unwrap();
    let mut changed = export_fields(&before);
    changed["name"] = json!("Must not persist");
    assert!(core.call("summaries.templates.save", reviewed(&before, changed)).is_err());
    assert_eq!(original(&core), before);
    let count: i64 = core.db.lock().unwrap().query_row("SELECT count(*) FROM settings WHERE key LIKE 'summaryTemplateHistory:%'", [], |row| row.get(0)).unwrap();
    assert_eq!(count, 0);
}

#[test]
fn description_only_change_advances_version_and_rejects_prior_review() {
    let (_temp, core) = core();
    let before = original(&core);
    let mut first = export_fields(&before);
    first["name"] = json!("Custom wording");
    let saved = core.call("summaries.templates.save", reviewed(&before, first)).unwrap();
    let mut changed = export_fields(&saved);
    changed["description"] = json!("Updated description only");
    let updated = core.call("summaries.templates.save", reviewed(&saved, changed.clone())).unwrap();
    assert!(updated["version"].as_u64().unwrap() > saved["version"].as_u64().unwrap());
    assert_ne!(updated["updatedAt"], saved["updatedAt"]);
    assert!(core.call("summaries.templates.save", reviewed(&saved, changed)).is_err());
    assert_eq!(original(&core), updated);
}

#[test]
fn malformed_history_does_not_hide_current_template_or_overwrite_old_history() {
    let (_temp, core) = core();
    let before = original(&core);
    core.db.lock().unwrap().execute("INSERT INTO settings(key,value,updated_at) VALUES('summaryTemplateHistory:builtin-quick','invalid-original-history','legacy')", []).unwrap();
    let readable = original(&core);
    assert_eq!(readable["name"], before["name"]);
    assert!(readable["historyError"].is_string());
    let mut changed = export_fields(&readable);
    changed["name"] = json!("Must not overwrite");
    assert!(core.call("summaries.templates.save", reviewed(&readable, changed)).is_err());
    assert_eq!(original(&core), readable);
    let raw: String = core.db.lock().unwrap().query_row("SELECT value FROM settings WHERE key='summaryTemplateHistory:builtin-quick'", [], |row| row.get(0)).unwrap();
    assert_eq!(raw, "invalid-original-history");
}

#[test]
fn malformed_history_rows_keep_current_template_readable_and_original_history_unchanged() {
    for history in [json!([null]), json!([{"id":"missing-template"}]), json!([{"id":"wrong-id","template":{"id":"foreign"}}])] {
        let (_temp, core) = core();
        let before = original(&core);
        let raw = history.to_string();
        core.db.lock().unwrap().execute("INSERT INTO settings(key,value,updated_at) VALUES('summaryTemplateHistory:builtin-quick',?1,'legacy')", [&raw]).unwrap();
        let current = original(&core);
        assert_eq!(current["name"], before["name"]);
        assert_eq!(current["history"], json!([]));
        assert!(current["historyError"].is_string());
        let mut changed = export_fields(&current);
        changed["name"] = json!("Must not persist");
        assert!(core.call("summaries.templates.save", reviewed(&current, changed)).is_err());
        assert_eq!(original(&core), current);
        let untouched: String = core.db.lock().unwrap().query_row("SELECT value FROM settings WHERE key='summaryTemplateHistory:builtin-quick'", [], |row| row.get(0)).unwrap();
        assert_eq!(untouched, raw);
    }
}
