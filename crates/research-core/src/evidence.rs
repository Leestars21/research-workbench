//! The evidence matrix: one cell per paper and field, each with its source passage,
//! page and review state. Cells a person has reviewed or edited are never replaced
//! automatically; "not found in what was searched" is kept apart from "the paper says it
//! does not report this".

use crate::{context::retrieval_terms, err, id, now, text, Core, CoreResult};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;

/// The states a cell can be in, with the label shown to the user.
pub(crate) const STATUSES: [(&str, &str); 6] = [
    ("extracted", "已提取待核验"),
    ("verified", "已人工核验"),
    ("not-found", "未检索到"),
    ("not-reported", "原文明确未报告"),
    ("insufficient-source", "来源不足"),
    ("parse-failed", "解析失败"),
];
/// Values the keyword excerpt writes itself; anything else in such a cell was typed by a person.
pub(crate) const KEYWORD_PLACEHOLDERS: [&str; 3] = ["待核验摘录", "未检出，待人工核验", ""];

/// True when a person confirmed the cell against the source.
pub(crate) fn reviewed(cell: &Value) -> bool {
    matches!(text(cell, "verification"), "verified" | "human_verified")
}
/// The state of a cell, also for cells stored before states were recorded.
pub(crate) fn cell_status(cell: &Value) -> &'static str {
    let stored = text(cell, "status");
    if reviewed(cell) {
        return if stored == "not-reported" { "not-reported" } else { "verified" };
    }
    match stored {
        "not-found" => "not-found",
        "not-reported" => "not-reported",
        "insufficient-source" => "insufficient-source",
        "parse-failed" => "parse-failed",
        _ if text(cell, "verification") == "not-found-in-index" => "not-found",
        _ => "extracted",
    }
}
pub(crate) fn status_label(status: &str) -> &'static str {
    STATUSES.iter().find(|(id, _)| *id == status).map(|(_, label)| *label).unwrap_or("已提取待核验")
}
/// Why an automatic run must leave this cell alone, if it must.
pub(crate) fn protection(cell: &Value) -> Option<&'static str> {
    if reviewed(cell) {
        return Some("已人工核验");
    }
    if cell["edited"] == true {
        return Some("已人工修改");
    }
    match text(cell, "method") {
        // Edits made before they were tracked show as a value the excerpt never writes.
        "keyword-excerpt" => (!KEYWORD_PLACEHOLDERS.contains(&text(cell, "value"))).then_some("已人工修改"),
        "agent-artifact" => Some("Agent 成果候选"),
        "ai-extraction" => None,
        _ => Some("人工录入"),
    }
}
/// English search words for a field of the matrix: the user's own query, a known Chinese
/// field name, or the shared glossary applied to the name and its description.
pub(crate) fn field_terms(name: &str, query: &str, description: &str) -> Vec<String> {
    let split = |value: &str| value.split_whitespace().map(str::to_string).collect::<Vec<_>>();
    if !query.trim().is_empty() {
        let mut terms = split(query);
        for term in retrieval_terms(query).0 {
            if !terms.iter().any(|t| t.eq_ignore_ascii_case(&term)) {
                terms.push(term);
            }
        }
        return terms;
    }
    let known = field_keywords(name);
    if known != name {
        return split(known);
    }
    let terms = retrieval_terms(&format!("{name} {description}")).0;
    if terms.is_empty() {
        split(name)
    } else {
        terms
    }
}
fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| !v.is_null())
}

