//! AI summaries of papers: templates, versions, provenance and reuse.
//!
//! Core never calls a model here. It plans bounded requests from the chosen attachment's
//! indexed source, renders the prompts and hands them out step by step;
//! the desktop shell asks the model route the user chose and reports what came back
//! (`runs.rs`). A finished run is saved as a new version. Nothing overwrites an existing
//! version, so a summary the user edited survives every regeneration.
//!
//! Every version records what it was written from: the level actually read (parsed full
//! text, PDF text layer or only the abstract), the attachment, the sections and whether
//! they were cut. An abstract-level summary carries that label wherever it is shown.

mod runs;
mod activity;
mod library;
pub(crate) mod templates;
#[cfg(test)]
mod tests;
pub(crate) mod zotero_write;

use crate::{err, hash, id, now, text, Core, CoreResult};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;

/// Tables owned by this module. Additive and idempotent; see `MODULE_SCHEMAS` in lib.rs.
/// `summaries` holds finished versions, `summary_runs` every generation with its steps
/// (including failed and cancelled ones, so that only the failed steps need to be retried).
pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS summaries(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,attachment_key TEXT NOT NULL DEFAULT '',version INTEGER NOT NULL,status TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS summaries_paper ON summaries(paper_id,version);
CREATE TABLE IF NOT EXISTS summary_templates(id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS summary_runs(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,status TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS summary_runs_paper ON summary_runs(paper_id,updated_at);
";

/// Columns of `summaries` that are merged into a record and taken out again when it is stored.
const COLUMNS: [&str; 7] = ["id", "paperId", "attachmentKey", "version", "status", "createdAt", "updatedAt"];
const MAX_CONTENT_BYTES: usize = 2 * 1024 * 1024;

pub(crate) fn level_label(level: &str) -> &'static str {
    match level {
        "fulltext-mineru" => "全文（MinerU 解析）",
        "fulltext-pdf-text" => "全文（PDF 文本层）",
        "metadata-abstract" => "仅依据摘要（未读取全文）",
        _ => "没有可读取的内容",
    }
}

/// An id that stays unique when several are made within one clock tick.
fn new_id(prefix: &str, salt: &str) -> String {
    let base = id(prefix);
    format!("{base}-{}", &hash(format!("{base}{salt}").as_bytes())[..6])
}

fn paper_brief(paper: &Value) -> Value {
    json!({"title":paper["title"],"authors":paper["authors"].as_array().cloned().unwrap_or_default(),"year":paper["year"],"venue":paper["venue"],"doi":paper["doi"],"key":paper["key"]})
}

/// What a reader must know before trusting a summary, in the order of importance.
fn notices(record: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let coverage = &record["coverage"];
    if text(record, "sourceLevel") == "metadata-abstract" {
        out.push("仅依据摘要：这份总结只读取了文献库中的摘要，没有读取全文，不能当作全文总结。".to_string());
    } else if coverage["truncated"] == true {
        let mut notice = format!("部分覆盖：{} 个正文片段没有完整提供", coverage["sectionsPartial"].as_u64().unwrap_or(0));
        let omitted = coverage["sectionsOmitted"].as_u64().unwrap_or(0);
        if omitted > 0 {
            notice.push_str(&format!("，{omitted} 个正文片段没有提供"));
        }
        out.push(format!("{notice}。"));
    }
    if text(record, "status") == "incomplete" {
        out.push("不完整：模型输出在长度上限处被截断。".to_string());
    }
    out
}

fn coverage_text(coverage: &Value) -> String {
    let characters = coverage["characters"].as_u64().unwrap_or(0);
    if coverage["abstractOnly"] == true {
        return format!("只读取了摘要（{characters} 个字符），没有读取全文");
    }
    let mut out = format!(
        "纳入 {}/{} 个正文片段，提供 {characters}/{} 个字符",
        coverage["sectionsIncluded"].as_u64().unwrap_or(0),
        coverage["sectionsTotal"].as_u64().unwrap_or(0),
        coverage["totalCharacters"].as_u64().unwrap_or(0)
    );
    if coverage["truncated"] == true {
        out.push_str(&format!("；{} 个片段没有完整提供", coverage["sectionsPartial"].as_u64().unwrap_or(0)));
    }
    // Sections left out for the budget are a gap; back matter (statements, thanks) is not text to read.
    let left_out = |budget: bool| -> Vec<&str> { coverage["sections"].as_array().into_iter().flatten().filter(|s| s["included"] != true && (s["reason"] == "context-budget") == budget).map(|s| text(s, "heading")).filter(|h| !h.is_empty()).collect() };
    let listed = |names: &[&str]| format!("{}{}", names.iter().take(4).copied().collect::<Vec<_>>().join("、"), if names.len() > 4 { " 等" } else { "" });
    let unread = left_out(true);
    if !unread.is_empty() {
        out.push_str(&format!("；因篇幅没有提供 {} 个正文片段（{}）", unread.len(), listed(&unread)));
    }
    let back: Vec<&str> = coverage["sections"].as_array().into_iter().flatten().filter(|section| section["reason"] == "back-matter").map(|section| text(section, "heading")).collect();
    if !back.is_empty() {
        out.push_str(&format!("；未纳入后置部分 {} 个（{}）", back.len(), listed(&back)));
    }
    let focused: Vec<&str> = coverage["sections"].as_array().into_iter().flatten().filter(|section| section["reason"] == "not-in-template-focus").map(|section| text(section, "heading")).collect();
    if !focused.is_empty() { out.push_str(&format!("；模板范围外 {} 个片段（{}）", focused.len(), listed(&focused))); }
    out
}

/// A record as the UI reads it: the stored fields plus the labels derived from them.
fn view(record: &Value, latest: bool) -> Value {
    let mut out = record.clone();
    out["templateId"] = record["template"]["id"].clone();
    out["templateName"] = record["template"]["name"].clone();
    out["templateVersion"] = record["template"]["version"].clone();
    out["sourceLabel"] = json!(level_label(text(record, "sourceLevel")));
    out["coverageText"] = json!(coverage_text(&record["coverage"]));
    out["notices"] = json!(notices(record));
    out["latest"] = json!(latest);
    out
}

/// The summary as a self-contained Markdown document: what it is, what it was written
/// from, then the text. Used for notes, exports and the Zotero child note, so the source
/// level travels with the content wherever it goes.
pub(crate) fn summary_document(record: &Value) -> String {
    let paper = &record["paper"];
    let template = &record["template"];
    let source = &record["source"];
    let mut flags = vec!["AI 生成内容".to_string(), level_label(text(record, "sourceLevel")).to_string()];
    if text(record, "status") == "incomplete" {
        flags.push("不完整".into());
    }
    if record["edited"] == true {
        flags.push("已人工修改".into());
    }
    let mut out = format!("# {}：{}\n\n> **{}**\n", text(template, "name"), text(paper, "title"), flags.join(" · "));
    // Blank quote lines keep the label, each notice and the list as separate paragraphs.
    for notice in notices(record) {
        out.push_str(&format!(">\n> {notice}\n"));
    }
    out.push_str(">\n");
    let authors: Vec<&str> = paper["authors"].as_array().into_iter().flatten().filter_map(Value::as_str).take(6).collect();
    let mut citation = authors.join("、");
    if let Some(year) = paper["year"].as_i64() {
        citation.push_str(&format!("（{year}）"));
    }
    for part in [text(paper, "title"), text(paper, "venue")] {
        if !part.is_empty() {
            citation.push_str(&format!(" {part}."));
        }
    }
    if !text(paper, "doi").is_empty() {
        citation.push_str(&format!(" DOI: {}", text(paper, "doi")));
    }
    out.push_str(&format!("> - 文献：{}\n", citation.trim()));
    let attachment = match text(source, "attachmentKey") {
        "" => "未读取附件".to_string(),
        key => {
            let name = [text(source, "attachmentFilename"), text(source, "attachmentTitle"), text(source, "attachmentLabel")].into_iter().find(|n| !n.is_empty()).unwrap_or("附件");
            format!("{name}（{key}）")
        }
    };
    out.push_str(&format!("> - 来源等级：{}；附件：{attachment}\n", level_label(text(record, "sourceLevel"))));
    out.push_str(&format!("> - 覆盖范围：{}\n", coverage_text(&record["coverage"])));
    let model = match text(record, "model") {
        "" => "未报告",
        model => model,
    };
    let route = match text(record, "routeLabel") {
        "" => text(record, "route"),
        label => label,
    };
    out.push_str(&format!("> - 模型：{model}（{route}）；模板：{} v{}；生成时间：{}\n", text(template, "name"), template["version"].as_u64().unwrap_or(1), text(record, "createdAt")));
    let edited = if record["edited"] == true { format!("是，最后修改于 {}", text(record, "editedAt")) } else { "否".to_string() };
    out.push_str(&format!("> - 人工修改：{edited}\n"));
    out.push_str("> - 标记：〔原文〕原文明确陈述 · 〔综合〕基于证据的综合判断 · 〔AI 建议〕AI 提出的问题或建议 · 〔未找到〕所给证据中未找到\n\n");
    out.push_str(text(record, "content").trim());
    out.push('\n');
    out
}

impl Core {
    /// Operations of this module. Returns `None` for anything it does not own.
    pub(crate) fn summary_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "summaries.templates.list" => self.templates_list(),
            "summaries.templates.get" => self.summary_template(text(args, "id")),
            "summaries.templates.save" => self.template_save(args),
            "summaries.templates.duplicate" => self.template_duplicate(args),
            "summaries.templates.delete" => self.template_delete(args),
            "summaries.templates.reset" => self.template_reset(args),
            "summaries.templates.default" => self.template_default(args),
            "summaries.templates.validate" => self.template_validate(args),
            "summaries.templates.preview" => self.template_preview(args),
            "summaries.templates.export" => self.template_export(args),
            "summaries.templates.import" => self.template_import(args),
            "summaries.targets" => self.summary_targets(args),
            "summaries.prepare" => self.summary_prepare(args),
            "summaries.run.start" => self.summary_run_start(args),
            "summaries.run.record" => self.summary_run_record(args),
            "summaries.run.retry" => self.summary_run_retry(args),
            "summaries.run.cancel" => self.summary_run_cancel(args),
            "summaries.run.get" => self.summary_run_get(args),
            "summaries.run.list" => self.summary_run_list(args),
            "summaries.run.discard" => self.summary_run_discard(args),
            "summaries.activity" => self.summary_activity(args),
            "summaries.library" => self.summary_library(args),
            "summaries.conversation.open" => self.summary_conversation_open(args),
            "summaries.list" => self.summary_list(args),
            "summaries.get" => self.summary_get(args),
            "summaries.update" => self.summary_update(args),
            "summaries.delete" => self.summary_delete(args),
            "summaries.export" => self.summary_export(args),
            "summaries.note.save" => self.summary_note(args),
            "summaries.zotero.status" => self.summary_zotero_status(),
            "summaries.zotero.preview" => self.summary_zotero_preview(args),
            "summaries.zotero.write" => self.summary_zotero_write(args),
            "summaries.zotero.forget" => self.summary_zotero_forget(),
            _ => return None,
        })
    }

    /// Stored versions matching `clause` (a `WHERE` body with one parameter), newest first.
    fn summary_select(&self, clause: &str, arg: &str) -> CoreResult<Vec<Value>> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut stmt = db
            .prepare(&format!("SELECT id,paper_id,attachment_key,version,status,data,created_at,updated_at FROM summaries WHERE {clause} ORDER BY created_at DESC,version DESC LIMIT 200"))
            .map_err(|e| err("AI总结", e))?;
        let rows = stmt
            .query_map([arg], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?, r.get::<_, String>(6)?, r.get::<_, String>(7)?))
            })
            .map_err(|e| err("AI总结", e))?;
        let mut records = Vec::new();
        for row in rows {
            let (summary_id, paper, attachment_key, version, status, data, created, updated) = row.map_err(|e| err("AI总结", e))?;
            let mut record: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
            if !record.is_object() {
                record = json!({});
            }
            record["id"] = json!(summary_id);
            record["paperId"] = json!(paper);
            record["attachmentKey"] = json!(attachment_key);
            record["version"] = json!(version);
            record["status"] = json!(status);
            record["createdAt"] = json!(created);
            record["updatedAt"] = json!(updated);
            records.push(record);
        }
        Ok(records)
    }
    /// Versions of one paper, or the most recent ones of any paper when `paper_id` is empty.
    fn summary_records(&self, paper_id: &str) -> CoreResult<Vec<Value>> {
        self.summary_select("?1='' OR paper_id=?1", paper_id)
    }
    fn summary_record(&self, summary_id: &str) -> CoreResult<Value> {
        self.summary_select("id=?1", summary_id)?.into_iter().next().ok_or_else(|| "AI总结：没有找到这份总结，它可能已被删除".to_string())
    }
    /// A record as the UI reads it, including whether it is the newest of its template.
    fn summary_view(&self, record: &Value) -> CoreResult<Value> {
        let latest = Self::latest_ids(&self.summary_records(text(record, "paperId"))?);
        Ok(view(record, latest.contains(text(record, "id"))))
    }
    /// Stores the JSON document of an existing version. Columns other than the status and
    /// the modification time never change after a version is created.
    fn summary_store(&self, record: &Value) -> CoreResult<Value> {
        let mut data = record.clone();
        if let Some(map) = data.as_object_mut() {
            for column in COLUMNS {
                map.remove(column);
            }
        }
        self.db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .execute("UPDATE summaries SET data=?1,status=?2,updated_at=?3 WHERE id=?4", params![data.to_string(), text(record, "status"), now(), text(record, "id")])
            .map_err(|e| err("AI总结保存", e))?;
        self.summary_record(text(record, "id"))
    }
    /// Ids of the newest version of each template among `records` (which are newest first).
    fn latest_ids(records: &[Value]) -> HashSet<String> {
        let mut seen = HashSet::new();
        records.iter().filter(|r| seen.insert((text(r, "paperId").to_string(), text(&r["template"], "id").to_string()))).map(|r| text(r, "id").to_string()).collect()
    }

    /// Saved summaries of a paper for the detail page, newest first.
    ///
    /// Called by `paper.detail`. Each item: `{id, paperId, attachmentKey, version, status,
    /// createdAt, updatedAt, templateId, templateName, templateVersion, model, route,
    /// sourceLevel, coverage, edited, noteId, markdown, preview}` plus `content, notices,
    /// sourceLabel, coverageText, latest`. `sourceLevel` says what the summary was written
    /// from (`fulltext-mineru`, `fulltext-pdf-text` or `metadata-abstract`). `markdown` and
    /// `preview` already start with the notices (abstract only, partial coverage, cut-off
    /// output), so an abstract-level summary is never shown as a full-text one; `content`
    /// is the text alone. `version` counts within one template of the paper and `latest`
    /// marks the newest version of each template.
    pub(crate) fn summary_overview(&self, paper_id: &str) -> CoreResult<Vec<Value>> {
        let records = self.summary_records(paper_id)?;
        let latest = Self::latest_ids(&records);
        Ok(records
            .iter()
            .take(50)
            .map(|record| {
                let notices = notices(record);
                let content = text(record, "content");
                let lead: String = notices.iter().map(|n| format!("> **{n}**\n")).collect();
                let markdown = if lead.is_empty() { content.to_string() } else { format!("{lead}\n{content}") };
                json!({
                    "id":record["id"],"paperId":record["paperId"],"attachmentKey":record["attachmentKey"],"version":record["version"],"status":record["status"],"createdAt":record["createdAt"],"updatedAt":record["updatedAt"],
                    "templateId":record["template"]["id"],"templateName":record["template"]["name"],"templateVersion":record["template"]["version"],
                    "model":record["model"],"route":record["route"],"sourceLevel":record["sourceLevel"],"coverage":record["coverage"],
                    "edited":record["edited"],"noteId":record["noteId"],"preview":markdown.chars().take(280).collect::<String>(),"markdown":markdown,
                    "content":content,"notices":notices,"sourceLabel":level_label(text(record, "sourceLevel")),"coverageText":coverage_text(&record["coverage"]),"latest":latest.contains(text(record, "id")),
                })
            })
            .collect())
    }

    /// `{paperId}`: every version of the paper, its unfinished runs and the summary notes
    /// Zotero plugins already wrote for it. Without `paperId`: the most recent versions.
    fn summary_list(&self, args: &Value) -> CoreResult<Value> {
        if text(args, "paperId").is_empty() {
            let records = self.summary_records("")?;
            let latest = Self::latest_ids(&records);
            let items: Vec<Value> = records.iter().take(100).map(|r| view(r, latest.contains(text(r, "id")))).collect();
            return Ok(json!({"items":items,"runs":[],"pluginNotes":[]}));
        }
        let paper = self.paper(text(args, "paperId"))?;
        let paper_id = text(&paper, "id");
        let records = self.summary_records(paper_id)?;
        let latest = Self::latest_ids(&records);
        let items: Vec<Value> = records.iter().map(|r| view(r, latest.contains(text(r, "id")))).collect();
        let (plugin_notes, warning) = self.summary_plugin_notes(paper_id, true);
        Ok(json!({"paperId":paper_id,"paper":paper_brief(&paper),"items":items,"runs":self.summary_runs(paper_id)?,"pluginNotes":plugin_notes,"warning":warning}))
    }
    fn summary_get(&self, args: &Value) -> CoreResult<Value> {
        let record = self.summary_record(text(args, "id"))?;
        let mut out = self.summary_view(&record)?;
        out["document"] = json!(summary_document(&record));
        Ok(out)
    }

    /// A human edit: `{id, content, expectedUpdatedAt?}`, or `{id, restoreGenerated:true}`
    /// to return to what the model wrote. The generated text is kept beside the edit.
    fn summary_update(&self, args: &Value) -> CoreResult<Value> {
        let mut record = self.summary_record(text(args, "id"))?;
        let expected = text(args, "expectedUpdatedAt");
        if !expected.is_empty() && expected != text(&record, "updatedAt") {
            return Err("AI总结：这份总结已在别处被修改，请重新加载后再保存".into());
        }
        if args["restoreGenerated"] == true {
            if record["edited"] != true {
                return self.summary_view(&record);
            }
            record["content"] = record["generatedContent"].clone();
            record["edited"] = json!(false);
            record["editedAt"] = Value::Null;
            record["restoredAt"] = json!(now());
            if let Some(map) = record.as_object_mut() {
                map.remove("generatedContent");
            }
        } else {
            let content = text(args, "content").trim().to_string();
            if content.is_empty() {
                return Err("AI总结：内容不能为空。不需要这份总结时可以删除它。".into());
            }
            if content.len() > MAX_CONTENT_BYTES {
                return Err("AI总结：内容超过 2MB".into());
            }
            if content == text(&record, "content") {
                return self.summary_view(&record);
            }
            if record["edited"] != true {
                record["generatedContent"] = record["content"].clone();
            }
            // Typing the generated text back in is not an edit any more.
            let same_as_generated = content == text(&record, "generatedContent");
            record["content"] = json!(content);
            record["edited"] = json!(!same_as_generated);
            record["editedAt"] = if same_as_generated { Value::Null } else { json!(now()) };
            if same_as_generated {
                if let Some(map) = record.as_object_mut() {
                    map.remove("generatedContent");
                }
            }
        }
        let stored = self.summary_store(&record)?;
        self.summary_view(&stored)
    }
    fn summary_delete(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("AI总结：删除一个版本需要明确确认 confirmed:true".into());
        }
        let record = self.summary_record(text(args, "id"))?;
        self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("DELETE FROM summaries WHERE id=?1", [text(&record, "id")]).map_err(|e| err("AI总结删除", e))?;
        let zotero_notes: Vec<Value> = record["zotero"]["writes"].as_array().into_iter().flatten().map(|w| w["noteKey"].clone()).collect();
        Ok(json!({"id":record["id"],"deleted":true,"noteKept":record["noteId"],"zoteroNotesKept":zotero_notes,"note":"已保存的工作站笔记和已写入 Zotero 的子笔记不会随之删除。"}))
    }
    /// `{id, save?}`: the Markdown document; with `save:true` also written to the export folder.
    fn summary_export(&self, args: &Value) -> CoreResult<Value> {
        let record = self.summary_record(text(args, "id"))?;
        let markdown = summary_document(&record);
        let safe = |value: &str, cap: usize| value.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(cap).collect::<String>();
        let stem = format!("summary-{}-{}-v{}", safe(text(&record, "paperId"), 28), safe(text(&record["template"], "id"), 28), record["version"].as_i64().unwrap_or(1));
        let mut out = json!({"id":record["id"],"filename":format!("{stem}.md"),"markdown":markdown});
        if args["save"] == true {
            let path = self.output_directory("summaries")?.join(format!("{}.md", id(&stem)));
            fs::write(&path, &markdown).map_err(|e| err("AI总结导出", e))?;
            out["path"] = json!(path);
        }
        Ok(out)
    }

    fn note_row(&self, note_id: &str) -> CoreResult<Option<(String, String, String, String)>> {
        self.db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .query_row("SELECT paper_id,title,content,updated_at FROM notes WHERE id=?1", [note_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()
            .map_err(|e| err("笔记", e))
    }
    /// Saves a version as a workbench Markdown note linked to the paper, or connects it to
    /// a note that already exists. `{id, mode?, noteId?}` with `mode`:
    /// - `auto` (default): create the note; later, refresh it only while it still is
    ///   exactly what was written. A note changed by hand is reported as `conflict` and
    ///   left alone.
    /// - `new`: always create another note.
    /// - `append` + `noteId`: add the summary to the end of an existing note.
    /// - `link` + `noteId`: only record the association; the note is not changed.
    fn summary_note(&self, args: &Value) -> CoreResult<Value> {
        let mut record = self.summary_record(text(args, "id"))?;
        let document = summary_document(&record);
        let digest = hash(document.as_bytes());
        let mode = match text(args, "mode") {
            "" | "auto" => "auto",
            "new" => "new",
            "append" => "append",
            "link" => "link",
            _ => return Err("AI总结：笔记保存方式只能是 auto、new、append 或 link".into()),
        };
        let paper_id = text(&record, "paperId").to_string();
        let linked = text(&record, "noteId").to_string();
        let finish = |core: &Self, mut record: Value, note_id: &str, how: &str, written: Option<String>, status: &str| -> CoreResult<Value> {
            if !linked.is_empty() && linked != note_id {
                let mut previous = record["previousNoteIds"].as_array().cloned().unwrap_or_default();
                if !previous.iter().any(|p| p == linked.as_str()) {
                    previous.push(json!(linked));
                }
                record["previousNoteIds"] = json!(previous);
            }
            record["noteId"] = json!(note_id);
            record["note"] = json!({"id":note_id,"mode":how,"contentSha":written,"savedAt":now()});
            let stored = core.summary_store(&record)?;
            Ok(json!({"status":status,"noteId":note_id,"summary":core.summary_view(&stored)?}))
        };
        if matches!(mode, "append" | "link") {
            let target = text(args, "noteId");
            let Some((note_paper, title, content, updated)) = self.note_row(target)? else {
                return Err("AI总结：没有找到要关联的笔记".into());
            };
            if mode == "link" {
                return finish(self, record, target, "linked", None, "linked");
            }
            let combined = format!("{}\n\n---\n\n{document}", content.trim_end());
            self.call("notes.save", json!({"id":target,"paperId":note_paper,"title":title,"content":combined,"expectedUpdatedAt":updated}))?;
            return finish(self, record, target, "appended", None, "appended");
        }
        if mode == "auto" && !linked.is_empty() {
            if let Some((note_paper, title, content, updated)) = self.note_row(&linked)? {
                let ours = text(&record["note"], "mode") == "created" && text(&record["note"], "contentSha") == hash(content.as_bytes());
                if !ours {
                    return Ok(json!({"status":"conflict","noteId":linked,"message":"关联的笔记在保存之后被修改过，或是你自己的笔记，不会被覆盖。可以另存为新笔记。"}));
                }
                if text(&record["note"], "contentSha") == digest {
                    return Ok(json!({"status":"unchanged","noteId":linked,"summary":self.summary_view(&record)?}));
                }
                self.call("notes.save", json!({"id":linked,"paperId":note_paper,"title":title,"content":document,"expectedUpdatedAt":updated}))?;
                return finish(self, record, &linked, "created", Some(digest), "updated");
            }
        }
        let title: String = format!("AI 总结 · {} · {}", text(&record["template"], "name"), text(&record["paper"], "title")).chars().take(120).collect();
        let saved = self.call("notes.save", json!({"paperId":paper_id,"title":title,"content":document}))?;
        let note_id = text(&saved["note"], "id").to_string();
        record["noteCreatedAt"] = json!(now());
        finish(self, record, &note_id, "created", Some(digest), "created")
    }
}
