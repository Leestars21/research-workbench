//! Attachment identity: which file of a paper is meant, what role it plays, and whether it
//! still is the file that was read, parsed or cited earlier.

use crate::{err, now, text, Core, CoreResult};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

pub(crate) const ROLES: [(&str, &str); 5] = [
    ("original", "原文"),
    ("translation", "译文"),
    ("supplement", "补充材料"),
    ("other", "其他"),
    ("mineru", "MinerU 解析结果"),
];

/// Page statuses that identify a physical page of the current PDF. Only these may become
/// clickable page links; a parser's own page number is not enough.
pub(crate) fn page_linkable(status: &str) -> bool {
    matches!(status, "pdf-text-layer" | "pdf-text-verified" | "parser-pages-consistent" | "user-selection")
}
pub(crate) fn is_pdf(attachment: &Value) -> bool {
    attachment["isPdf"] == true
        || text(attachment, "contentType") == "application/pdf"
        || text(attachment, "filename").to_lowercase().ends_with(".pdf")
        || text(attachment, "path").to_lowercase().ends_with(".pdf")
}
fn available(attachment: &Value) -> bool {
    let path = text(attachment, "path");
    !path.is_empty() && Path::new(path).is_file()
}
fn brief(attachment: &Value) -> Value {
    json!({"key":attachment["key"],"title":attachment["title"],"filename":attachment["filename"],"role":attachment["role"],"available":available(attachment),"isPdf":is_pdf(attachment),"bytes":attachment["bytes"]})
}
/// Shallow merge; a `null` value removes the key.
fn merge(base: &mut Value, patch: &Value) {
    if !base.is_object() {
        *base = json!({});
    }
    for (key, value) in patch.as_object().into_iter().flatten() {
        if value.is_null() {
            base.as_object_mut().unwrap().remove(key);
        } else {
            base[key] = value.clone();
        }
    }
}
/// Page count from the page tree of an uncompressed PDF structure. Returns `None` when the
/// tree is stored in compressed object streams; the reader then supplies the real count.
pub(crate) fn pdf_page_count_hint(bytes: &[u8]) -> Option<i64> {
    let mut best: Option<i64> = None;
    let mut position = 0;
    while let Some(offset) = find(&bytes[position..], b"/Pages") {
        let at = position + offset;
        position = at + 6;
        // Require "/Type /Pages" (not "/Pages 3 0 R" in the catalog).
        let before = &bytes[at.saturating_sub(12)..at];
        if !before.windows(5).any(|w| w == b"/Type") || bytes.get(at + 6).is_some_and(|b| b.is_ascii_alphabetic()) {
            continue;
        }
        let start = bytes[..at].iter().rposition(|b| *b == b'<').unwrap_or(at).saturating_sub(1);
        let end = (at + 2048).min(bytes.len());
        let window = &bytes[start.min(at.saturating_sub(2048))..end];
        if let Some(count_at) = find(window, b"/Count") {
            let digits: String = window[count_at + 6..]
                .iter()
                .skip_while(|b| b.is_ascii_whitespace())
                .take_while(|b| b.is_ascii_digit())
                .map(|b| *b as char)
                .collect();
            if let Ok(count) = digits.parse::<i64>() {
                if count > 0 && count < 100_000 {
                    best = Some(best.map_or(count, |b| b.max(count)));
                }
            }
        }
    }
    best
}
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
/// Which lookup delivered the stored citation count: the source whose own record of the
/// paper carries this count and date. Nothing is assumed; when no source can be named the
/// result is null and the page says that the source was not recorded.
fn citation_source(paper: &Value) -> Value {
    let recorded = text(paper, "citationSource");
    if !recorded.is_empty() {
        return json!(recorded);
    }
    let delivered = |snapshot: &Value| {
        snapshot["citationCount"] == paper["citationCount"] && (paper["citationUpdatedAt"].is_null() || snapshot["citationUpdatedAt"] == paper["citationUpdatedAt"])
    };
    let mut sources: Vec<&str> = paper["sourceMetadata"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, snapshot)| name.as_str() != "zotero-local-api" && delivered(snapshot))
        .map(|(name, _)| name.as_str())
        .collect();
    // A record that was never merged has no snapshots; it is what its one source delivered.
    let own = text(paper, "source");
    if sources.is_empty() && paper["sourceMetadata"].is_null() && !own.is_empty() && own != "zotero-local-api" {
        sources.push(own);
    }
    if sources.is_empty() {
        Value::Null
    } else {
        json!(sources.join("、"))
    }
}

