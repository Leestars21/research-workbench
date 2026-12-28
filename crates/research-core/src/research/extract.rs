//! AI field extraction into the evidence matrix.
//!
//! Core prepares, per paper, the passages a model may read for each field, and afterwards
//! checks and stores what the model returned. The model call itself is made by the UI.
//! A value is only stored as extracted when the passage the model quotes is literally among
//! the passages it was given and the numbers of the value occur in it; otherwise the cell
//! says that the source is insufficient. Cells a person reviewed, edited or entered are
//! never sent to the model and never overwritten.

use super::{find_span, folded};
use crate::{
    evidence::{cell_status, field_terms, protection, reviewed, status_label, KEYWORD_PLACEHOLDERS},
    err, id, now, text, Core, CoreResult,
};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const MAX_PAPERS: usize = 60;
const MAX_FIELDS: usize = 30;
/// Letters and digits a quote needs before it can identify a passage.
const QUOTE_MIN: usize = 10;
const DEFAULT_FIELDS: [(&str, &str); 6] = [
    ("研究对象", "研究的材料、结构或系统，及其规模与工况"),
    ("先验分布", "贝叶斯推断中参数的先验分布及其依据"),
    ("似然函数", "似然函数或测量误差模型的形式"),
    ("推断方法", "后验推断或参数估计所用的算法"),
    ("不确定性传播", "不确定性如何传播到预测量"),
    ("作者局限", "作者自己指出的局限与适用范围"),
];
fn default_fields() -> Value { json!(DEFAULT_FIELDS.iter().map(|(name,description)|json!({"name":name,"description":description,"query":""})).collect::<Vec<_>>()) }