impl Core {
    pub(crate) fn evidence_save(&self, args: &Value) -> CoreResult<Value> {
        let quote = text(args, "quote");
        let verification = text(args, "verification");
        if text(args, "paperId").is_empty() || text(args, "field").is_empty() {
            return Err("证据必须关联论文与字段".into());
        }
        let mut item = args.clone();
        item["id"] = json!(if text(args, "id").is_empty() {
            id("evidence")
        } else {
            text(args, "id").into()
        });
        if args.get("page").is_some_and(|p| !p.is_null() && p.as_u64().filter(|v| *v > 0).is_none()) {
            return Err("证据页码必须从1开始；未知页码应为null".into());
        }
        item["updatedAt"] = json!(now());
        if verification.is_empty() {
            item["verification"] = json!("pending");
        }
        // Derived on every read; never taken from the caller.
        for derived in ["paperTitle", "reviewed", "protected", "statusLabel", "expectedAbsent", "expectedUpdatedAt"] {
            if let Some(object) = item.as_object_mut() {
                object.remove(derived);
            }
        }
        let db = self.db.lock().map_err(|_|"SQLite 锁失效".to_string())?;
        let stored: Option<String> = db.query_row("SELECT data FROM evidence WHERE id=?1", [text(&item,"id")], |r|r.get(0)).ok();
        let old = stored.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok());
        if args["expectedAbsent"]==true&&stored.is_some() {return Err("证据ID已存在，原单元格未覆盖，请重新核对保存回执。".into());}
        if args.get("expectedUpdatedAt").is_some_and(|version|old.as_ref().is_none_or(|saved|version!=&saved["updatedAt"])) {return Err("证据已变化，请重新读取并审核；原单元格未修改。".into());}
        // A verified value needs its passage. The one exception is a cell a person already
        // confirmed as "not reported" through `evidence.review`: there is nothing to quote.
        let confirmed_absence = old.as_ref().is_some_and(|o| reviewed(o) && text(o, "status") == "not-reported") && text(&item, "status") == "not-reported";
        if verification == "verified" && quote.is_empty() && !confirmed_absence {
            return Err("已核验的证据需要原文摘录".into());
        }
        item["createdAt"] = old.as_ref().and_then(|v| v.get("createdAt")).cloned().unwrap_or_else(|| json!(now()));
        match &old {
            Some(old) => {
                let source_changed = ["paperId", "attachmentKey", "quote", "page", "source"].iter().any(|k| old.get(*k) != item.get(*k));
                if text(old, "verification") == "verified" && source_changed && verification == "verified" {
                    item["verification"] = json!("pending");
                    item["reviewResetReason"] = json!("来源或原文发生修改，请重新对照核验");
                }
                // A change made through this operation is a person's: automatic runs keep away.
                if ["value", "quote", "page"].iter().any(|k| present(old.get(*k)) != present(item.get(*k))) {
                    item["edited"] = json!(true);
                    item["editedAt"] = json!(now());
                } else if old["edited"] == true {
                    item["edited"] = json!(true);
                }
                if text(&item, "method").is_empty() && !text(old, "method").is_empty() {
                    item["method"] = old["method"].clone();
                }
            }
            None if text(&item, "method").is_empty() => item["method"] = json!("manual"),
            None => {}
        }
        item["status"] = json!(cell_status(&item));
        db.execute("INSERT INTO evidence(id,paper_id,field,data) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET paper_id=excluded.paper_id,field=excluded.field,data=excluded.data",params![text(&item,"id"),text(&item,"paperId"),text(&item,"field"),item.to_string()]).map_err(|e|err("证据保存",e))?;
        Ok(item)
    }
    /// Cells as stored, without the fields derived for display.
    pub(crate) fn evidence_cells(&self, paper_id: &str) -> CoreResult<Vec<Value>> {
        let found = self.json_records("SELECT data FROM evidence WHERE ?1='' OR paper_id=?1 ORDER BY rowid DESC", paper_id)?;
        Ok(found["items"].as_array().cloned().unwrap_or_default())
    }
    /// Whether the page of a cell may be opened, as things are now: `(pageStatus, linkable)`.
    /// A passage that changed since the quote was taken is never a link target; a page a
    /// person confirmed is; otherwise the indexed passage decides, and a page that was only
    /// typed in is not a link.
    fn cell_page_state(&self, cell: &Value, trust: &mut crate::research::PageTrust) -> (String, bool) {
        let has_page = cell["page"].as_u64().is_some_and(|page| page > 0);
        let passage_id = text(cell, "passageId");
        let located = (!passage_id.is_empty()).then(|| self.quote_location(passage_id, text(cell, "quote"), trust));
        if let Some((status, _, _)) = &located {
            if status == "source-changed" {
                return (status.clone(), false);
            }
        }
        if reviewed(cell) && has_page {
            return ("human-verified".into(), true);
        }
        if let Some((status, linkable, page)) = located {
            return (status, linkable && page == cell["page"]);
        }
        if text(cell, "pageStatus") == "user-selection" && has_page && !text(cell, "attachmentKey").is_empty() {
            return ("user-selection".into(), true);
        }
        if text(cell, "sourceLevel") == "metadata-abstract" {
            return ("metadata-abstract".into(), false);
        }
        ((if has_page { "unverified" } else { "unknown" }).into(), false)
    }
    pub(crate) fn evidence_list(&self, args: &Value) -> CoreResult<Value> {
        let mut items = self.evidence_cells(text(args, "paperId"))?;
        let mut trust = crate::research::PageTrust::new();
        for item in &mut items {
            let (status, linkable) = self.cell_page_state(item, &mut trust);
            item["pageStatus"] = json!(status);
            item["pageLinkable"] = json!(linkable);
        }
        let mut titles: HashMap<String, Option<String>> = HashMap::new();
        {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
            for item in &mut items {
                let status = cell_status(item);
                item["status"] = json!(status);
                item["statusLabel"] = json!(status_label(status));
                item["reviewed"] = json!(reviewed(item));
                item["protected"] = json!(protection(item));
                let paper_id = text(item, "paperId").to_string();
                let title = titles.entry(paper_id.clone()).or_insert_with(|| db.query_row("SELECT title FROM papers WHERE id=?1", [&paper_id], |r| r.get::<_, String>(0)).ok());
                if let Some(title) = title {
                    item["paperTitle"] = json!(title);
                }
            }
        }
        Ok(json!({"items":items,"statuses":STATUSES.iter().map(|(id,label)|json!({"id":id,"label":label})).collect::<Vec<_>>()}))
    }
    /// Writes a machine-made cell for its paper and field. A cell a person reviewed, edited
    /// or entered blocks the write and is returned instead; otherwise the unreviewed cell of
    /// the same method is replaced in place, or a new cell is created.
    pub(crate) fn machine_cell_save(&self, mut cell: Value) -> CoreResult<(Value, &'static str)> {
        let paper_id = text(&cell, "paperId").to_string();
        let field = text(&cell, "field").to_string();
        let method = text(&cell, "method").to_string();
        let existing: Vec<Value> = self.evidence_cells(&paper_id)?.into_iter().filter(|c| text(c, "field") == field).collect();
        if let Some(kept) = existing.iter().find(|c| protection(c).is_some()) {
            return Ok((kept.clone(), "skipped"));
        }
        let previous = existing.iter().find(|c| text(c, "method") == method);
        cell["id"] = json!(previous.map(|p| text(p, "id").to_string()).unwrap_or_else(|| id("evidence")));
        cell["createdAt"] = previous.and_then(|p| p.get("createdAt")).cloned().unwrap_or_else(|| json!(now()));
        cell["updatedAt"] = json!(now());
        let status = cell_status(&cell);
        cell["status"] = json!(status);
        // Older views and exports read `verification`; "not found" keeps its original spelling.
        cell["verification"] = json!(if status == "not-found" { "not-found-in-index" } else { "pending" });
        self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?.execute("INSERT INTO evidence(id,paper_id,field,data) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET paper_id=excluded.paper_id,field=excluded.field,data=excluded.data", params![text(&cell, "id"), paper_id, field, cell.to_string()]).map_err(|e| err("证据保存", e))?;
        Ok((cell, if previous.is_some() { "replaced" } else { "created" }))
    }
    /// Keyword excerpts: the best-matching passage per paper and field, as a candidate.
    pub(crate) fn evidence_extract(&self, args: &Value) -> CoreResult<Value> {
        let paper_ids = args["paperIds"].as_array().ok_or("请选择论文")?;
        let fields = args["fields"].as_array().ok_or("请选择提取字段")?;
        if fields.iter().any(|f| f.as_str().unwrap_or_else(|| text(f, "name")).trim().is_empty()) {
            return Err("证据模板字段不能为空".into());
        }
        let mut items = Vec::new();
        let mut failures = Vec::new();
        let mut skipped = Vec::new();
        for p in paper_ids {
            let paper_id = p.as_str().unwrap_or("");
            let attachment_key = args["attachmentKeys"][paper_id].as_str().unwrap_or("");
            let indexed_key = match self.mineru_index(&json!({"paperId":paper_id,"attachmentKey":attachment_key})) {
                Ok(done) => text(&done, "attachmentKey").to_string(),
                Err(e) => {
                    failures.push(json!({"paperId":paper_id,"error":e}));
                    attachment_key.to_string()
                }
            };
            let existing = self.evidence_cells(paper_id)?;
            for f in fields {
                let field = f.as_str().unwrap_or_else(|| text(f, "name")).trim();
                // Reopening or rerunning a template must retain the user's reviewed cell.
                if let Some(cell) = existing.iter().find(|c| text(c, "field") == field && protection(c).is_some()) {
                    skipped.push(json!({"paperId":paper_id,"field":field,"cellId":cell["id"],"reason":protection(cell)}));
                    items.push(cell.clone());
                    continue;
                }
                let terms = field_terms(field, text(f, "query"), text(f, "description"));
                let query = terms.join(" ");
                let scope = if indexed_key.is_empty() { json!({"query":query,"terms":terms,"paperIds":[paper_id],"limit":1}) } else { json!({"query":query,"terms":terms,"attachments":[{"paperId":paper_id,"attachmentKey":indexed_key}],"limit":1}) };
                let found = self.evidence_search(&scope)?;
                let chunk = found["items"].as_array().and_then(|v| v.first());
                let item = if let Some(c) = chunk {
                    json!({"paperId":paper_id,"attachmentKey":c["attachmentKey"],"field":field,"value":"待核验摘录","quote":text(c,"quote"),"page":c["page"],"parserPage":c["parserPage"],"pageStatus":c["pageStatus"],"pageLinkable":c["pageLinkable"],"passageId":c["id"],"source":text(c,"source"),"section":text(c,"section"),"parserVersion":text(c,"parserVersion"),"status":"extracted","method":"keyword-excerpt","searchedAs":query})
                } else {
                    json!({"paperId":paper_id,"field":field,"value":"未检出，待人工核验","quote":"","page":null,"source":"fts5","status":"not-found","method":"keyword-excerpt","searchedAs":query,"reason":"在已建立索引的原文中没有词面命中；不代表论文没有报告"})
                };
                items.push(self.machine_cell_save(item)?.0);
            }
        }
        Ok(
            json!({"items":items,"failures":failures,"skipped":skipped,"method":"关键词证据候选；需要人工审查，不是AI字段推断"}),
        )
    }
    pub(crate) fn evidence_export(&self, args: &Value) -> CoreResult<Value> {
        let result = self.evidence_list(args)?;
        let items = result["items"].as_array().ok_or("证据格式无效")?;
        let format = text(args, "format");
        let (ext, content) = match format {
            "csv" => {
                // The first seven columns are the ones earlier versions wrote.
                let mut s = "paperId,field,value,quote,page,source,verification,status,paperTitle,attachmentKey,section,pageStatus,method,model\r\n".to_string();
                for i in items {
                    s.push_str(
                        &[
                            text(i, "paperId"),
                            text(i, "field"),
                            text(i, "value"),
                            text(i, "quote"),
                            &i["page"].to_string(),
                            text(i, "source"),
                            text(i, "verification"),
                            text(i, "statusLabel"),
                            text(i, "paperTitle"),
                            text(i, "attachmentKey"),
                            text(i, "section"),
                            text(i, "pageStatus"),
                            text(i, "method"),
                            text(i, "model"),
                        ]
                        .iter()
                        .map(|v| csv_cell(v))
                        .collect::<Vec<_>>()
                        .join(","),
                    );
                    s.push_str("\r\n");
                }
                ("csv", format!("\u{feff}{s}"))
            }
            "markdown" => {
                let mut s="| 论文 | 字段 | 值 | 原文证据 | 页码 | 来源 | 状态 |\n|---|---|---|---|---|---|---|\n".to_string();
                for i in items {
                    let paper = if text(i, "paperTitle").is_empty() { text(i, "paperId") } else { text(i, "paperTitle") };
                    // A page that was not checked against the PDF is labelled as such.
                    let page = match (i["page"].as_u64(), i["pageLinkable"] == true) {
                        (Some(page), true) => page.to_string(),
                        (Some(page), false) => format!("{page}（未核验）"),
                        (None, _) => "未知".to_string(),
                    };
                    s.push_str(&format!(
                        "| {} | {} | {} | {} | {} | {} | {} |\n",
                        md_cell(paper),
                        md_cell(text(i, "field")),
                        md_cell(text(i, "value")),
                        md_cell(text(i, "quote")),
                        page,
                        md_cell(text(i, "source")),
                        text(i, "statusLabel")
                    ));
                }
                ("md", s)
            }
            "json" | "" => (
                "json",
                serde_json::to_string_pretty(&result).map_err(|e| err("导出JSON", e))?,
            ),
            _ => return Err("当前证据导出支持CSV、Markdown、JSON".into()),
        };
        let path = self
            .output_directory("general")?
            .join(format!("{}.{}", id("evidence"), ext));
        fs::write(&path, content).map_err(|e| err("证据导出", e))?;
        Ok(json!({"path":path,"count":items.len()}))
    }
}

fn md_cell(v: &str) -> String {
    v.replace('|', "\\|").replace(['\n', '\r'], " ")
}
fn field_keywords(field: &str) -> &str {
    match field {
        "先验分布" => "prior priors",
        "似然函数" => "likelihood",
        "推断方法" => "inference posterior MCMC",
        "模型参数" => "parameter parameters",
        "误差指标" => "error RMSE MAE",
        "不确定性传播" => "uncertainty propagation",
        "研究对象" => "specimen material composite",
        "适用范围" => "scope applicability",
        "作者指出的局限" | "局限性" | "作者局限" => "limitation limitations",
        "实验数据" => "experiment experimental measurements",
        _ => field,
    }
}
fn csv_cell(v: &str) -> String {
    let value = if v.starts_with(['=', '+', '-', '@']) {
        format!("'{v}")
    } else {
        v.to_string()
    };
    format!("\"{}\"", value.replace('"', "\"\""))
}