impl Core {
    pub(crate) fn attachment_state(&self, paper_id: &str, key: &str) -> CoreResult<Value> {
        let stored: Option<String> = self
            .db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .query_row(
                "SELECT data FROM attachment_state WHERE paper_id=?1 AND attachment_key=?2",
                params![paper_id, key],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| err("附件状态", e))?;
        Ok(stored
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(json!({})))
    }
    pub(crate) fn merge_attachment_state(&self, paper_id: &str, key: &str, patch: &Value) -> CoreResult<Value> {
        let mut state = self.attachment_state(paper_id, key)?;
        merge(&mut state, patch);
        self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("INSERT INTO attachment_state(paper_id,attachment_key,data,updated_at) VALUES(?1,?2,?3,?4) ON CONFLICT(paper_id,attachment_key) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",params![paper_id,key,state.to_string(),now()]).map_err(|e|err("附件状态保存",e))?;
        Ok(state)
    }
    pub(crate) fn paper_state(&self, paper_id: &str) -> CoreResult<Value> {
        let stored: Option<String> = self
            .db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .query_row("SELECT data FROM paper_state WHERE paper_id=?1", [paper_id], |r| r.get(0))
            .optional()
            .map_err(|e| err("文献状态", e))?;
        Ok(stored
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(json!({})))
    }
    pub(crate) fn merge_paper_state(&self, paper_id: &str, patch: &Value) -> CoreResult<Value> {
        let mut state = self.paper_state(paper_id)?;
        merge(&mut state, patch);
        self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("INSERT INTO paper_state(paper_id,data,updated_at) VALUES(?1,?2,?3) ON CONFLICT(paper_id) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",params![paper_id,state.to_string(),now()]).map_err(|e|err("文献状态保存",e))?;
        Ok(state)
    }