fn normalize_fields(value: &Value) -> CoreResult<Vec<Value>> {
    let list = value.as_array().ok_or("证据字段需要数组")?;
    if list.is_empty() || list.len() > MAX_FIELDS {
        return Err(format!("证据字段需要1至{MAX_FIELDS}个"));
    }
    let mut out: Vec<Value> = Vec::new();
    for field in list {
        let name = field.as_str().unwrap_or_else(|| text(field, "name")).trim();
        if name.is_empty() {
            return Err("证据模板字段不能为空".into());
        }
        if name.chars().count() > 60 || text(field, "description").chars().count() > 400 || text(field, "query").chars().count() > 200 {
            return Err("字段名最多60字，说明最多400字，检索词最多200字".into());
        }
        if out.iter().any(|f| text(f, "name") == name) {
            return Err(format!("字段“{name}”重复"));
        }
        out.push(json!({"name":name,"description":text(field,"description").trim(),"query":text(field,"query").trim()}));
    }
    Ok(out)
}
/// Runs of digits in a value, decimal and thousands separators removed. Single digits are
/// left out: "three specimens" written as "3" is not a mismatch.
fn numbers(value: &str) -> Vec<String> {
    let chars: Vec<char> = value.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut digits = String::new();
        while i < chars.len() && (chars[i].is_ascii_digit() || (matches!(chars[i], '.' | ',') && chars.get(i + 1).is_some_and(char::is_ascii_digit))) {
            if chars[i].is_ascii_digit() {
                digits.push(chars[i]);
            }
            i += 1;
        }
        if digits.len() >= 2 {
            out.push(digits);
        }
    }
    out
}
/// A verified source link contributes location metadata, not experimental numbers.
/// Keep unfamiliar links in the text so they cannot hide an unsupported value.
fn value_without_verified_source_links(value: &str, base: &Value, passage: &Value, refs: &[String]) -> String {
    let reference = text(passage, "reference");
    let paper = text(passage, "paperId");
    let attachment = text(passage, "attachmentKey");
    let Some(page) = passage["page"].as_u64().filter(|page| *page > 0) else { return value.to_string(); };
    if passage["pageLinkable"] != true || paper.is_empty() || paper != text(base, "paperId") || attachment.is_empty() || reference.is_empty() || !refs.iter().any(|r| r == reference) {
        return value.to_string();
    }
    let mut canonical = url::Url::parse("rwb://paper/").expect("constant paper URL");
    canonical.path_segments_mut().expect("paper URL path").clear().push(paper).push("page").push(&page.to_string());
    canonical.query_pairs_mut().append_pair("att", attachment);
    let page_label = regex::Regex::new(&format!(r"^{}\s*[：:]\s*第\s*{}\s*页$", regex::escape(reference), page)).expect("escaped source label");
    let links = regex::Regex::new(r"\[([^\]\r\n]+)\]\((rwb://[^()\s]+)\)").expect("constant source link pattern");
    links.replace_all(value, |captures: &regex::Captures<'_>| {
        if &captures[2] == canonical.as_str() && (&captures[1] == reference || page_label.is_match(&captures[1])) {
            " ".to_string()
        } else {
            captures[0].to_string()
        }
    }).into_owned()
}
/// The provided passage that literally contains the quote, preferring the cited ones, and
/// the quote in that passage's own wording. A quote joined with an ellipsis must have every
/// part in the same passage.
fn supporting<'a>(quote: &str, refs: &[String], items: &'a [Value]) -> Option<(&'a Value, String)> {
    let fragments: Vec<&str> = quote.split('…').flat_map(|part| part.split("...")).filter(|f| folded(f).0.chars().count() >= 4).collect();
    if fragments.iter().map(|f| folded(f).0.chars().count()).sum::<usize>() < QUOTE_MIN {
        return None;
    }
    let excerpt = |item: &'a Value| -> Option<(&'a Value, String)> {
        let body = text(item, "quote");
        let mut parts = Vec::new();
        for fragment in &fragments {
            let (from, to) = find_span(body, fragment)?;
            parts.push(&body[from..to]);
        }
        Some((item, parts.join(" … ")))
    };
    items.iter().filter(|item| refs.iter().any(|r| r == text(item, "reference"))).find_map(excerpt).or_else(|| items.iter().find_map(excerpt))
}
fn with(mut base: Value, extra: Value) -> Value {
    for (key, value) in extra.as_object().into_iter().flatten() {
        base[key] = value.clone();
    }
    base
}
fn located(passage: &Value, quote: &str) -> Value {
    let source = match text(passage, "source") {
        "" if text(passage, "pageStatus") == "metadata-abstract" => "Zotero 摘要",
        other => other,
    };
    json!({
        "quote":quote.chars().take(1500).collect::<String>(),"page":passage["page"],"parserPage":passage["parserPage"],
        "pageStatus":passage["pageStatus"],"pageLinkable":passage["pageLinkable"] == true,"section":passage["section"],
        "source":source,"parserVersion":passage["parserVersion"],"passageId":passage["id"],"reference":passage["reference"],
        "quoteSource":passage["quoteSource"],"attachmentKey":passage["attachmentKey"]
    })
}
/// Turns one field result of the model into a cell, after checking it against the passages
/// the model was given. `abstract_only` marks a paper whose full text was not available.
fn grounded(base: Value, result: &Value, items: &[Value], abstract_only: bool) -> Value {
    let status = text(result, "status").trim().to_lowercase().replace(['-', ' '], "_");
    let value: String = text(result, "value").trim().chars().take(2000).collect();
    let quote = text(result, "quote").trim();
    let refs: Vec<String> = result["refs"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|r| r.trim().trim_matches(['[', ']']).to_string()).collect();
    let no_full_text = "这篇文献只有摘要可用，没有取得全文";
    let cell = match status.as_str() {
        "found" | "reported" | "extracted" if value.is_empty() => with(base, json!({"status":"not-found","value":"","quote":"","reason":"模型没有给出值；只检查了检索到的片段，不代表论文没有报告"})),
        "found" | "reported" | "extracted" => match supporting(quote, &refs, items) {
            None => with(base, json!({"status":"insufficient-source","value":"","quote":"","modelValue":value,"modelQuote":quote.chars().take(600).collect::<String>(),"reason":"模型给出的摘录不在提供的原文片段中，无法核对；模型的值未采用"})),
            Some((passage, excerpt)) => {
                let (source_text, _) = folded(text(passage, "quote"));
                let value_for_numbers = value_without_verified_source_links(&value, &base, passage, &refs);
                match numbers(&value_for_numbers).into_iter().find(|n| !source_text.contains(n.as_str())) {
                    Some(missing) => with(with(base, located(passage, &excerpt)), json!({"status":"insufficient-source","value":"","modelValue":value,"reason":format!("值中的数字 {missing} 没有出现在所引原文片段中；模型的值未采用")})),
                    None => with(with(base, located(passage, &excerpt)), json!({"status":"extracted","value":value,"machineValue":value,"modelValue":value,"reason":if abstract_only{json!("仅依据摘要，不代表全文内容")}else{Value::Null}})),
                }
            }
        },
        "not_reported" => match supporting(quote, &refs, items) {
            Some((passage, excerpt)) => with(with(base, located(passage, &excerpt)), json!({"status":"not-reported","value":if value.is_empty(){"原文明确说明未报告".to_string()}else{value},"reason":"依据所引原文的明确说明；需人工核对"})),
            None => with(base, json!({"status":"not-found","value":"","quote":"","reason":"模型判断原文未报告，但没有给出可核对的原文依据；按“未检索到”处理"})),
        },
        "not_found" | "missing" | "" => with(base, json!({"status":"not-found","value":"","quote":"","reason":"在提供的原文片段中没有找到；只检查了检索到的片段，不代表论文没有报告"})),
        _ => with(base, json!({"status":"parse-failed","value":"","quote":"","reason":"模型给出了无法识别的状态"})),
    };
    // Without the full text nothing can be said about what the paper does not contain.
    if abstract_only && matches!(text(&cell, "status"), "not-found" | "not-reported") {
        return with(cell, json!({"status":"insufficient-source","value":"","reason":no_full_text}));
    }
    cell
}

