use research_core::Core;
use serde_json::{json, Value};
use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
use tauri::Emitter;

fn refresh_papers(op: &str, args: &Value, result: &Value) -> Vec<Value> {
    match op {
        "zotero.sync" if matches!(result["status"].as_str(), Some("synced" | "version-unavailable")) =>
            result["journalPaperIds"].as_array().cloned().unwrap_or_default(),
        "paper.detail" if args["refresh"] != false => result["paper"]["id"].as_str()
            .map(|id| vec![json!(id)]).unwrap_or_default(),
        _ => Vec::new(),
    }
}

pub(crate) fn schedule<R:tauri::Runtime>(core: Arc<Core>, handle: tauri::AppHandle<R>, active: Arc<AtomicUsize>, workspace_id: String, op: &str, args: &Value, result: &Value) {
    let paper_ids = refresh_papers(op, args, result);
    if paper_ids.is_empty() { return; }
    // Register before the invoking request returns, so restore/exit cannot race local writes.
    active.fetch_add(1, Ordering::SeqCst);
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = super::RequestLease(active);
        let mut result = core.call("journal.refresh-papers", json!({"paperIds":paper_ids})).unwrap_or_else(|reason|
            json!({"status":"failed","updated":0,"failed":1,"reason":reason,"zoteroModified":false}));
        result["workspaceId"] = json!(workspace_id);
        result["paperIds"] = json!(paper_ids);
        if result["updated"].as_u64().unwrap_or(0) > 0 || result["failed"].as_u64().unwrap_or(0) > 0 {
            let _ = handle.emit("journal-refresh-completed", result);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_selects_only_committed_parent_metadata_changes() {
        let result = json!({"status":"synced","journalPaperIds":["new","changed"],"changedPaperIds":["new","changed","attachment-only"]});
        assert_eq!(refresh_papers("zotero.sync", &json!({}), &result), vec![json!("new"), json!("changed")]);
        for status in ["failed", "paused", "superseded", "cancelled"] {
            let mut failed = result.clone();
            failed["status"] = json!(status);
            assert!(refresh_papers("zotero.sync", &json!({}), &failed).is_empty());
        }
    }

    #[test]
    fn single_refresh_schedules_without_changing_independent_batch_commands() {
        let paper = json!({"paper":{"id":"one"}});
        assert_eq!(refresh_papers("paper.detail", &json!({"refresh":true}), &paper), vec![json!("one")]);
        assert!(refresh_papers("paper.detail", &json!({"refresh":false}), &paper).is_empty());
        assert!(refresh_papers("journal.bulk-update", &json!({"limit":20}), &paper).is_empty());
        assert!(refresh_papers("journal.update", &json!({}), &paper).is_empty());
    }
}