    /// Chooses the attachment that is meant. Never falls back to "the first PDF": with
    /// several PDFs and no explicit or preferred choice the result is `ambiguous`.
    pub(crate) fn resolve_attachment(&self, paper_id: &str, requested: &str) -> CoreResult<Value> {
        self.resolve_attachment_within(paper_id, requested, crate::zotero::LISTING_REUSE)
    }
    pub(crate) fn resolve_attachment_within(&self, paper_id: &str, requested: &str, max_age: std::time::Duration) -> CoreResult<Value> {
        let listing = self.attachment_listing(paper_id, max_age)?;
        let mut result=self.resolve_in_listing(paper_id, requested, &listing)?;
        result["listingSource"]=listing["source"].clone();
        result["listingComplete"]=json!(listing["complete"]==true);
        Ok(result)
    }
    /// The choice among the attachments of one listing, so that a caller that already holds
    /// the listing reports a choice consistent with it and does not ask Zotero again.
    pub(crate) fn resolve_in_listing(&self, paper_id: &str, requested: &str, listing: &Value) -> CoreResult<Value> {
        let mut items = Vec::new();
        for attachment in listing["items"].as_array().into_iter().flatten() {
            let mut item = attachment.clone();
            let state = self.attachment_state(paper_id, text(attachment, "key"))?;
            item["role"] = state.get("role").cloned().unwrap_or(json!(""));
            item["available"] = json!(available(attachment));
            item["isPdf"] = json!(is_pdf(attachment));
            items.push(item);
        }
        let pdfs: Vec<&Value> = items.iter().filter(|a| is_pdf(a)).collect();
        let candidates = pdfs.iter().map(|a| brief(a)).collect::<Vec<_>>();
        let failed = |status: &str, message: String| {
            Ok(json!({"status":status,"message":message,"candidates":candidates,"listingSource":listing["source"],"listingComplete":listing["complete"]==true}))
        };
        if !requested.is_empty() {
            let Some(found) = items.iter().find(|a| text(a, "key") == requested) else {
                return failed("not-found", format!("附件 {requested} 不在此文献的附件列表中，可能已在 Zotero 中删除或移动。请重新选择附件。"));
            };
            if !is_pdf(found) {
                return failed("not-pdf", "所选附件不是 PDF。".into());
            }
            if !available(found) {
                return failed("unavailable", "所选 PDF 附件没有可用的本地文件。请在 Zotero 下载/同步该附件后重试；原附件与文献没有修改。未改用其他附件。".into());
            }
            // `pdfCount` lets a reader tab say which attachment it shows when there are several.
            return Ok(json!({"status":"resolved","by":"explicit","attachment":found,"pdfCount":pdfs.len()}));
        }
        let preferred = text(&self.paper_state(paper_id)?, "preferredAttachmentKey").to_string();
        if !preferred.is_empty() {
            return match items.iter().find(|a| text(a, "key") == preferred) {
                Some(found) if is_pdf(found) && available(found) => Ok(json!({"status":"resolved","by":"preferred","attachment":found,"pdfCount":pdfs.len()})),
                Some(_) => failed("preferred-unavailable", "首选阅读附件当前没有可用的本地文件。请在 Zotero 下载该附件，或重新选择首选附件。".into()),
                None => failed("preferred-unavailable", "首选阅读附件已不在此文献的附件列表中（可能已删除）。请重新选择附件。".into()),
            };
        }
        let usable: Vec<&&Value> = pdfs.iter().filter(|a| available(a)).collect();
        match usable.len() {
            // One openable PDF leaves nothing to choose between; PDFs without a local file are reported.
            1 => Ok(json!({"status":"resolved","by":if pdfs.len()==1{"only-pdf"}else{"only-available-pdf"},"attachment":usable[0],"unavailablePdfs":pdfs.len()-1,"pdfCount":pdfs.len()})),
            0 if pdfs.is_empty() => failed("no-attachments", if listing["source"]=="cache"{"此文献在工作站缓存中没有 PDF 附件记录。请连接 Zotero 后重新读取附件列表。".into()}else{"此文献没有 PDF 附件。".into()}),
            0 => failed("no-available-pdf", "PDF附件没有可用的本地文件。请在Zotero下载/同步附件后重试，或选择已有本地PDF；原附件与文献没有修改。".into()),
            _ => failed("ambiguous", format!("此文献有 {} 个可打开的 PDF 附件，尚未指定要使用哪一个。请选择附件，或设置首选阅读附件。", usable.len())),
        }
    }