impl Core {
    /// The field template of the matrix: the user's saved one, or the built-in default.
    pub(crate) fn evidence_fields_get(&self) -> CoreResult<Value> {
        let saved = self.get_setting("evidenceFields")?.filter(|v| v.as_array().is_some_and(|a| !a.is_empty()));
        let mut result=match saved {
            Some(fields) => json!({"fields":fields,"source":"saved"}),
            None => json!({"fields":default_fields(),"source":"default"}),
        };
        result["fingerprint"]=json!(crate::model_runs::fingerprint(&result["fields"]));Ok(result)
    }
    pub(crate) fn evidence_fields_set(&self, args: &Value) -> CoreResult<Value> {
        let fields = normalize_fields(&args["fields"])?;
        let mut db=self.db.lock().map_err(|_|"SQLite锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("矩阵字段保存事务",e))?;
        if let Some(expected)=args.get("expectedFingerprint") {
            let raw:Option<String>=tx.query_row("SELECT value FROM settings WHERE key='evidenceFields'",[],|row|row.get(0)).optional().map_err(|e|err("矩阵字段版本读取",e))?;
            let current=raw.map(|raw|serde_json::from_str::<Value>(&raw).map_err(|e|err("矩阵字段JSON",e))).transpose()?.filter(|value|value.as_array().is_some_and(|values|!values.is_empty())).unwrap_or_else(default_fields);
            if expected.as_str()!=Some(crate::model_runs::fingerprint(&current).as_str()) {return Err("矩阵字段已变化，请重新读取并审核；原字段未修改。".into());}
        }
        tx.execute("INSERT INTO settings(key,value,updated_at) VALUES('evidenceFields',?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",params![json!(fields).to_string(),now()]).map_err(|e|err("矩阵字段保存",e))?;
        tx.commit().map_err(|e|err("矩阵字段保存提交",e))?;drop(db);
        self.evidence_fields_get()
    }

    fn extraction_task(&self, run_id: &str, paper_id: &str) -> CoreResult<(Value, String)> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let (data, state): (String, String) = db.query_row("SELECT data,state FROM research_extraction_tasks WHERE run_id=?1 AND paper_id=?2", params![run_id, paper_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|_| "证据抽取：没有找到这篇文献的抽取任务".to_string())?;
        Ok((serde_json::from_str(&data).map_err(|e| err("抽取任务", e))?, state))
    }
    fn extraction_task_save(&self, run_id: &str, paper_id: &str, state: &str, task: &Value) -> CoreResult<()> {
        self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("INSERT INTO research_extraction_tasks(run_id,paper_id,state,data,updated_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(run_id,paper_id) DO UPDATE SET state=excluded.state,data=excluded.data,updated_at=excluded.updated_at", params![run_id, paper_id, state, task.to_string(), now()]).map_err(|e| err("抽取任务保存", e))?;
        Ok(())
    }
    /// Writes the same outcome for every field of a task without involving a model.
    fn settle_without_model(&self, task: &Value, status: &str, reason: &str) -> CoreResult<Vec<Value>> {
        let mut saved = Vec::new();
        for row in task["fields"].as_array().into_iter().flatten() {
            let cell = json!({"paperId":task["paperId"],"field":row["name"],"method":"ai-extraction","extractionRunId":task["runId"],"status":status,"value":"","quote":"","page":null,"source":"","sourceLevel":task["level"],"attachmentKey":task["attachmentKey"],"searchedAs":row["searchedAs"],"reason":reason,"extractedAt":now()});
            let (stored, outcome) = self.machine_cell_save(cell)?;
            saved.push(json!({"field":row["name"],"outcome":outcome,"status":cell_status(&stored),"statusLabel":status_label(cell_status(&stored)),"cellId":stored["id"],"reason":reason}));
        }
        Ok(saved)
    }

    /// `{papers, fields, perField?, maxCharacters?, rerun?}`: for every paper, the fields
    /// that may be extracted and the passages retrieved for them. `papers` holds paper ids
    /// or `{paperId, attachmentKey}`; `rerun` is `unreviewed` (default: redo cells nobody
    /// reviewed) or `missing` (only fields without an extraction).
    ///
    /// Each paper becomes a task: `ready` (call the model with `context`, then
    /// `evidence.ai.apply`), `skipped` (every field is protected), `no-source` (neither full
    /// text nor abstract; cells are marked "来源不足"), `no-match` (full text is indexed but
    /// no passage matched any field; cells are marked "未检索到") or `unavailable`.
    pub(crate) fn evidence_ai_prepare(&self, args: &Value) -> CoreResult<Value> {
        let fields = normalize_fields(&args["fields"])?;
        let mut targets: Vec<(String, String)> = Vec::new();
        for entry in args["papers"].as_array().ok_or("请选择要抽取的文献")? {
            let (paper, key) = match entry.as_str() {
                Some(paper) => (paper.to_string(), String::new()),
                None => (text(entry, "paperId").to_string(), text(entry, "attachmentKey").to_string()),
            };
            if paper.is_empty() {
                return Err("论文ID不能为空".into());
            }
            if !targets.iter().any(|(known, _)| *known == paper) {
                targets.push((paper, key));
            }
        }
        if targets.is_empty() || targets.len() > MAX_PAPERS {
            return Err(format!("一次抽取需要1至{MAX_PAPERS}篇文献，请分批进行"));
        }
        let per_field = args["perField"].as_u64().unwrap_or(3).clamp(1, 6) as usize;
        let budget = args["maxCharacters"].as_u64().unwrap_or(16_000).clamp(4_000, 60_000) as usize;
        let missing_only = text(args, "rerun") == "missing";
        let run_id = id("extraction");
        let mut tasks = Vec::new();
        let mut counts = json!({"ready":0,"skipped":0,"noSource":0,"noMatch":0,"unavailable":0,"protectedCells":0});
        let bump = |counts: &mut Value, key: &str, by: u64| counts[key] = json!(counts[key].as_u64().unwrap_or(0) + by);
        for (requested, requested_key) in targets {
            let paper = match self.paper(&requested) {
                Ok(paper) => paper,
                Err(error) => {
                    bump(&mut counts, "unavailable", 1);
                    tasks.push(json!({"paperId":requested,"state":"unavailable","reason":error,"fields":[],"skipped":[]}));
                    continue;
                }
            };
            let paper_id = text(&paper, "id").to_string();
            let cells = self.evidence_cells(&paper_id)?;
            let mut todo: Vec<&Value> = Vec::new();
            let mut skipped = Vec::new();
            for field in &fields {
                let name = text(field, "name");
                let same: Vec<&Value> = cells.iter().filter(|c| text(c, "field") == name).collect();
                if let Some(cell) = same.iter().find(|c| protection(c).is_some()) {
                    bump(&mut counts, "protectedCells", 1);
                    skipped.push(json!({"field":name,"cellId":cell["id"],"reason":protection(cell),"status":cell_status(cell),"reviewed":reviewed(cell)}));
                } else if missing_only && same.iter().any(|c| text(c, "method") == "ai-extraction") {
                    skipped.push(json!({"field":name,"reason":"已有抽取结果（本次只补缺）"}));
                } else {
                    todo.push(field);
                }
            }
            let mut task = json!({"runId":run_id,"paperId":paper_id,"title":paper["title"],"skipped":skipped,"generationRequest":args["generationRequest"],"createdAt":now()});
            if todo.is_empty() {
                bump(&mut counts, "skipped", 1);
                task["state"] = json!("skipped");
                task["fields"] = json!([]);
                task["reason"] = json!("所有字段都已有人工核验、修改或录入的内容，未重新抽取");
                self.extraction_task_save(&run_id, &paper_id, "skipped", &task)?;
                tasks.push(task);
                continue;
            }
            // One look at the paper decides what can be read: which attachment, at which level.
            let searches: Vec<(String, Vec<String>)> = todo.iter().map(|field| (text(field, "name").to_string(), field_terms(text(field, "name"), text(field, "query"), text(field, "description")))).collect();
            let scope_item = if requested_key.is_empty() { json!(paper_id) } else { json!({"paperId":paper_id,"attachmentKey":requested_key}) };
            let probe = match self.context_build(&json!({"question":searches.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(" "),"terms":searches[0].1,"scope":{"kind":"papers","items":[scope_item]},"perPaper":1,"maxCharacters":4000})) {
                Ok(probe) => probe,
                Err(error) => {
                    bump(&mut counts, "unavailable", 1);
                    task["state"] = json!("unavailable");
                    task["reason"] = json!(error);
                    task["fields"] = json!([]);
                    self.extraction_task_save(&run_id, &paper_id, "unavailable", &task)?;
                    tasks.push(task);
                    continue;
                }
            };
            let source = probe["sources"][0].clone();
            let level = text(&source, "level").to_string();
            let attachment_key = text(&source, "attachmentKey").to_string();
            task["attachmentKey"] = source["attachmentKey"].clone();
            task["attachmentLabel"] = source["attachmentLabel"].clone();
            task["level"] = json!(level);
            task["reason"] = source["reason"].clone();
            // ---- passages per field
            let mut found: Vec<Vec<Value>> = Vec::new();
            for (_, terms) in &searches {
                let passages = if level.starts_with("fulltext") {
                    let parser = if level == "fulltext-mineru" { "mineru" } else { "pdf-text" };
                    let hits = self.evidence_search(&json!({"query":terms.join(" "),"terms":terms,"attachments":[{"paperId":paper_id,"attachmentKey":attachment_key}],"parser":parser,"limit":per_field * 2}))?;
                    let mut unique = HashSet::new();
                    hits["items"].as_array().into_iter().flatten().filter(|p| unique.insert(folded(text(p, "quote")).0.chars().take(160).collect::<String>())).take(per_field).cloned().collect()
                } else if level == "metadata-abstract" {
                    // The abstract is all there is; every field reads the same passage.
                    probe["items"].as_array().into_iter().flatten().filter(|i| i["level"] == "metadata-abstract").take(1).cloned().collect()
                } else {
                    Vec::new()
                };
                found.push(passages);
            }
            // One passage per field in turn, so every field has its best match before any has two.
            let mut items: Vec<Value> = Vec::new();
            let mut references: HashMap<String, String> = HashMap::new();
            let mut candidates: Vec<Vec<Value>> = vec![Vec::new(); searches.len()];
            let mut used = 0usize;
            let mut omitted = 0usize;
            for rank in 0..per_field {
                for (index, passages) in found.iter().enumerate() {
                    let Some(passage) = passages.get(rank) else { continue };
                    let key = if passage["id"].is_string() { text(passage, "id").to_string() } else { format!("{}:{}", text(passage, "pageStatus"), text(passage, "quote").chars().take(60).collect::<String>()) };
                    let reference = match references.get(&key) {
                        Some(reference) => reference.clone(),
                        None => {
                            let cost = text(passage, "quote").chars().count() + 200;
                            if used + cost > budget {
                                omitted += 1;
                                continue;
                            }
                            used += cost;
                            let reference = format!("E{}", items.len() + 1);
                            let mut item = passage.clone();
                            item["reference"] = json!(reference);
                            item["paperTitle"] = paper["title"].clone();
                            item["level"] = json!(level);
                            items.push(item);
                            references.insert(key, reference.clone());
                            reference
                        }
                    };
                    candidates[index].push(json!(reference));
                }
            }
            task["fields"] = json!(todo
                .iter()
                .enumerate()
                .map(|(index, field)| json!({"name":field["name"],"description":field["description"],"candidates":candidates[index],"retrieval":if found[index].is_empty(){"no-match"}else if level=="metadata-abstract"{"metadata-abstract"}else{"lexical-bm25"},"searchedAs":searches[index].1}))
                .collect::<Vec<_>>());
            task["omittedPassages"] = json!(omitted);
            task["characters"] = json!(used);
            if !level.starts_with("fulltext") && level != "metadata-abstract" {
                // Nothing to read: say so in the matrix instead of asking a model to guess.
                let reason = match (level.as_str(), text(&source, "reason")) {
                    ("excluded", _) => "此附件已被排除在上下文之外".to_string(),
                    (_, "") => "没有可用的全文或摘要".to_string(),
                    (_, reason) => reason.to_string(),
                };
                bump(&mut counts, "noSource", 1);
                task["state"] = json!("no-source");
                task["outcomes"] = json!(self.settle_without_model(&task, "insufficient-source", &reason)?);
                self.extraction_task_save(&run_id, &paper_id, "no-source", &task)?;
                tasks.push(task);
                continue;
            }
            if items.is_empty() {
                bump(&mut counts, "noMatch", 1);
                task["state"] = json!("no-match");
                task["outcomes"] = json!(self.settle_without_model(&task, "not-found", "已索引的全文中没有与字段检索词匹配的段落；可以为字段补充英文检索词后重试。不代表论文没有报告")?);
                self.extraction_task_save(&run_id, &paper_id, "no-match", &task)?;
                tasks.push(task);
                continue;
            }
            bump(&mut counts, "ready", 1);
            task["state"] = json!("ready");
            task["context"] = json!({
                "items":items,"sources":[source],
                "partialCoverage":level == "metadata-abstract" || omitted > 0,
                "coverage":{"sources":1,"fullText":u8::from(level.starts_with("fulltext")),"abstractOnly":u8::from(level == "metadata-abstract"),"passages":items.len(),"omittedPassages":omitted},
                "notice":"只依据 items 中的原文填写字段。level 为 metadata-abstract 的条目只是摘要。没有出现在 items 中的内容不能解释为论文没有报告。"
            });
            self.extraction_task_save(&run_id, &paper_id, "ready", &task)?;
            tasks.push(task);
        }
        let run = json!({"id":run_id,"fields":fields,"papers":tasks.len(),"counts":counts,"perField":per_field,"maxCharacters":budget,"generationRequest":args["generationRequest"],"rerun":if missing_only{"missing"}else{"unreviewed"},"createdAt":now()});
        self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("INSERT INTO research_extraction_runs(id,data,created_at,updated_at) VALUES(?1,?2,?3,?3)", params![run_id, run.to_string(), now()]).map_err(|e| err("抽取记录", e))?;
        Ok(json!({"runId":run_id,"fields":fields,"tasks":tasks,"counts":counts,"notice":"state 为 ready 的文献需要调用模型；skipped 的字段已有人工核验、修改或录入的内容，不会被覆盖；no-source 的文献没有可读的全文或摘要，已标为“来源不足”；no-match 的文献在全文中没有匹配的段落，已标为“未检索到”。"}))
    }

    /// `{runId, paperId, results? | parseError? | failure?, model?, route?, truncated?}`:
    /// stores what the model returned for one paper. `results` is
    /// `[{field, status, value, quote, refs}]` with `status` one of `found`, `not_reported`,
    /// `not_found`. `parseError` marks the cells as unparsable; `failure` records that the
    /// model call failed and writes no cell.
    pub(crate) fn evidence_ai_apply(&self, args: &Value) -> CoreResult<Value> {
        let run_id = text(args, "runId");
        let paper_id = text(args, "paperId");
        let (mut task, state) = self.extraction_task(run_id, paper_id)?;
        match state.as_str() {
            "ready" | "failed" => {}
            "applied" if args["force"] == true => {}
            "applied" => return Err("证据抽取：这篇文献的结果已经保存".into()),
            _ => return Err("证据抽取：这篇文献没有需要模型处理的字段".into()),
        }
        if let Some(model_id) = args.get("modelRunId").filter(|id| !id.is_null()) {
            if !crate::reading::valid_id(model_id.as_str().unwrap_or("")) { return Err("证据抽取：原模型任务标识无效".into()); }
            task["modelRunId"] = model_id.clone();
        }
        if let Some(failure) = args.get("failure").filter(|f| f.is_object()) {
            task["state"] = json!("failed");
            task["failure"] = json!({"category":text(failure,"category"),"message":text(failure,"message").chars().take(500).collect::<String>(),"at":now()});
            self.extraction_task_save(run_id, paper_id, "failed", &task)?;
            return Ok(json!({"runId":run_id,"paperId":paper_id,"state":"failed","outcomes":[],"note":"模型调用失败，没有写入任何单元格；已有内容保持不变。"}));
        }
        let level = text(&task, "level").to_string();
        let abstract_only = level == "metadata-abstract";
        let items: Vec<Value> = task["context"]["items"].as_array().cloned().unwrap_or_default();
        let parse_error: String = text(args, "parseError").chars().take(200).collect();
        let results = args["results"].as_array();
        let truncated = args["truncated"] == true;
        let mut outcomes = Vec::new();
        let mut counts: HashMap<&'static str, u64> = HashMap::new();
        for row in task["fields"].as_array().cloned().unwrap_or_default() {
            let name = text(&row, "name");
            let mut base = json!({"paperId":paper_id,"field":name,"method":"ai-extraction","extractionRunId":run_id,"model":text(args,"model"),"route":text(args,"route"),"sourceLevel":level,"attachmentKey":task["attachmentKey"],"retrieval":row["retrieval"],"searchedAs":row["searchedAs"],"page":null,"source":"","extractedAt":now()});
            if let Some(model_id) = task.get("modelRunId") { base["modelRunId"] = model_id.clone(); }
            let unparsed = |reason: String| with(base.clone(), json!({"status":"parse-failed","value":"","quote":"","reason":reason}));
            let cell = match (results, parse_error.is_empty()) {
                (_, false) => unparsed(format!("模型输出无法解析为字段结果：{parse_error}")),
                (None, true) => unparsed("没有收到模型的字段结果".into()),
                (Some(results), true) => match results.iter().find(|r| text(r, "field").trim() == name).or_else(|| results.iter().find(|r| text(r, "field").trim().eq_ignore_ascii_case(name))) {
                    Some(result) => grounded(base.clone(), result, &items, abstract_only),
                    None if truncated => unparsed("模型输出在达到长度上限时中断，没有包含这个字段".into()),
                    None => unparsed("模型输出中没有这个字段".into()),
                },
            };
            let (stored, outcome) = self.machine_cell_save(cell)?;
            let status = cell_status(&stored);
            if outcome != "skipped" {
                *counts.entry(status).or_default() += 1;
            }
            outcomes.push(json!({"field":name,"outcome":outcome,"status":status,"statusLabel":status_label(status),"cellId":stored["id"],"reason":if outcome=="skipped"{json!(protection(&stored))}else{stored["reason"].clone()}}));
        }
        task["state"] = json!("applied");
        task["outcomes"] = json!(outcomes);
        task["model"] = json!(text(args, "model"));
        task["route"] = json!(text(args, "route"));
        task["truncated"] = json!(truncated);
        task["generation"] = crate::reading::generation_audit(&Value::Null,&args["generation"]);
        task["appliedAt"] = json!(now());
        if !parse_error.is_empty() {
            task["parseError"] = json!(parse_error);
            task["rawOutput"] = json!(text(args, "rawOutput").chars().take(2000).collect::<String>());
        }
        self.extraction_task_save(run_id, paper_id, "applied", &task)?;
        Ok(json!({"runId":run_id,"paperId":paper_id,"state":"applied","outcomes":outcomes,"counts":counts,"sourceLevel":level}))
    }

    /// `{runId?}`: one extraction run and the state of each of its papers, or the most
    /// recent runs when no id is given. Passages are only repeated with `includeContext`.
    pub(crate) fn evidence_ai_status(&self, args: &Value) -> CoreResult<Value> {
        let run_id = text(args, "runId");
        if run_id.is_empty() {
            return self.json_records("SELECT data FROM research_extraction_runs WHERE ?1='' ORDER BY created_at DESC LIMIT 20", "");
        }
        let found = self.json_records("SELECT data FROM research_extraction_runs WHERE id=?1", run_id)?;
        let mut run = found["items"].as_array().and_then(|i| i.first()).cloned().ok_or("证据抽取：没有找到这次抽取")?;
        let tasks = self.json_records("SELECT data FROM research_extraction_tasks WHERE run_id=?1 ORDER BY rowid", run_id)?;
        run["tasks"] = json!(tasks["items"].as_array().into_iter().flatten().map(|task| {
            let mut brief = task.clone();
            if args["includeContext"] != true {
                if let Some(object) = brief.as_object_mut() {
                    object.remove("context");
                }
            }
            brief
        }).collect::<Vec<_>>());
        Ok(run)
    }

    /// `{id, action, confirmed:true, note?}`: a person's decision about one cell.
    /// `verify` confirms value and passage; `not-reported` confirms that the paper does not
    /// report the field (a note saying how that was checked is required); `reopen` returns
    /// the cell to the unreviewed state.
    pub(crate) fn evidence_review(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("证据核验需要对照原文后明确确认 confirmed:true".into());
        }
        let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
        let stored: String = db.query_row("SELECT data FROM evidence WHERE id=?1", [text(args, "id")], |r| r.get(0)).map_err(|_| "证据核验：没有找到这条证据".to_string())?;
        let mut cell: Value = serde_json::from_str(&stored).map_err(|e| err("证据JSON", e))?;
        let note: String = text(args, "note").trim().chars().take(1000).collect();
        let placeholder = KEYWORD_PLACEHOLDERS.contains(&text(&cell, "value").trim());
        match text(args, "action") {
            "verify" => {
                if text(&cell, "quote").trim().is_empty() {
                    return Err("已核验的证据需要原文摘录".into());
                }
                if placeholder {
                    return Err("核验前请先把值改为从原文读到的内容".into());
                }
                cell["verification"] = json!("verified");
                cell["status"] = json!("verified");
            }
            "not-reported" => {
                if note.chars().count() < 4 {
                    return Err("确认“原文未报告”需要填写核对说明，例如通读了哪些章节".into());
                }
                cell["verification"] = json!("verified");
                cell["status"] = json!("not-reported");
                if placeholder {
                    cell["value"] = json!("原文未报告");
                }
            }
            "reopen" => {
                cell["verification"] = json!("pending");
                if text(&cell, "status") == "verified" {
                    cell["status"] = json!("extracted");
                }
            }
            _ => return Err("证据核验的操作只能是 verify、not-reported 或 reopen".into()),
        }
        cell["reviewAction"] = json!(text(args, "action"));
        cell["reviewNote"] = json!(note);
        cell["reviewedAt"] = json!(now());
        cell["updatedAt"] = json!(now());
        cell["status"] = json!(cell_status(&cell));
        db.execute("UPDATE evidence SET data=?1 WHERE id=?2", params![cell.to_string(), text(&cell, "id")]).map_err(|e| err("证据核验", e))?;
        Ok(cell)
    }

    pub(crate) fn evidence_delete(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("删除证据需要明确确认 confirmed:true".into());
        }
        let removed = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?.execute("DELETE FROM evidence WHERE id=?1", [text(args, "id")]).map_err(|e| err("证据删除", e))?;
        if removed == 0 {
            return Err("没有找到这条证据".into());
        }
        Ok(json!({"id":text(args,"id"),"deleted":true}))
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    fn passages() -> Vec<Value> {
        vec![
            json!({"reference":"E1","id":"c1","quote":"The prior of the fibre modulus is a Gaussian with mean 230 GPa and a coefficient of variation of 5.25 %.","page":4,"pageStatus":"pdf-text-verified","pageLinkable":true,"section":"2.1 Priors","source":"content_list.json","attachmentKey":"ATT1"}),
            json!({"reference":"E2","id":"c2","quote":"No experimental validation was performed in this work.","page":9,"pageStatus":"parser-page-unverified","pageLinkable":false,"section":"5 Conclusions","attachmentKey":"ATT1"}),
        ]
    }
    fn base() -> Value {
        json!({"paperId":"p","field":"先验分布","method":"ai-extraction"})
    }

    #[test]
    fn grounded_value_checks_numbers_without_a_verified_source_link() {
        let items = vec![json!({"reference":"E1","id":"c1","paperId":"p","quote":"The study considers a nominal baseline layup with 10.692 mm thickness.","page":17,"pageLinkable":true,"attachmentKey":"ATT1"})];
        let raw = "基准铺层厚度为 10.692 mm。[E1：第 17 页](rwb://paper/p/page/17?att=ATT1)";
        let result = json!({"status":"found","value":raw,"quote":items[0]["quote"],"refs":["E1"]});
        let cell = grounded(base(), &result, &items, false);
        assert_eq!(cell["status"], "extracted");
        assert_eq!(cell["value"], raw);
        assert_eq!(cell["machineValue"], raw);
        assert_eq!(cell["modelValue"], raw);
        assert_eq!(cell["page"], 17);
        assert_eq!(cell["attachmentKey"], "ATT1");

        let mut invented = result.clone();
        invented["value"] = json!(raw.replace("10.692", "99.99"));
        assert_eq!(grounded(base(), &invented, &items, false)["status"], "insufficient-source");
        for (from, to) in [("/p/", "/other/"), ("/17?", "/18?"), ("ATT1", "ATT2"), ("E1：", "E2："), ("E1：第 17 页", "E1：99.99 MPa") ] {
            let mut altered = result.clone();
            altered["value"] = json!(raw.replace(from, to));
            assert_eq!(grounded(base(), &altered, &items, false)["status"], "insufficient-source", "{from} -> {to}");
        }
        let mut unconfirmed = items.clone();
        unconfirmed[0]["pageLinkable"] = json!(false);
        assert_eq!(grounded(base(), &result, &unconfirmed, false)["status"], "insufficient-source");
        let mut no_refs = result.clone();
        no_refs["refs"] = json!([]);
        assert_eq!(grounded(base(), &no_refs, &items, false)["status"], "insufficient-source");
        for href in ["rwb://paper/p/page/17", "rwb://paper/p/page/17?att=ATT1&x=9999", "rwb://paper/p/page/17?att=ATT1&att=ATT1", "rwb://paper/p/page/17?att=ATT1#9999", "rwb://paper/p/page/17/9999?att=ATT1"] {
            let mut altered = result.clone();
            altered["value"] = json!(raw.replace("rwb://paper/p/page/17?att=ATT1", href));
            assert_eq!(grounded(base(), &altered, &items, false)["status"], "insufficient-source", "{href}");
        }
        let mut fallback = items.clone();
        fallback[0]["reference"] = json!("E2");
        let mut wrong_ref = result.clone();
        wrong_ref["value"] = json!(raw.replace("E1：", "E2："));
        assert_eq!(grounded(base(), &wrong_ref, &fallback, false)["status"], "insufficient-source");
        let mut extra_number = result.clone();
        extra_number["value"] = json!(format!("{raw} 99.99 MPa"));
        assert_eq!(grounded(base(), &extra_number, &items, false)["status"], "insufficient-source");
    }