    /// Everything the detail page shows for one paper.
    pub(crate) fn paper_detail(&self, args: &Value) -> CoreResult<Value> {
        let requested = text(args, "paperId");
        let paper = if args["refresh"] == false {
            self.paper(requested)?
        } else {
            self.zotero_refresh_paper(requested)?
        };
        let paper_id = text(&paper, "id").to_string();
        let parent_key = text(&paper, "key").to_string();
        let listing = self.zotero_attachments(&paper_id)?;
        let preferred = text(&self.paper_state(&paper_id)?, "preferredAttachmentKey").to_string();
        let mut attachments = Vec::new();
        for attachment in listing["items"].as_array().into_iter().flatten() {
            let key = text(attachment, "key");
            let state = self.attachment_state(&paper_id, key)?;
            let mut item = attachment.clone();
            let pdf = is_pdf(attachment);
            item["available"] = json!(available(attachment));
            item["isPdf"] = json!(pdf);
            item["role"] = state.get("role").cloned().unwrap_or(json!(""));
            item["preferred"] = json!(key == preferred);
            item["lastReadAt"] = state["lastReadAt"].clone();
            item["pageCount"] = state["pageCount"].clone();
            item["contextExcluded"] = json!(state["contextExcluded"] == true);
            // Size or modification time differing from the last read means the file was replaced.
            let read_before = !text(&state, "sha256").is_empty();
            item["changedSinceLastRead"] = json!(read_before
                && ((state["bytes"].is_number() && state["bytes"] != attachment["bytes"])
                    || (state["fileModifiedAt"].is_string() && state["fileModifiedAt"] != attachment["fileModifiedAt"])));
            if pdf {
                item["mineru"] = self.mineru_attachment_status(&paper_id, &parent_key, attachment);
                item["textIndex"] = self.text_index_state(&paper_id, key);
            }
            attachments.push(item);
        }
        let choice = self.resolve_in_listing(&paper_id, "", &listing)?;
        let collections = self.collection_paths(&paper, listing["source"] == "zotero-local-api")?;
        let mut workbench_notes = self.notes(&paper_id)?["items"].as_array().cloned().unwrap_or_default();
        for note in &mut workbench_notes {
            note["source"] = json!("workbench");
            note["readOnly"] = json!(false);
        }
        let projects = self
            .project_list()?["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["paperIds"].as_array().is_some_and(|ids| ids.iter().any(|v| v.as_str() == Some(paper_id.as_str()))))
            .map(|p| json!({"id":p["id"],"name":p["name"]}))
            .collect::<Vec<_>>();
        let (evidence, annotations): (i64, i64) = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            (
                db.query_row("SELECT COUNT(*) FROM evidence WHERE paper_id=?1", [&paper_id], |r| r.get(0)).unwrap_or(0),
                db.query_row("SELECT COUNT(*) FROM annotations WHERE paper_id=?1", [&paper_id], |r| r.get(0)).unwrap_or(0),
            )
        };
        let citation = if paper["citationCount"].is_number() {
            json!({"count":paper["citationCount"],"source":citation_source(&paper),"retrievedAt":paper["citationUpdatedAt"],"status":paper["citationStatus"]})
        } else {
            json!({"count":Value::Null,"status":"尚未查询","note":"引用数量来自公开索引的实际查询；未查询或查询失败时不显示为 0。"})
        };
        Ok(json!({
            "paper":paper,
            "journal":self.journal_info(&json!({"paperId":paper_id}))?,
            "attachments":attachments,
            "attachmentChoice":{"status":choice["status"],"by":choice["by"],"attachmentKey":choice["attachment"]["key"],"message":choice["message"]},
            "preferredAttachmentKey":preferred,
            "zoteroNotes":listing["notes"],
            "workbenchNotes":workbench_notes,
            "summaries":self.summary_overview(&paper_id)?,
            "collections":collections,
            "projects":projects,
            "counts":{"evidence":evidence,"annotations":annotations},
            "citation":citation,
            "venueMetrics":paper.get("venueMetrics").cloned().unwrap_or(Value::Null),
            "roles":ROLES.iter().map(|(id,label)|json!({"id":id,"label":label})).collect::<Vec<_>>(),
            "source":listing["source"],
            "cachedAt":listing["cachedAt"],
            "warning":listing.get("warning").cloned().or(paper.get("refreshWarning").cloned()).unwrap_or(Value::Null),
            "truncated":listing["truncated"],
            "libraryIdentity":listing["libraryIdentity"]
        }))
    }
    /// Names and paths of the collections a paper is in. The collection list is normally
    /// cached when the library sidebar loads; when a collection of this paper is not in the
    /// cache and Zotero is answering (`live`), the list is read once so that the detail
    /// page does not depend on another view having been opened first.
    fn collection_paths(&self, paper: &Value, live: bool) -> CoreResult<Vec<Value>> {
        let keys: Vec<&str> = paper["collections"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let cached = self.json_records("SELECT data FROM collections WHERE ?1=''", "")?;
        let mut all = cached["items"].as_array().cloned().unwrap_or_default();
        if live && keys.iter().any(|key| !all.iter().any(|c| text(c, "key") == *key)) {
            if let Ok(fresh) = self.zotero_collections() {
                if fresh["source"] != "cache" {
                    all = fresh["items"].as_array().cloned().unwrap_or_default();
                }
            }
        }
        let mut out = Vec::new();
        for key in keys {
            let mut names = Vec::new();
            let mut cursor = key.to_string();
            for _ in 0..32 {
                let Some(found) = all.iter().find(|c| text(c, "key") == cursor) else { break };
                names.push(text(found, "name").to_string());
                cursor = text(found, "parentKey").to_string();
                if cursor.is_empty() {
                    break;
                }
            }
            names.reverse();
            out.push(json!({"key":key,"name":names.last().cloned().unwrap_or_default(),"path":if names.is_empty(){"（分类未缓存）".to_string()}else{names.join(" / ")}}));
        }
        Ok(out)
    }

    /// Stores the user's choice of role, preferred attachment and context eligibility.
    pub(crate) fn attachment_set(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        let paper_id = text(&paper, "id");
        let key = text(args, "attachmentKey");
        let listing = self.attachment_listing(paper_id, crate::zotero::LISTING_REUSE)?;
        let Some(attachment) = listing["items"].as_array().into_iter().flatten().find(|a| text(a, "key") == key) else {
            return Err("附件设置：该附件不属于此文献".into());
        };
        let mut patch = json!({});
        if let Some(message) = args.get("textExtractionError") {
            if !message.is_null() && !message.as_str().is_some_and(|value| value.len() <= 2000) { return Err("PDF 文本准备错误说明格式无效。".into()); }
            patch["textExtractionError"] = message.clone();
        }
        if let Some(role) = args.get("role").and_then(Value::as_str) {
            if !role.is_empty() && !ROLES.iter().any(|(id, _)| *id == role) {
                return Err("附件角色只能是原文、译文、补充材料、MinerU 解析结果或其他".into());
            }
            if role == "original" && !is_pdf(attachment) { return Err("原文角色需要 PDF；解析 Markdown 或 ZIP 请选 MinerU 解析结果。".into()); }
            if role == "mineru" && is_pdf(attachment) { return Err("PDF 是阅读原文；MinerU 解析结果请使用 Markdown 或 ZIP。".into()); }
            patch["role"] = if role.is_empty() { Value::Null } else { json!(role) };
            patch["roleSetAt"] = json!(now());
        }
        if let Some(excluded) = args.get("contextExcluded").and_then(Value::as_bool) {
            patch["contextExcluded"] = if excluded { json!(true) } else { Value::Null };
        }
        let state = self.merge_attachment_state(paper_id, key, &patch)?;
        if let Some(preferred) = args.get("preferred").and_then(Value::as_bool) {
            if preferred {
                if !is_pdf(attachment) {
                    return Err("首选阅读附件必须是 PDF".into());
                }
                self.merge_paper_state(paper_id, &json!({"preferredAttachmentKey":key,"preferredSetAt":now()}))?;
            } else if text(&self.paper_state(paper_id)?, "preferredAttachmentKey") == key {
                self.merge_paper_state(paper_id, &json!({"preferredAttachmentKey":Value::Null,"preferredSetAt":Value::Null}))?;
            }
        }
        Ok(json!({"paperId":paper_id,"attachmentKey":key,"state":state,"preferredAttachmentKey":self.paper_state(paper_id)?["preferredAttachmentKey"]}))
    }
    /// The reader reports facts only it can know, such as the rendered page count.
    pub(crate) fn attachment_observe(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        let key = text(args, "attachmentKey");
        if key.is_empty() {
            return Err("附件观察需要附件key".into());
        }
        let pages = args["pageCount"].as_i64().filter(|p| *p > 0 && *p < 100_000).ok_or("页数无效")?;
        self.merge_attachment_state(text(&paper, "id"), key, &json!({"pageCount":pages,"pageCountSource":"pdfjs","pageCountAt":now()}))
    }
}