    #[test]
    fn a_value_is_only_kept_when_its_quote_and_numbers_are_in_the_given_passages() {
        let items = passages();
        // The model tidied the spacing and case; the cell keeps the passage's own wording.
        let found = grounded(base(), &json!({"status":"found","value":"Gaussian, mean 230 GPa, CoV 5.25 %","quote":"A Gaussian with mean 230GPa and a coefficient of variation of 5.25%","refs":["E1"]}), &items, false);
        assert_eq!(found["status"], "extracted");
        assert_eq!(found["quote"], "a Gaussian with mean 230 GPa and a coefficient of variation of 5.25");
        assert_eq!(found["page"], 4);
        assert_eq!(found["pageLinkable"], true);
        assert_eq!(found["passageId"], "c1");
        assert_eq!(found["machineValue"], found["value"]);
        // The quote is found in another passage than the one cited: the real one is recorded.
        let wrong_ref = grounded(base(), &json!({"status":"found","value":"none","quote":"No experimental validation was performed","refs":["[E1]"]}), &items, false);
        assert_eq!(wrong_ref["reference"], "E2");
        assert_eq!(wrong_ref["pageLinkable"], false);
        // Parts joined by an ellipsis must come from one passage.
        let joined = grounded(base(), &json!({"status":"found","value":"Gaussian prior","quote":"The prior of the fibre modulus ... coefficient of variation","refs":["E1"]}), &items, false);
        assert_eq!(joined["quote"], "The prior of the fibre modulus … coefficient of variation");
        assert_eq!(grounded(base(), &json!({"status":"found","value":"x","quote":"The prior of the fibre modulus … No experimental validation","refs":["E1"]}), &items, false)["status"], "insufficient-source");
        // An invented quote, and a number that is not in the passage, are not accepted.
        let invented = grounded(base(), &json!({"status":"found","value":"Uniform prior","quote":"a uniform prior between 200 and 260 GPa was assumed","refs":["E1"]}), &items, false);
        assert_eq!(invented["status"], "insufficient-source");
        assert_eq!(invented["value"], "");
        assert_eq!(invented["modelValue"], "Uniform prior");
        let converted = grounded(base(), &json!({"status":"found","value":"mean 230000 MPa","quote":"a Gaussian with mean 230 GPa","refs":["E1"]}), &items, false);
        assert_eq!(converted["status"], "insufficient-source");
        assert!(text(&converted, "reason").contains("230000"));
        assert_eq!(converted["quote"], "a Gaussian with mean 230 GPa");
        assert_eq!(grounded(base(), &json!({"status":"found","value":"x","quote":"the","refs":["E1"]}), &items, false)["status"], "insufficient-source");
        // "Not reported" needs the paper's own words; without them it is only "not found".
        let stated = grounded(base(), &json!({"status":"not_reported","value":"","quote":"No experimental validation was performed in this work.","refs":["E2"]}), &items, false);
        assert_eq!(stated["status"], "not-reported");
        assert_eq!(stated["page"], 9);
        let claimed = grounded(base(), &json!({"status":"not_reported","value":"","quote":"","refs":[]}), &items, false);
        assert_eq!(claimed["status"], "not-found");
        assert_eq!(grounded(base(), &json!({"status":"not_found"}), &items, false)["status"], "not-found");
        assert_eq!(grounded(base(), &json!({"status":"maybe"}), &items, false)["status"], "parse-failed");
        // With only an abstract, absence cannot be concluded at all.
        assert_eq!(grounded(base(), &json!({"status":"not_found"}), &items, true)["status"], "insufficient-source");
        assert_eq!(grounded(base(), &json!({"status":"not_reported","quote":"No experimental validation was performed in this work."}), &items, true)["status"], "insufficient-source");
        let from_abstract = grounded(base(), &json!({"status":"found","value":"Gaussian","quote":"a Gaussian with mean 230 GPa","refs":["E1"]}), &items, true);
        assert_eq!(from_abstract["status"], "extracted");
        assert!(text(&from_abstract, "reason").contains("摘要"));
    }

    #[test]
    fn numbers_ignore_separators_and_single_digits() {
        assert_eq!(numbers("5.25 MPa, 1,200 cycles, 3 plies, 0.12"), vec!["525", "1200", "012"]);
        assert!(numbers("three specimens").is_empty());
    }
}
