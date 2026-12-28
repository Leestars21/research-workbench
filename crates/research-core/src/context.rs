//! Builds the literature context that is handed to an agent: which papers and attachments
//! are in scope, which passages were retrieved, and how complete that coverage is.
//!
//! Nothing here sends a whole document. Passages are retrieved per attachment, shared out
//! over a character budget, and every source reports the level it was read at so that an
//! abstract is never passed off as full text.

use crate::{attachments, err, fulltext::fold, text, zotero, Core, CoreResult};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const MAX_SOURCES: usize = 300;
/// Listings this recent are reused so a collection-wide question does not ask Zotero once
/// per paper. File availability is still checked on disk.
const LISTING_AGE: Duration = Duration::from_secs(30 * 60);
const ABSTRACT_CHARS: usize = 1600;
/// Aspects of a task that are each searched for, so that one aspect cannot crowd out the rest.
const MAX_FACETS: usize = 8;
/// A reader selection may span pages; each page is cited on its own.
const MAX_SELECTION_SEGMENTS: usize = 32;
/// Indexing on demand is bounded; larger scopes only use indexes that already exist.
const PREPARE_LIMIT: usize = 60;

fn section_matches(heading: &str, prefix: &str) -> bool {
    let number: String = heading.trim_start().chars().take_while(|character| character.is_ascii_digit() || *character == '.').collect();
    let number = number.trim_end_matches('.');
    number == prefix || number.starts_with(&format!("{prefix}."))
}

fn chapter_number(token: &str) -> Option<String> {
    let token: String = token.chars().filter(|character| !character.is_whitespace()).collect();
    if !token.is_empty() && token.split('.').all(|part| !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())) { return Some(token); }
    let digit = |value: &str| match value { "一"=>Some(1),"二"=>Some(2),"三"=>Some(3),"四"=>Some(4),"五"=>Some(5),"六"=>Some(6),"七"=>Some(7),"八"=>Some(8),"九"=>Some(9),"零"=>Some(0),_=>None };
    let value = if let Some((tens, ones)) = token.split_once('十') {
        Some(if tens.is_empty(){1}else{digit(tens)?} * 10 + if ones.is_empty(){0}else{digit(ones)?})
    } else { digit(&token) };
    value.filter(|value| *value>0).map(|value|value.to_string())
}

fn equation_scope(args: &Value, question: &str) -> CoreResult<Value> {
    let explicit = &args["equationScope"];
    let prefix = if let Some(prefix) = explicit["sectionPrefix"].as_str().filter(|prefix| !prefix.is_empty()) {
        if prefix.len()>32 || !prefix.split('.').all(|part|!part.is_empty() && part.chars().all(|character|character.is_ascii_digit())) { return Err("公式资料范围：sectionPrefix 应为原文章节编号，例如 3 或 3.2。".into()); }
        Some(prefix.to_string())
    } else {
        let chinese = question.match_indices('第').find_map(|(index,_)| {
            let rest = &question[index+'第'.len_utf8()..];
            let token: String = rest.chars().take_while(|character|character.is_whitespace() || character.is_ascii_digit() || *character=='.' || "一二三四五六七八九十零".contains(*character)).collect();
            let after = rest[token.len()..].trim_start();
            if after.starts_with('章') || after.starts_with('节') { chapter_number(&token) } else { None }
        });
        chinese.or_else(|| {
            let lower = question.to_lowercase();
            ["chapter ","section "].iter().find_map(|word| lower.find(word).and_then(|index| chapter_number(lower[index+word.len()..].split_whitespace().next().unwrap_or("").trim_end_matches(['.',',',':']))))
        })
    };
    let mut numbers = Vec::new();
    if let Some(requested) = explicit.get("numbers") {
        let requested = requested.as_array().ok_or("公式资料范围：numbers 必须是公式编号数组。")?;
        if requested.len()>64 || requested.iter().any(|number|number.as_u64().is_none_or(|number|number==0 || number>10_000)) { return Err("公式资料范围：请提供至多 64 个有效公式编号。".into()); }
        numbers = requested.clone();
    } else {
        for word in ["公式", "式", "equation", "Eq."] {
            for (index,_) in question.match_indices(word) {
                let rest = question[index+word.len()..].trim_start();
                if let Some(rest) = rest.strip_prefix('(').or_else(||rest.strip_prefix('（')) {
                    let value: String = rest.chars().take_while(char::is_ascii_digit).collect();
                    if let Ok(value) = value.parse::<u64>() { if value>0 && !numbers.contains(&json!(value)) { numbers.push(json!(value)); } }
                }
            }
        }
    }
    Ok(json!({"sectionPrefix":prefix,"numbers":numbers}))
}

/// Chinese research vocabulary and the English words full texts usually use for it. FTS5 is
/// lexical: without this a Chinese question finds nothing in an English paper.
const GLOSSARY: [(&str, &str); 63] = [
    ("公式", "equation formula equations"),
    ("方程", "equation equations"),
    ("符号", "notation symbol"),
    ("注意力", "attention query key value softmax"),
    ("训练目标", "training objective loss"),
    ("方法", "method methodology approach"),
    ("模型", "model"),
    ("理论", "theory theoretical"),
    ("实验", "experiment experimental test"),
    ("试验", "test experiment specimen"),
    ("数据集", "dataset"),
    ("数据", "data dataset"),
    ("结果", "results"),
    ("结论", "conclusion conclusions"),
    ("局限", "limitation limitations"),
    ("不足", "limitation drawback"),
    ("假设", "assumption assumptions"),
    ("验证", "validation verification"),
    ("对比", "comparison compared"),
    ("比较", "comparison compared"),
    ("差异", "difference"),
    ("一致", "agreement consistent"),
    ("争议", "contrast disagreement"),
    ("误差", "error RMSE MAE"),
    ("精度", "accuracy"),
    ("效率", "efficiency cost"),
    ("参数", "parameter parameters"),
    ("标定", "calibration"),
    ("校准", "calibration"),
    ("先验", "prior"),
    ("后验", "posterior"),
    ("似然", "likelihood"),
    ("贝叶斯", "Bayesian"),
    ("不确定性", "uncertainty"),
    ("量化", "quantification"),
    ("传播", "propagation"),
    ("概率", "probability probabilistic"),
    ("可靠性", "reliability"),
    ("灵敏度", "sensitivity"),
    ("敏感性", "sensitivity"),
    ("代理模型", "surrogate"),
    ("神经网络", "neural network"),
    ("机器学习", "machine learning"),
    ("深度学习", "deep learning"),
    ("优化", "optimization optimisation"),
    ("有限元", "finite element FEM"),
    ("仿真", "simulation"),
    ("数值", "numerical"),
    ("复合材料", "composite"),
    ("层合板", "laminate"),
    ("铺层", "layup stacking"),
    ("失效", "failure"),
    ("损伤", "damage"),
    ("强度", "strength"),
    ("刚度", "stiffness"),
    ("疲劳", "fatigue"),
    ("屈曲", "buckling"),
    ("材料", "material"),
    ("结构", "structure structural"),
    ("背景", "introduction background"),
    ("贡献", "contribution novelty"),
    ("创新", "novel novelty contribution"),
    ("未来", "future work"),
];
const STOPWORDS: [&str; 34] = [
    "the", "and", "for", "with", "that", "this", "from", "are", "was", "were", "what", "how",
    "which", "does", "did", "can", "into", "have", "has", "about", "their", "these", "those",
    "between", "using", "used", "paper", "papers", "study", "there", "they", "its", "not", "but",
];

/// Search terms for a question, and where each came from.
pub(crate) fn retrieval_terms(question: &str) -> (Vec<String>, Vec<Value>) {
    let mut terms: Vec<String> = Vec::new();
    let mut expanded = Vec::new();
    let push = |term: &str, terms: &mut Vec<String>| {
        let lower = term.to_lowercase();
        if !terms.iter().any(|t| t.to_lowercase() == lower) && terms.len() < 40 {
            terms.push(term.to_string());
        }
    };
    for word in question.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        let word = word.trim_matches('-');
        if word.len() >= 3 && !STOPWORDS.contains(&word.to_lowercase().as_str()) {
            push(word, &mut terms);
        }
    }
    for (chinese, english) in GLOSSARY {
        if question.contains(chinese) {
            expanded.push(json!({"term":chinese,"searchedAs":english}));
            for word in english.split_whitespace() {
                push(word, &mut terms);
            }
        }
    }
    (terms, expanded)
}

pub(crate) fn section_role(heading: &str) -> (&'static str, usize) {
    let h = heading.to_lowercase();
    // Some journals letter-space a heading ("a b s t r a c t").
    let h = if h.split_whitespace().count() > 3 && h.split_whitespace().all(|word| word.chars().count() == 1) { h.split_whitespace().collect::<String>() } else { h };
    let has = |words: &[&str]| words.iter().any(|w| h.contains(w));
    if has(&["reference", "bibliograph", "acknowledg", "declaration", "credit author", "data availability", "funding", "参考文献", "致谢"]) {
        ("back-matter", 0)
    } else if has(&["abstract", "摘要"]) {
        ("abstract", 3)
    } else if has(&["introduction", "background", "引言", "绪论"]) {
        ("introduction", 3)
    } else if has(&["method", "model", "framework", "approach", "formulation", "theory", "方法", "模型"]) {
        ("method", 3)
    } else if has(&["result", "experiment", "validation", "case study", "application", "discussion", "结果", "实验", "讨论"]) {
        ("results", 3)
    } else if has(&["conclusion", "summary", "limitation", "future", "结论", "总结"]) {
        ("conclusion", 3)
    } else if has(&["appendix", "supplement", "附录"]) {
        ("appendix", 1)
    } else {
        ("other", 2)
    }
}

struct Source {
    paper_id: String,
    title: String,
    doi: String,
    attachment_key: String,
    attachment_label: String,
    /// How the attachment was decided: "explicit" (named by the scope), "request" (chosen
    /// for this request), "preferred", "only-pdf" or "only-available-pdf".
    chosen_by: String,
    /// "fulltext-mineru", "fulltext-pdf-text", "metadata-abstract", "excluded" or "none"
    level: &'static str,
    reason: String,
    /// Stable code for `reason`, so an interface can offer the matching next step:
    /// "" (full text), "paper-not-found", "attachment-ambiguous",
    /// "attachment-preferred-unavailable", "attachment-not-found", "attachment-not-pdf",
    /// "attachment-file-missing", "no-pdf-attachment", "attachment-lookup-failed",
    /// "no-fulltext-index", "text-index-stale" or "excluded".
    cause: &'static str,
    /// "request" (this call) or "setting" (stored on the attachment) for an excluded source.
    excluded_by: &'static str,
    /// Where the attachment list came from: "zotero-local-api", "cache", "local" or "".
    listing: String,
    listing_cached_at: Option<String>,
    abstract_text: String,
    candidates: Vec<Value>,
    retrieval: &'static str,
    /// Passages found for this source before the budget was applied.
    retrieved: usize,
    included: usize,
    /// Passages the character budget left out.
    cut: usize,
    facets_matched: Vec<String>,
    /// Which index the passages come from and how far its pages are trusted.
    index: Value,
    snapshot: Value,
}
impl Source {
    fn new(paper_id: &str) -> Self {
        Source {
            paper_id: paper_id.to_string(),
            title: String::new(),
            doi: String::new(),
            attachment_key: String::new(),
            attachment_label: String::new(),
            chosen_by: String::new(),
            level: "none",
            reason: String::new(),
            cause: "",
            excluded_by: "",
            listing: String::new(),
            listing_cached_at: None,
            abstract_text: String::new(),
            candidates: Vec::new(),
            retrieval: "",
            retrieved: 0,
            included: 0,
            cut: 0,
            facets_matched: Vec::new(),
            index: Value::Null,
            snapshot: Value::Null,
        }
    }
    fn row(&self) -> Value {
        json!({
            "paperId":self.paper_id,
            "title":self.title,
            "doi":self.doi,
            "attachmentKey":if self.attachment_key.is_empty(){Value::Null}else{json!(self.attachment_key)},
            "attachmentLabel":self.attachment_label,
            "attachmentChosenBy":if self.chosen_by.is_empty(){Value::Null}else{json!(self.chosen_by)},
            "level":self.level,
            "reason":self.reason,
            "cause":self.cause,
            "excludedBy":if self.excluded_by.is_empty(){Value::Null}else{json!(self.excluded_by)},
            "listing":if self.listing.is_empty(){Value::Null}else{json!(self.listing)},
            "listingCachedAt":self.listing_cached_at,
            "retrieval":self.retrieval,
            "retrieved":self.retrieved,
            "included":self.included,
            "omitted":self.cut,
            "facetsMatched":self.facets_matched,
            "index":self.index,
            "snapshot":self.snapshot,
            "sourceSnapshot":self.snapshot,
            "libraryIdentity":self.snapshot["libraryIdentity"],
            "contentSha256":self.snapshot["contentSha256"],
            "candidates":self.candidates
        })
    }
}

/// What one request asks of every source.
struct SourceOptions<'a> {
    /// Attachment keys, paper ids or "paper::attachment" left out of this request.
    excluded: &'a HashSet<String>,
    /// The attachment to use for a paper the scope names without one (paper id -> key).
    choices: &'a HashMap<String, String>,
    /// Read the parser cache of an attachment that has no index yet.
    prepare: bool,
    /// Zotero did not answer for this request.
    offline: bool,
    /// A protocol refusal must survive reachability probing without becoming offline data.
    library_error: Option<&'a str>,
    /// A document request may explicitly read an attachment excluded from chat context.
    include_context_excluded: bool,
    allow_unverified_parse: bool,
}

/// A detected content change withdraws this cache fingerprint even if it is force-indexed
/// again. Older workspaces have only the change/index times, which remain a fallback.
fn parser_index_invalidated(index: &Value, state: &Value) -> bool {
    if let Some(invalidated) = state["invalidatedMineruFingerprints"].as_array() {
        let fingerprint = text(index, "fingerprint");
        return !fingerprint.is_empty() && invalidated.iter().any(|value| value.as_str() == Some(fingerprint));
    }
    let Ok(changed_at) = chrono::DateTime::parse_from_rfc3339(text(state, "contentChangedAt")) else {
        return false;
    };
    chrono::DateTime::parse_from_rfc3339(text(index, "indexedAt")).map(|indexed_at| indexed_at <= changed_at).unwrap_or(true)
}

/// One aspect of a task with its own search terms.
struct Facet {
    id: String,
    label: String,
    terms: Vec<String>,
    expanded: Vec<Value>,
}
/// `facets` of a request: names, or `{id?, label?, query?, terms?}`. Without explicit terms
/// an aspect is searched with the words of its query and label, expanded like a question.
fn parse_facets(args: &Value) -> CoreResult<Vec<Facet>> {
    let Some(list) = args["facets"].as_array().filter(|list| !list.is_empty()) else {
        return Ok(Vec::new());
    };
    if list.len() > MAX_FACETS {
        return Err(format!("上下文要点最多 {MAX_FACETS} 个"));
    }
    let mut facets: Vec<Facet> = Vec::new();
    for (index, entry) in list.iter().enumerate() {
        let label = match entry.as_str() {
            Some(name) => name,
            None if text(entry, "label").is_empty() => text(entry, "id"),
            None => text(entry, "label"),
        }
        .trim()
        .to_string();
        let id = if text(entry, "id").is_empty() { format!("f{}", index + 1) } else { text(entry, "id").to_string() };
        let (terms, expanded) = match entry["terms"].as_array().filter(|terms| !terms.is_empty()) {
            Some(explicit) => (explicit.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).take(40).collect(), Vec::new()),
            None => retrieval_terms(&format!("{} {label}", text(entry, "query"))),
        };
        if label.is_empty() && terms.is_empty() {
            return Err("上下文要点需要名称或检索词".into());
        }
        if facets.iter().any(|known| known.id == id) {
            return Err(format!("上下文要点标识重复：{id}"));
        }
        facets.push(Facet { id, label, terms, expanded });
    }
    Ok(facets)
}

/// The reader selection as citable passages: one per page it covers. Layout rectangles and
/// other reader state are not evidence and are left out.
fn selection_items(selection: &Value) -> CoreResult<Vec<Value>> {
    let paper = text(selection, "paperId");
    let key = selection["attachmentKey"].as_str().filter(|key| !key.is_empty());
    let title = if text(selection, "paperTitle").is_empty() { text(selection, "title") } else { text(selection, "paperTitle") };
    let parts: Vec<(Option<u64>, &str)> = match selection["segments"].as_array().filter(|list| !list.is_empty()) {
        Some(segments) => {
            if segments.len() > MAX_SELECTION_SEGMENTS {
                return Err(format!("选区：跨页选文超过 {MAX_SELECTION_SEGMENTS} 个片段，请缩小选区"));
            }
            segments.iter().map(|segment| (segment["page"].as_u64().filter(|page| *page > 0), text(segment, "quote"))).collect()
        }
        None => vec![(selection["page"].as_u64().filter(|page| *page > 0), text(selection, "quote"))],
    };
    Ok(parts
        .into_iter()
        .filter(|(_, quote)| !quote.trim().is_empty())
        .enumerate()
        .map(|(index, (page, quote))| {
            let mut item = json!({
                "reference":format!("S{}", index + 1),
                "paperId":paper,
                "paperTitle":title,
                "attachmentKey":key,
                "quote":quote,
                "page":page,
                "pageStatus":"unknown",
                "pageLinkable":false,
                "level":"user-selection",
                "kind":"selection",
                "section":"",
                "verification":"user-provided-source-unverified",
                "snapshot":Value::Null,"sourceSnapshot":Value::Null,"libraryIdentity":Value::Null
            });
            if let Some(snapshot) = selection.get("sourceSnapshot").filter(|value|value.is_object()).or_else(||selection.get("snapshot").filter(|value|value.is_object())) {
                item["selectionSnapshot"] = snapshot.clone();
            }
            item
        })
        .collect())
}

/// Ranks passages of the body before those of the back matter, keeping the order within each.
/// Author-contribution statements, declarations and acknowledgements repeat the vocabulary
/// of questions ("methodology", "validation", "funding") without answering them; they are
/// still provided when the body has nothing, or not enough, to offer.
fn body_first(passages: &mut [Value]) {
    passages.sort_by_key(|passage| section_role(text(passage, "section")).0 == "back-matter");
}

/// Tables owned by this module. Additive and idempotent; see `MODULE_SCHEMAS` in lib.rs.
pub(crate) const SCHEMA: &str = "";

#[path = "paper_progressive.rs"]
mod paper_progressive;

impl Core {
    /// Operations of this module. Returns `None` for anything it does not own.
    pub(crate) fn context_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "context.build" => self.context_build(args),
            "context.paper.prepare" => self.context_paper_prepare(args),
            "context.paper.verify" => self.context_paper_verify(args),
            "context.document" => self.context_document(args),
            "evidence.context" => self.evidence_context(args),
            _ => return None,
        })
    }

    /// Per-paper retrieval used by 0.1.3 workflows. It searches by paper only and does not
    /// know about attachments; new code uses `context.build`.
    fn evidence_context(&self, args: &Value) -> CoreResult<Value> {
        let paper_ids = args["paperIds"].as_array().ok_or("请选择要比较的论文")?;
        if paper_ids.is_empty() || paper_ids.len() > 100 {
            return Err("一次比较需要1至100篇论文".into());
        }
        if text(args, "query").trim().is_empty() {
            return Err("请输入用于检索原文证据的问题".into());
        }
        let per_paper = args["perPaper"].as_u64().unwrap_or(3).clamp(1, 8);
        let budget = args["maxCharacters"].as_u64().unwrap_or(24_000).clamp(2_000, 100_000) as usize;
        let mut papers = Vec::new();
        let mut evidence = Vec::new();
        let mut failures = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut used = 0;
        for requested in paper_ids {
            let Some(paper_id) = requested.as_str().filter(|s| !s.is_empty()) else {
                return Err("论文ID不能为空".into());
            };
            let paper = match self.paper(paper_id) {
                Ok(paper) => paper,
                Err(error) => {
                    failures.push(json!({"paperId":paper_id,"error":error}));
                    continue;
                }
            };
            let stable_id = text(&paper, "id");
            if !seen.insert(stable_id.to_string()) {
                continue;
            }
            let found = self.evidence_search(&json!({"query":args["query"],"paperIds":[stable_id],"limit":per_paper}))?;
            papers.push(json!({"paperId":stable_id,"title":paper["title"],"doi":paper["doi"],"retrieved":found["items"].as_array().map(Vec::len).unwrap_or(0),"included":0}));
            for mut chunk in found["items"].as_array().into_iter().flatten().cloned() {
                chunk["paperTitle"] = paper["title"].clone();
                chunk["doi"] = paper["doi"].clone();
                evidence.push(chunk);
            }
        }
        // Round-robin keeps one paper's top matches from consuming the whole context.
        let mut included = Vec::new();
        let mut omitted = Vec::new();
        for rank in 0..per_paper as usize {
            for paper in &mut papers {
                let chunk = evidence.iter().filter(|c| c["paperId"] == paper["paperId"]).nth(rank);
                if let Some(chunk) = chunk {
                    let characters = text(chunk, "quote").chars().count() + text(chunk, "paperTitle").chars().count() + 200;
                    if used + characters > budget {
                        omitted.push(json!({"id":chunk["id"],"paperId":chunk["paperId"],"reason":"context-budget"}));
                        continue;
                    }
                    let mut item = chunk.clone();
                    item["reference"] = json!(format!("E{}", included.len() + 1));
                    included.push(item);
                    used += characters;
                    paper["included"] = json!(paper["included"].as_u64().unwrap_or(0) + 1);
                }
            }
        }
        let missing = papers.iter().filter(|p| p["included"] == 0).cloned().collect::<Vec<_>>();
        Ok(json!({"items":included,"papers":papers,"missing":missing,"failures":failures,"omitted":omitted,"characters":used,"maxCharacters":budget,"budgetUnit":"Unicode characters including a 200-character metadata allowance per excerpt","partialCoverage":!missing.is_empty() || !failures.is_empty() || !omitted.is_empty(),"source":"per-paper-fts5","notice":"每篇分别检索原文；页码未知保持null。未检出与预算省略不能解释为论文没有报告。只按reference引用已提供摘录，不补造数值、单位或结论。"}))
    }

    /// Papers of a collection (optionally with sub-collections), refreshed from Zotero when
    /// it is reachable. Returns ids, warnings and whether the list was cut short.
    fn collection_papers(&self, key: &str, include_sub: bool) -> CoreResult<(Vec<String>, Vec<Value>, bool)> {
        if !zotero::valid_key(key) {
            return Err("Zotero分类key无效".into());
        }
        let mut warnings = Vec::new();
        let keys = if include_sub {
            let collections = self.zotero_collections()?;
            if let Some(warning) = collections.get("warning") {
                warnings.push(json!({"scope":"collections","warning":warning}));
            }
            zotero::descendant_collection_keys(collections["items"].as_array().map(Vec::as_slice).unwrap_or(&[]), key)
        } else {
            vec![key.to_string()]
        };
        let mut ids = Vec::new();
        let mut seen = HashSet::new();
        let mut truncated = false;
        'collections: for collection in &keys {
            let mut offset = 0;
            loop {
                let page = self.zotero_search(&json!({"collectionKey":collection,"limit":100,"offset":offset}))?;
                if let Some(warning) = page.get("warning") {
                    warnings.push(json!({"collectionKey":collection,"warning":warning}));
                }
                let items = page["items"].as_array().cloned().unwrap_or_default();
                for paper in &items {
                    if seen.insert(text(paper, "id").to_string()) {
                        ids.push(text(paper, "id").to_string());
                    }
                }
                offset += items.len();
                let total = page["total"].as_u64().unwrap_or(0) as usize;
                if items.len() < 100 || (total > 0 && offset >= total) {
                    break;
                }
                if ids.len() >= 2000 {
                    truncated = true;
                    break 'collections;
                }
            }
        }
        Ok((ids, warnings, truncated))
    }

    /// Whether Zotero answers right now. Asked once per request: when it does not, every
    /// attachment list would otherwise wait for its own failed connection.
    fn zotero_unreachable(&self) -> Option<String> {
        self.zotero_get("items/top?limit=1").err()
    }

    /// Whether the attachment list of a paper was read from Zotero for this request or is a
    /// stored copy. `resolve_attachment_within` refreshes a list older than the reuse window,
    /// so a list that is still older afterwards means Zotero could not be reached.
    fn listing_origin(&self, paper_id: &str, zotero_key: &str, offline: bool) -> (String, Option<String>) {
        if zotero_key.is_empty() {
            return ("local".into(), None);
        }
        let newest: Option<String> = self.db.lock().ok().and_then(|db| db.query_row("SELECT MAX(cached_at) FROM attachments WHERE paper_id=?1", [paper_id], |r| r.get(0)).unwrap_or(None));
        let recent = newest.as_deref().and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok()).is_some_and(|at| {
            let age = chrono::Utc::now().signed_duration_since(at);
            age.num_milliseconds() < 0 || age.to_std().is_ok_and(|age| age <= LISTING_AGE + Duration::from_secs(60))
        });
        (if recent && !offline { "zotero-local-api" } else { "cache" }.to_string(), newest)
    }

    /// Which index a full-text source is read from: parser, version and how far its pages
    /// are trusted. Individual passages still carry their own page status.
    fn index_facts(&self, source: &Source) -> Value {
        match source.level {
            "fulltext-mineru" => {
                let state = self.mineru_index_state(&source.paper_id, &source.attachment_key);
                let trust = self.page_trust(&source.paper_id, &source.attachment_key);
                json!({"parser":state["parser"],"chunks":state["chunks"],"fingerprint":state["fingerprint"],"indexedAt":state["indexedAt"],"indexRevision":state["indexRevision"],"parsedAt":trust["parsedAt"],"matchedBy":trust["matchedBy"],"pageStatus":trust["status"]})
            }
            "fulltext-pdf-text" => {
                let state = self.text_index_state(&source.paper_id, &source.attachment_key);
                json!({"parser":"pdfjs-text","chunks":state["chunks"],"fingerprint":state["sha256"],"indexedAt":state["indexedAt"],"pages":state["pages"],"pageStatus":"pdf-text-layer"})
            }
            _ => Value::Null,
        }
    }

    /// Chooses the attachment of one paper and the level its text is available at.
    /// When Zotero did not answer for this request, stored attachment lists are used as they
    /// are and an existing index is not re-read from its cache.
    fn context_source(&self, paper_id: &str, requested: &str, options: &SourceOptions) -> Source {
        let SourceOptions { excluded, choices, prepare, offline, library_error, include_context_excluded, allow_unverified_parse } = *options;
        let mut source = Source::new(paper_id);
        let paper = match self.paper(paper_id) {
            Ok(paper) => paper,
            Err(error) => {
                source.reason = error;
                source.cause = "paper-not-found";
                return source;
            }
        };
        source.paper_id = text(&paper, "id").to_string();
        source.title = text(&paper, "title").to_string();
        source.doi = text(&paper, "doi").to_string();
        if let Some(error) = library_error.filter(|_| !text(&paper, "key").is_empty()) {
            source.reason = error.to_string();
            source.cause = "source-library-mismatch";
            return source;
        }
        let library = match self.source_library(&paper) {
            Ok(library) => library,
            Err(error) => {
                source.reason = error;
                source.cause = "source-library-mismatch";
                return source;
            }
        };
        source.abstract_text = text(&paper, "abstract").chars().take(ABSTRACT_CHARS).collect();
        source.snapshot=json!({"workspaceId":crate::workspaces::workspace_id(&self.paths.root),"libraryIdentity":library,"libraryScope":if text(&paper,"key").is_empty(){"local"}else{"personal-users-0"},"paperId":source.paper_id,"itemKey":paper["key"],"attachmentKey":"","contentSha256":"","contentStatus":"current","extractionMethod":"metadata-abstract","extractionVersion":paper["version"],"extractionFingerprint":crate::hash(source.abstract_text.as_bytes()),"checkedAt":crate::now()});
        // A whole paper can be left out of one request, whatever attachment it would use.
        if excluded.contains(&source.paper_id) || excluded.contains(&format!("{}::", source.paper_id)) {
            source.level = "excluded";
            source.cause = "excluded";
            source.excluded_by = "request";
            source.reason = "此文献已被排除在本次上下文之外".into();
            return source;
        }
        let downgrade = |source: &mut Source, cause: &'static str, reason: String| {
            source.level = if source.abstract_text.trim().is_empty() { "none" } else { "metadata-abstract" };
            source.cause = cause;
            source.reason = reason;
        };
        let reject_changed_library = |source: &mut Source, error: &str| {
            let problem = if zotero::is_library_mismatch(error) {
                Some(error.to_string())
            } else {
                match self.source_library(&paper) {
                    Ok(current) if current == library => None,
                    Ok(_) => Some("来源库身份：读取期间文献库身份发生变化，未使用此前库的摘要。".to_string()),
                    Err(error) => Some(error),
                }
            };
            if let Some(reason) = problem {
                source.abstract_text.clear();
                source.snapshot = Value::Null;
                source.level = "none";
                source.cause = "source-library-mismatch";
                source.reason = reason;
                return true;
            }
            false
        };
        let zotero_key = text(&paper, "key");
        (source.listing, source.listing_cached_at) = self.listing_origin(&source.paper_id, zotero_key, offline);
        if offline && !zotero_key.is_empty() && source.listing_cached_at.is_none() {
            // Nothing stored and nobody to ask: say so instead of waiting for a connection.
            downgrade(&mut source, "attachment-lookup-failed", "Zotero 未连接，工作站还没有读取过这篇文献的附件列表。连接 Zotero 后重试。".into());
            return source;
        }
        let max_age = if offline { Duration::from_secs(u32::MAX as u64) } else { LISTING_AGE };
        // A choice made for this request stands in where the scope names no attachment.
        let chosen_for_request = if requested.is_empty() { choices.get(&source.paper_id).or_else(|| choices.get(paper_id)).map(String::as_str) } else { None };
        let requested = chosen_for_request.unwrap_or(requested);
        let choice = match self.resolve_attachment_within(&source.paper_id, requested, max_age) {
            Ok(choice) => choice,
            Err(error) => {
                if reject_changed_library(&mut source, &error) { return source; }
                downgrade(&mut source, "attachment-lookup-failed", error);
                return source;
            }
        };
        (source.listing, source.listing_cached_at) = self.listing_origin(&source.paper_id, zotero_key, offline || choice["listingSource"] == "cache");
        if choice["status"] != "resolved" {
            source.candidates = choice["candidates"].as_array().cloned().unwrap_or_default();
            let cause = match text(&choice, "status") {
                "ambiguous" => "attachment-ambiguous",
                "preferred-unavailable" => "attachment-preferred-unavailable",
                "not-found" => "attachment-not-found",
                "not-pdf" => "attachment-not-pdf",
                "unavailable" | "no-available-pdf" => "attachment-file-missing",
                "no-attachments" => "no-pdf-attachment",
                _ => "attachment-lookup-failed",
            };
            downgrade(&mut source, cause, text(&choice, "message").to_string());
            return source;
        }
        let attachment = &choice["attachment"];
        source.attachment_key = text(attachment, "key").to_string();
        source.chosen_by = if chosen_for_request.is_some() { "request".to_string() } else { text(&choice, "by").to_string() };
        let role = text(attachment, "role");
        source.attachment_label = attachments::ROLES.iter().find(|(id, _)| *id == role).map(|(_, label)| label.to_string()).unwrap_or_else(|| text(attachment, "filename").to_string());
        let check=match self.source_check(&json!({"paperId":source.paper_id,"attachmentKey":source.attachment_key,"forceHash":true,"refresh":!offline})) {
            Ok(check)=>check,
            Err(error)=>{if reject_changed_library(&mut source, &error) { return source; } downgrade(&mut source,"source-verification-failed",error);return source;}
        };
        source.snapshot=check["snapshot"].clone();
        if check["usable"]!=true {downgrade(&mut source,"source-unavailable",text(&check,"message").to_string());return source;}
        let state = self.attachment_state(&source.paper_id, &source.attachment_key).unwrap_or(json!({}));
        let by_request = excluded.contains(&source.attachment_key) || excluded.contains(&format!("{}::{}", source.paper_id, source.attachment_key));
        if !include_context_excluded && (state["contextExcluded"] == true || by_request) {
            source.level = "excluded";
            source.cause = "excluded";
            source.excluded_by = if by_request { "request" } else { "setting" };
            source.reason = "此附件已被排除在 Agent 上下文之外".into();
            return source;
        }
        if check["changed"]==true {
            downgrade(&mut source,"attachment-file-changed","所选附件内容与上次阅读不同，旧解析和文本索引未用于本次全文；请重新打开当前附件核验来源。".into());
            return source;
        }
        // The listing can be reused for a collection question, but file facts must describe
        // the selected file now. Until it is read again, the saved hash and text index both
        // still describe the last read, even if the detail page has reported a replacement.
        let mut file_now = json!({});
        zotero::file_facts(std::path::Path::new(text(attachment, "path")), &mut file_now);
        let changed_since_read = !text(&state, "sha256").is_empty()
            && ((state["bytes"].is_number() && file_now["bytes"].is_number() && state["bytes"] != file_now["bytes"])
                || (state["fileModifiedAt"].is_string() && file_now["fileModifiedAt"].is_string() && state["fileModifiedAt"] != file_now["fileModifiedAt"]));
        if changed_since_read {
            downgrade(&mut source, "attachment-file-changed", "所选附件的文件属性与上次阅读时不同，旧解析与 PDF 文本索引未作为当前全文。请重新打开该附件，核对当前文件并建立文本索引。".into());
            return source;
        }
        let indexed = self.mineru_index_state(&source.paper_id, &source.attachment_key)["indexed"] == true;
        // Reading a cache asks Zotero for the attachment again; offline that only costs time
        // when an index is already there.
        let mut mineru = if prepare && !(offline && indexed) {
            self.mineru_index(&json!({"paperId":source.paper_id,"attachmentKey":source.attachment_key})).map(|_| ())
        } else if indexed {
            Ok(())
        } else {
            Err("尚未建立解析索引".to_string())
        };
        let parser_previous_file = parser_index_invalidated(&self.mineru_index_state(&source.paper_id, &source.attachment_key), &state);
        if parser_previous_file {
            mineru = Err("MinerU：附件内容已发生变化，解析索引来自变化之前；需要重新解析或核对当前文件".into());
        }
        match mineru {
            Ok(()) => source.level = "fulltext-mineru",
            Err(error) => {
                let layer = self.text_index_state(&source.paper_id, &source.attachment_key);
                if layer["indexed"] == true && layer["current"] == true {
                    source.level = "fulltext-pdf-text";
                    source.reason = format!("未使用 MinerU（{}）；改用 PDF 文本层", error.trim_start_matches("MinerU："));
                } else {
                    let stale = layer["indexed"] == true;
                    let extraction = self.attachment_state(&source.paper_id, &source.attachment_key).unwrap_or(json!({}));
                    let hint = if stale { "PDF 文本索引属于附件旧版本".to_string() } else if !text(&extraction,"textExtractionError").is_empty() { format!("PDF 正文准备失败：{}；请核对文件后重试", text(&extraction,"textExtractionError")) } else { "当前 PDF 正文尚未提取成功；可检查文件是否有文本层后重试".to_string() };
                    downgrade(&mut source, if parser_previous_file { "attachment-content-changed" } else if stale { "text-index-stale" } else { "no-fulltext-index" }, format!("没有可用全文：{}；{hint}", error.trim_start_matches("MinerU：")));
                }
            }
        }
        if source.level=="fulltext-mineru" && self.page_trust(&source.paper_id,&source.attachment_key)["contentVerified"]!=true {
            let layer=self.text_index_state(&source.paper_id,&source.attachment_key);
            if layer["indexed"]==true && layer["current"]==true {
                source.level="fulltext-pdf-text";
                source.reason="MinerU 内容版本仍待核验，本次使用已核验的当前 PDF 文本层。".into();
            } else if !allow_unverified_parse {
                source.snapshot["currentPdfSha256"]=source.snapshot["contentSha256"].clone();
                source.snapshot["contentSha256"]=json!("");source.snapshot["contentStatus"]=json!("unverified");
                downgrade(&mut source,"mineru-content-unverified","MinerU 缓存仅确认附件 key，尚未证明对应当前 PDF；新生成未使用其全文。请在阅读器打开当前 PDF 以核验缓存和建立文本索引。".into());
            }
        }
        source.index = self.index_facts(&source);
        source.snapshot["extractionMethod"]=json!(source.level);
        source.snapshot["extractionVersion"]=source.index["indexRevision"].clone();
        source.snapshot["extractionFingerprint"]=source.index["fingerprint"].clone();
        if source.level=="fulltext-mineru" {
            let trust=self.page_trust(&source.paper_id,&source.attachment_key);
            if trust["contentVerified"]!=true {
                source.snapshot["currentPdfSha256"]=source.snapshot["contentSha256"].clone();
                source.snapshot["contentSha256"]=json!("");
                source.snapshot["contentStatus"]=json!("unverified");
                source.reason="MinerU 缓存已按附件匹配，内容版本尚未与当前 PDF 核验；摘录保持解析来源，页码不作为确认的定位。".into();
            }
        }
        source
    }

    fn structural_passages(&self, source: &Source, wanted: usize) -> CoreResult<Vec<Value>> {
        let all = self.passages_of(&source.paper_id, &source.attachment_key, if source.level == "fulltext-mineru" { "mineru" } else { "pdf-text" })?;
        let body: Vec<&Value> = all.iter().filter(|p| matches!(text(p, "kind"), "text" | "pdf-page-text") && text(p, "quote").chars().count() >= 120).collect();
        if body.is_empty() {
            return Ok(all.into_iter().take(wanted).collect());
        }
        let mut picked: Vec<Value> = Vec::new();
        let mut used = HashSet::new();
        // The opening of the paper, then the first substantial passage of each main part.
        for role in ["", "introduction", "method", "results", "conclusion"] {
            if picked.len() >= wanted {
                break;
            }
            let found = body.iter().find(|p| (role.is_empty() || section_role(text(p, "section")).0 == role) && !used.contains(text(p, "id")));
            if let Some(passage) = found {
                used.insert(text(passage, "id").to_string());
                picked.push((*passage).clone());
            }
        }
        // Without section structure (text-layer index) spread the picks over the document.
        let mut step = 1;
        while picked.len() < wanted && step < wanted + 2 {
            let at = body.len() * step / (wanted + 1);
            if let Some(passage) = body.get(at) {
                if used.insert(text(passage, "id").to_string()) {
                    picked.push((*passage).clone());
                }
            }
            step += 1;
        }
        Ok(picked)
    }

    fn context_selection(&self, selection: &Value) -> CoreResult<Vec<Value>> {
        let mut items = selection_items(selection)?;
        let key = text(selection, "attachmentKey");
        if items.is_empty() || key.is_empty() {
            return Ok(items);
        }
        let paper_id = text(selection, "paperId");
        if paper_id.is_empty() {
            return Err("选区来源：未记录所选 PDF 的文献身份，请重新选择原文后再发送。".into());
        }
        for field in ["sourceSnapshot", "snapshot"] {
            if selection.get(field).is_some_and(|value| !value.is_null() && !value.is_object()) {
                return Err("选区来源：来源快照格式无效，请重新选择原文后再发送。".into());
            }
        }
        let snapshots: Vec<&Value> = ["sourceSnapshot", "snapshot"].iter()
            .filter_map(|field| selection.get(*field).filter(|value|value.is_object())).collect();
        let hashes: Vec<&str> = [text(selection,"attachmentSha256"),text(selection,"contentSha256")].into_iter()
            .chain(snapshots.iter().flat_map(|snapshot|[text(snapshot,"contentSha256"),text(snapshot,"attachmentSha256")]))
            .filter(|value|!value.is_empty()).collect();
        let Some(first) = hashes.first() else {
            return Err("选区来源：未记录所选 PDF 的旧内容版本，不能用当前文件替旧选文补造版本。请重新选择原文后再发送。".into());
        };
        if hashes.iter().any(|value|value.len()!=64 || !value.bytes().all(|byte|byte.is_ascii_hexdigit()))
            || hashes.iter().any(|value|!value.eq_ignore_ascii_case(first)) {
            return Err("选区来源：选文哈希与来源快照不一致或格式无效，请重新选择原文后再发送。".into());
        }
        let paper = self.paper(paper_id)?;
        let library = self.source_library(&paper)?;
        if [text(selection,"libraryIdentity")].into_iter().chain(snapshots.iter().map(|snapshot|text(snapshot,"libraryIdentity")))
            .any(|value|!value.is_empty() && value!=library) {
            return Err("选区来源：选文属于另一个文献库，请回到原库并重新选择原文后再发送。".into());
        }
        for snapshot in &snapshots {
            for (field, expected) in [("paperId",text(&paper,"id")),("itemKey",text(&paper,"key")),("attachmentKey",key)] {
                let actual = text(snapshot, field);
                if !actual.is_empty() && actual!=expected {
                    return Err("选区来源：快照中的文献或附件身份与选文不一致，请重新选择原文后再发送。".into());
                }
            }
        }
        let expected = first.to_ascii_lowercase();
        let check = self.source_check(&json!({"paperId":paper_id,"attachmentKey":key,"expectedSha256":expected,"forceHash":true}))?;
        if check["usable"]!=true {
            return Err(format!("选区来源：{} 请重新选择当前原文后再发送。",text(&check,"message")));
        }
        if check["snapshot"]["libraryIdentity"]!=library || check["snapshot"]["contentSha256"]!=expected {
            return Err("选区来源：核验期间库身份或 PDF 内容版本变化，请重新选择原文后再发送。".into());
        }
        for item in &mut items {
            item["snapshot"] = check["snapshot"].clone();
            item["sourceSnapshot"] = check["snapshot"].clone();
            item["libraryIdentity"] = json!(library);
            item["attachmentSha256"] = json!(expected);
            item["verification"] = json!("user-selection");
            let page_known = item["page"].as_u64().is_some_and(|page|page>0);
            item["pageStatus"] = json!(if page_known{"user-selection"}else{"unknown"});
            item["pageLinkable"] = json!(page_known);
        }
        Ok(items)
    }

    pub(crate) fn context_build(&self, args: &Value) -> CoreResult<Value> {
        if args["scope"]["kind"] == "project" {
            return self.context_project_build(args);
        }
        let question = text(args, "question").trim();
        let lower = question.to_lowercase();
        let equations = args["retrievalIntent"] == "equations"
            || ["公式", "方程", "符号含义", "变量含义", "equation", "formula", "notation"].iter().any(|word| lower.contains(word));
        let equation_scope = equation_scope(args, question)?;
        let scope = &args["scope"];
        let kind = text(scope, "kind");
        let facets = parse_facets(args)?;
        let per_facet = args["perFacet"].as_u64().unwrap_or(1).clamp(1, 4) as usize;
        let per_paper = match args["perPaper"].as_u64() {
            Some(requested) => requested.clamp(1, 12) as usize,
            None if equations => 64,
            None if facets.is_empty() => 4,
            None => (facets.len() * per_facet).clamp(1, 12),
        };
        let budget = args["maxCharacters"].as_u64().unwrap_or(24_000).clamp(2_000, 120_000) as usize;
        // A string names an attachment key, a paper id or "paper::attachment"; an object
        // names an attachment of a paper, or the whole paper when it has no attachment key.
        let excluded: HashSet<String> = args["excluded"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| match entry.as_str() {
                Some(name) => Some(name.to_string()),
                None if text(entry, "paperId").is_empty() => Some(text(entry, "attachmentKey").to_string()),
                None => Some(format!("{}::{}", text(entry, "paperId"), text(entry, "attachmentKey"))),
            })
            .filter(|name| !name.is_empty())
            .collect();
        let (terms, expanded) = match args["terms"].as_array() {
            Some(list) if !list.is_empty() => (list.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).take(40).collect::<Vec<_>>(), Vec::new()),
            _ => retrieval_terms(question),
        };
        let choices: HashMap<String, String> = args["attachmentChoices"].as_array().into_iter().flatten().map(|choice| (text(choice, "paperId").to_string(), text(choice, "attachmentKey").to_string())).filter(|(paper, key)| !paper.is_empty() && !key.is_empty()).collect();
        let selected = match args.get("selection").filter(|selection| selection.is_object()) {
            Some(selection) => self.context_selection(selection)?,
            None => Vec::new(),
        };
        // A scope check: which sources there are and at what level they can be read, without
        // retrieving anything. It needs no question.
        let sources_only = args["sourcesOnly"] == true && kind != "selection";
        let mut warnings: Vec<Value> = Vec::new();
        let mut scope_truncated = false;
        let mut scope_note = String::new();
        // (paper, requested attachment)
        let mut targets: Vec<(String, String)> = Vec::new();
        match kind {
            // Only what the user selected in the reader; nothing is retrieved.
            "selection" => {
                if selected.is_empty() {
                    return Err("选区范围需要 selection（论文、附件与选中的原文）".into());
                }
                scope_note = "只使用阅读器选区，没有检索其他内容".into();
            }
            "attachment" => targets.push((text(scope, "paperId").to_string(), text(scope, "attachmentKey").to_string())),
            "papers" => {
                for item in scope["items"].as_array().ok_or("范围需要论文列表")? {
                    let (paper, key) = match item.as_str() {
                        Some(id) => (id.to_string(), String::new()),
                        None => (text(item, "paperId").to_string(), text(item, "attachmentKey").to_string()),
                    };
                    if paper.is_empty() {
                        return Err("论文ID不能为空".into());
                    }
                    targets.push((paper, key));
                }
            }
            "collection" => {
                let (ids, found_warnings, truncated) = self.collection_papers(text(scope, "collectionKey"), scope["includeSubcollections"] == true)?;
                warnings.extend(found_warnings);
                scope_truncated = truncated;
                scope_note = format!("分类{}共 {} 篇", if scope["includeSubcollections"] == true { "（含子分类）" } else { "" }, ids.len());
                targets.extend(ids.into_iter().map(|id| (id, String::new())));
            }
            "library" => {
                let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
                // An index record without passages (a scanned PDF without a text layer) is not readable text.
                let mut stmt = db
                    .prepare("SELECT a.paper_id,a.attachment_key,MAX(a.indexed_at) AS latest FROM attachment_index a WHERE EXISTS(SELECT 1 FROM chunks c WHERE c.paper_id=a.paper_id AND c.attachment_key=a.attachment_key) GROUP BY a.paper_id,a.attachment_key ORDER BY latest DESC,a.paper_id,a.attachment_key")
                    .map_err(|e| err("上下文范围", e))?;
                let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| err("上下文范围", e))?;
                targets.extend(rows.flatten());
                scope_note = format!("已建立索引的附件 {} 个；未索引的文献不在范围内", targets.len());
            }
            _ => return Err("上下文范围无效：需要 selection、attachment、papers、collection 或 library".into()),
        }
        if kind != "selection" {
            if targets.is_empty() {
                return Err(match kind {
                    "library" => "还没有任何已建立索引的文献。请先在文献详情中读取 MinerU 缓存，或在阅读器中打开 PDF。".to_string(),
                    _ => "所选范围内没有文献".to_string(),
                });
            }
            if !sources_only && terms.is_empty() && question.is_empty() && facets.iter().all(|facet| facet.terms.is_empty()) {
                return Err("请输入问题或检索词".into());
            }
        }
        let requested = targets.len();
        if targets.len() > MAX_SOURCES {
            targets.truncate(MAX_SOURCES);
            scope_truncated = true;
        }
        let mut seen = HashSet::new();
        targets.retain(|target| seen.insert(target.clone()));
        // Zotero is asked once whether it is there. A collection listing that already fell
        // back to the stored papers has answered that; papers imported as local PDFs need no Zotero.
        let unreachable = if kind == "selection" || targets.iter().all(|(paper, _)| paper.starts_with("local-pdf-")) {
            None
        } else if let Some(failed) = warnings.iter().find_map(|warning| warning["warning"].as_str()) {
            Some(failed.to_string())
        } else {
            self.zotero_unreachable()
        };
        let offline = unreachable.is_some();
        // Indexing on demand is bounded; a library-wide question only uses existing indexes,
        // and so does a larger scope while Zotero cannot confirm the attachments.
        let prepare = kind != "library" && targets.len() <= if offline { 3 } else { PREPARE_LIMIT };
        let options = SourceOptions { excluded: &excluded, choices: &choices, prepare, offline, library_error: unreachable.as_deref().filter(|error| zotero::is_library_mismatch(error)), include_context_excluded: false, allow_unverified_parse: args["allowUnverifiedParse"]==true };
        let mut sources: Vec<Source> = targets.iter().map(|(paper, key)| self.context_source(paper, key, &options)).collect();
        // The same attachment reached twice (a paper listed by two of its ids, or once with
        // and once without its attachment) is one source.
        let mut distinct = HashSet::new();
        sources.retain(|source| distinct.insert((source.paper_id.clone(), source.attachment_key.clone())));

        // ---- retrieval
        let fulltext: Vec<usize> = sources.iter().enumerate().filter(|(_, s)| !sources_only && s.level.starts_with("fulltext")).map(|(i, _)| i).collect();
        let per_attachment = fulltext.len() <= 100;
        let mut retrieved: HashMap<usize, Vec<Value>> = HashMap::new();
        if per_attachment && !facets.is_empty() {
            // Every aspect is searched on its own; an attachment gets the best passage of each
            // aspect before any aspect gets a second one.
            for index in &fulltext {
                let source = &sources[*index];
                let parser = if source.level == "fulltext-mineru" { "mineru" } else { "pdf-text" };
                let mut lists: Vec<Vec<Value>> = Vec::new();
                for facet in &facets {
                    if facet.terms.is_empty() {
                        lists.push(Vec::new());
                        continue;
                    }
                    let found = self.evidence_search(&json!({"query":facet.terms.join(" "),"terms":facet.terms,"attachments":[{"paperId":source.paper_id,"attachmentKey":source.attachment_key}],"parser":parser,"limit":per_facet * 3 + 2,"sourceChecked":true}))?;
                    let mut list = found["items"].as_array().cloned().unwrap_or_default();
                    body_first(&mut list);
                    lists.push(list);
                }
                let mut cursors = vec![0usize; facets.len()];
                let mut matched: Vec<String> = Vec::new();
                let mut passages: Vec<Value> = Vec::new();
                for _ in 0..per_facet {
                    for (position, facet) in facets.iter().enumerate() {
                        if let Some(candidate) = lists[position].get(cursors[position]) {
                            cursors[position] += 1;
                            if !matched.contains(&facet.id) {
                                matched.push(facet.id.clone());
                            }
                            // A passage already provided for another aspect serves this one too.
                            match passages.iter_mut().find(|known| known["id"] == candidate["id"]) {
                                Some(known) => {
                                    if let Some(list) = known["facets"].as_array_mut().filter(|list| !list.contains(&json!(facet.id))) {
                                        list.push(json!(facet.id));
                                    }
                                }
                                None => {
                                    let mut passage = candidate.clone();
                                    passage["facet"] = json!(facet.id);
                                    passage["facetLabel"] = json!(facet.label);
                                    passage["facets"] = json!([facet.id]);
                                    passages.push(passage);
                                }
                            }
                        }
                    }
                }
                sources[*index].facets_matched = matched;
                retrieved.insert(*index, passages);
            }
        } else {
            // Too many attachments to search aspect by aspect: all aspect terms form one query.
            let mut all_terms = terms.clone();
            for term in facets.iter().flat_map(|facet| facet.terms.iter()) {
                if all_terms.len() < 40 && !all_terms.iter().any(|known| known.eq_ignore_ascii_case(term)) {
                    all_terms.push(term.clone());
                }
            }
            let query = if question.is_empty() { all_terms.join(" ") } else { question.to_string() };
            if !all_terms.is_empty() && per_attachment {
                for index in &fulltext {
                    let source = &sources[*index];
                    let parser = if source.level == "fulltext-mineru" { "mineru" } else { "pdf-text" };
                    let found = self.evidence_search(&json!({"query":query,"terms":all_terms,"attachments":[{"paperId":source.paper_id,"attachmentKey":source.attachment_key}],"parser":parser,"limit":per_paper * 3,"sourceChecked":true}))?;
                    retrieved.insert(*index, found["items"].as_array().cloned().unwrap_or_default());
                }
            } else if !all_terms.is_empty() {
                // Many attachments: ranked queries over batches, then grouped per attachment.
                let lookup: HashMap<(String, String), usize> = fulltext.iter().map(|i| ((sources[*i].paper_id.clone(), sources[*i].attachment_key.clone()), *i)).collect();
                for batch in fulltext.chunks(100) {
                    let scope: Vec<Value> = batch.iter().map(|i| json!({"paperId":sources[*i].paper_id,"attachmentKey":sources[*i].attachment_key})).collect();
                    let found = self.evidence_search(&json!({"query":query,"terms":all_terms,"attachments":scope,"limit":200,"sourceChecked":true}))?;
                    for item in found["items"].as_array().into_iter().flatten() {
                        if let Some(index) = lookup.get(&(text(item, "paperId").to_string(), text(item, "attachmentKey").to_string())) {
                            // A source is read through one parser only, so passages do not repeat.
                            let wanted = if sources[*index].level == "fulltext-mineru" { "mineru" } else { "pdfjs-text" };
                            if text(item, "parserVersion").starts_with(wanted) {
                                retrieved.entry(*index).or_default().push(item.clone());
                            }
                        }
                    }
                }
            }
        }
        let mut per_source: HashMap<usize, Vec<Value>> = HashMap::new();
        let mut equation_candidates: HashMap<usize, Value> = HashMap::new();
        if equations && !per_attachment { warnings.push(json!({"code":"equation-scope-too-wide","message":"附件范围过大，本次只执行文字检索，未逐附件扫描公式候选；请缩小到需要解释的论文或附件。"})); }
        let mut duplicates = 0usize;
        // A passage that lies wholly inside what the user selected adds nothing to it.
        let selected_text: String = selected.iter().map(|item| fold(text(item, "quote"))).collect();
        let covered = |passage: &Value| {
            let folded: Vec<char> = fold(text(passage, "quote")).chars().collect();
            if selected_text.is_empty() || folded.len() < 24 {
                return false;
            }
            let edge = folded.len().min(80);
            let head: String = folded[..edge].iter().collect();
            let tail: String = folded[folded.len() - edge..].iter().collect();
            selected_text.contains(&head) && selected_text.contains(&tail)
        };
        for index in &fulltext {
            let mut passages = retrieved.remove(index).unwrap_or_default();
            if equations && per_attachment {
                let (mut formulas, detected) = self.equation_passages(&sources[*index], &equation_scope)?;
                if detected["detected"] == 0 && equation_scope["sectionPrefix"].is_null() && equation_scope["numbers"].as_array().is_none_or(Vec::is_empty) { formulas.extend(passages); }
                equation_candidates.insert(*index, detected);
                passages = formulas;
            } else { body_first(&mut passages); }
            let found = passages.len();
            passages.retain(|p| !covered(p));
            duplicates += found - passages.len();
            if equations && per_attachment {
                sources[*index].retrieval = if equation_candidates[index]["detected"].as_u64().unwrap_or(0) > 0 { "equation-index-with-neighbours" } else { "equations-not-found-lexical" };
                if equation_candidates[index]["detected"] == 0 {
                    warnings.push(json!({"code":"equations-not-found","paperId":sources[*index].paper_id,"attachmentKey":sources[*index].attachment_key,"message":"当前指定范围没有识别到公式候选；没有改取其他章节或章节开头冒充公式说明材料。"}));
                }
            } else if passages.is_empty() && per_attachment {
                passages = self.structural_passages(&sources[*index], per_paper.min(3))?;
                passages.retain(|p| !covered(p));
                sources[*index].retrieval = if passages.is_empty() { "no-passages" } else { "structure-fallback" };
            } else if passages.is_empty() {
                sources[*index].retrieval = "no-match";
            } else {
                sources[*index].retrieval = "lexical-bm25";
            }
            // Identical text reached twice (overlapping passages) is kept once.
            let found = passages.len();
            let mut unique = HashSet::new();
            passages.retain(|p| unique.insert(if equations { if text(p,"id").is_empty() { text(p,"quote").to_string() } else { text(p,"id").to_string() } } else { fold(text(p, "quote")).chars().take(160).collect::<String>() }));
            duplicates += found - passages.len();
            passages.truncate(per_paper);
            sources[*index].retrieved = passages.len();
            per_source.insert(*index, passages);
        }

        // ---- budget: one passage per source in turn, so every paper gets basic coverage
        let mut items: Vec<Value> = Vec::new();
        let mut omitted: Vec<Value> = Vec::new();
        let mut used = 0usize;
        // What the user selected leads the context and is never traded against retrieval.
        for item in &selected {
            used += text(item, "quote").chars().count() + 200;
            items.push(item.clone());
        }
        let mut reference = 0;
        let mut push_item = |mut item: Value, source: &mut Source, items: &mut Vec<Value>, used: &mut usize, omitted: &mut Vec<Value>| {
            let cost = text(&item, "quote").chars().count() + source.title.chars().count().min(160) + 200;
            if *used + cost > budget {
                source.cut += 1;
                omitted.push(json!({"paperId":source.paper_id,"attachmentKey":source.attachment_key,"reason":"context-budget","section":item["section"],"characters":text(&item, "quote").chars().count()}));
                return;
            }
            reference += 1;
            item["reference"] = json!(format!("E{reference}"));
            item["paperTitle"] = json!(source.title);
            item["doi"] = json!(source.doi);
            item["attachmentLabel"] = json!(source.attachment_label);
            item["level"] = json!(source.level);
            if item["snapshot"].is_null() {item["snapshot"]=source.snapshot.clone();}
            item["sourceSnapshot"]=item["snapshot"].clone();
            item["libraryIdentity"]=source.snapshot["libraryIdentity"].clone();
            *used += cost;
            source.included += 1;
            items.push(item);
        };
        for rank in 0..per_paper {
            for index in 0..sources.len() {
                if let Some(passage) = per_source.get(&index).and_then(|list| list.get(rank)) {
                    push_item(passage.clone(), &mut sources[index], &mut items, &mut used, &mut omitted);
                }
            }
        }
        // Sources without full text contribute their abstract, labelled as such.
        // A paper's abstract is given once, however many of its attachments lack full text.
        let mut abstracts = HashSet::new();
        for source in sources.iter_mut().filter(|s| !sources_only && s.level == "metadata-abstract") {
            if !abstracts.insert(source.paper_id.clone()) {
                continue;
            }
            source.retrieved = 1;
            let item = json!({"paperId":source.paper_id,"attachmentKey":Value::Null,"quote":source.abstract_text,"page":Value::Null,"pageStatus":"metadata-abstract","pageLinkable":false,"kind":"abstract","section":"Abstract (Zotero metadata)","verification":"zotero-metadata"});
            push_item(item, source, &mut items, &mut used, &mut omitted);
        }

        let count = |level: &str| sources.iter().filter(|s| s.level == level).count();
        let with_fulltext = sources.iter().filter(|s| s.level.starts_with("fulltext")).count();
        let without_evidence = if sources_only { count("none") } else { sources.iter().filter(|s| s.included == 0 && s.level != "excluded").count() };
        let mut source_rows: Vec<Value> = Vec::new();
        let facet_ids: Vec<&String> = facets.iter().map(|facet| &facet.id).collect();
        for (index, source) in sources.iter().enumerate() {
            let mut row = source.row();
            if let Some(detected) = equation_candidates.get(&index) {
                let count = detected["detected"].as_u64().unwrap_or(0) as usize;
                let included = items.iter().filter(|item| text(item,"paperId")==source.paper_id && text(item,"attachmentKey")==source.attachment_key && item["retrievalRole"]=="equation").count();
                let neighbours: HashSet<String> = items.iter().filter(|item|text(item,"paperId")==source.paper_id && text(item,"attachmentKey")==source.attachment_key).flat_map(|item|item["neighbours"].as_array().into_iter().flatten()).map(|item|text(item,"id").to_string()).collect();
                let mut coverage = detected.clone();
                coverage["included"] = json!(included);
                coverage["definitionPassages"] = json!(neighbours.len());
                coverage["omitted"] = json!(count.saturating_sub(included));
                coverage["complete"] = json!(included >= count && count > 0);
                row["equationCandidates"] = coverage;
                if included < count { warnings.push(json!({"code":"equation-coverage-partial","paperId":source.paper_id,"attachmentKey":source.attachment_key,"message":format!("指定范围识别了 {count} 个公式候选片段，本次提供 {included} 个；其余受片段或篇幅上限影响，没有作为完整公式解释材料。") })); }
                if detected["missingNumbers"].as_array().is_some_and(|numbers|!numbers.is_empty()) { warnings.push(json!({"code":"equation-numbers-not-found","paperId":source.paper_id,"attachmentKey":source.attachment_key,"numbers":detected["missingNumbers"],"message":"请求的部分公式编号未在指定原文索引中定位，没有按其他公式替代。"})); }
            }
            if sources_only && !source.attachment_key.is_empty() {
                // This is the last read already recorded by the reader, not a new file scan.
                let state = self.attachment_state(&source.paper_id, &source.attachment_key)?;
                row["attachmentSha256"] = state["sha256"].clone();
            }
            if per_attachment && !facets.is_empty() && source.level.starts_with("fulltext") {
                row["facetsMissing"] = json!(facet_ids.iter().filter(|id| !source.facets_matched.contains(**id)).collect::<Vec<_>>());
            }
            source_rows.push(row);
        }
        if let Some(first) = selected.first() {
            // The selection is a source of its own, listed after the sources of the scope; it
            // does not count as retrieved coverage.
            let unknown = first["snapshot"].is_null();
            source_rows.push(json!({"paperId":first["paperId"],"title":first["paperTitle"],"attachmentKey":first["attachmentKey"],"attachmentLabel":"","level":"user-selection","reason":if unknown{"选文没有 PDF 附件身份，来源内容版本和页码关联未知。"}else{""},"cause":if unknown{"selection-source-unverified"}else{""},"retrieval":"user-selection","retrieved":selected.len(),"included":selected.len(),"omitted":0,"candidates":[],"snapshot":first["snapshot"],"sourceSnapshot":first["sourceSnapshot"],"selectionSnapshot":first["selectionSnapshot"],"libraryIdentity":first["libraryIdentity"],"attachmentSha256":first["attachmentSha256"],"verification":first["verification"]}));
        }
        let omitted_sources: Vec<Value> = sources.iter().filter(|s| s.cut > 0).map(|s| json!({"paperId":s.paper_id,"title":s.title,"attachmentKey":if s.attachment_key.is_empty(){Value::Null}else{json!(s.attachment_key)},"attachmentLabel":s.attachment_label,"omitted":s.cut,"included":s.included})).collect();
        // Attachment lists that could not be refreshed: Zotero was not reachable.
        let listing = |origin: &str| sources.iter().filter(|s| s.listing == origin).count();
        let oldest_cache = sources.iter().filter(|s| s.listing == "cache").filter_map(|s| s.listing_cached_at.clone()).min();
        let partial = scope_truncated || !warnings.is_empty() || !omitted.is_empty() || without_evidence > 0 || count("metadata-abstract") > 0 || sources.iter().any(|source|source.snapshot["contentStatus"]=="unverified") || selected.iter().any(|item|item["snapshot"].is_null());
        Ok(json!({
            "items":items,
            "sources":source_rows,
            "scope":{"kind":kind,"note":scope_note,"requested":requested,"considered":sources.len(),"truncated":scope_truncated,"limit":MAX_SOURCES,"indexedOnDemand":prepare && kind != "selection","indexOnDemandLimit":PREPARE_LIMIT},
            "retrieval":{"method":if equations {"equation-index-and-fts5"}else{"fts5-bm25"},"intent":if equations {"equations"}else{"question"},"equationScope":if equations{equation_scope.clone()}else{Value::Null},"terms":terms,"expanded":expanded,"perPaper":per_paper,"perFacet":if facets.is_empty(){Value::Null}else{json!(per_facet)},"facets":facets.iter().map(|facet|json!({"id":facet.id,"label":facet.label,"terms":facet.terms,"expanded":facet.expanded})).collect::<Vec<_>>(),"facetsSearchedSeparately":per_attachment && !facets.is_empty(),"duplicatesDropped":duplicates,"note":if equations {"优先读取指定范围内的索引公式候选及前后定义片段，实际提供数量单独记录；未识别候选时不以章节开头或其他章节冒充公式材料。"}else{"词面检索：问题中的英文词与已知中文术语对应的英文词。没有词面命中时改取各主要章节的开头段落（structure-fallback）；未使用语义向量检索。"}},
            "coverage":{"sources":sources.len(),"fullText":with_fulltext,"fullTextMineru":count("fulltext-mineru"),"fullTextPdfLayer":count("fulltext-pdf-text"),"abstractOnly":count("metadata-abstract"),"excluded":count("excluded"),"unavailable":count("none"),"withoutEvidence":without_evidence,"passages":items.len(),"selection":selected.len()},
            "sourcesOnly":sources_only,
            "omitted":omitted,
            "omittedSources":omitted_sources,
            "zotero":{"attachmentListings":{"live":listing("zotero-local-api"),"cache":listing("cache"),"local":listing("local")},"offline":offline,"reason":unreachable,"oldestCachedAt":oldest_cache},
            "warnings":warnings,
            "characters":used,
            "maxCharacters":budget,
            "partialCoverage":partial,
            "notice":"只依据 items 中的资料回答。snapshot.contentStatus 为 unverified 的 MinerU 摘录尚未证明对应当前 PDF，必须说明解析来源与待核验状态；level 为 metadata-abstract 的条目只是 Zotero 摘要，不代表全文；pageLinkable 为 false 的条目不得给出 PDF 页码链接。没有出现在 items 中的内容不能解释为论文没有报告。"
        }))
    }

    fn equation_passages(&self, source: &Source, scope: &Value) -> CoreResult<(Vec<Value>, Value)> {
        let passages = self.passages_of(&source.paper_id, &source.attachment_key, if source.level == "fulltext-mineru" { "mineru" } else { "pdf-text" })?;
        let relevant = |passage: &Value| !matches!(text(passage,"kind"),"reference"|"footnote"|"figure");
        let mathematical = |passage: &Value| passage["kind"]=="equation" || crate::fulltext::latex_spans(text(passage,"quote")).iter().any(|formula| ["=","\\frac","\\sum","\\int","\\partial","\\operatorname","\\prod"].iter().any(|operator|formula.contains(operator)));
        let all: Vec<usize> = passages.iter().enumerate().filter(|(_,passage)| relevant(passage) && mathematical(passage)).map(|(index,_)| index).collect();
        let prefix = text(scope,"sectionPrefix");
        let in_section = |passage: &Value| prefix.is_empty() || section_matches(text(passage,"section"),prefix);
        let numbers = scope["numbers"].as_array().cloned().unwrap_or_default();
        let numbered = |passage: &Value, number: u64| {
            let raw = format!("{} {}",text(passage,"quote"),text(passage,"parserText"));
            [format!("\\tag{{{number}}}"),format!("({number})"),format!("（{number}）")].iter().any(|tag| raw.contains(tag))
        };
        let indices: Vec<usize> = all.iter().copied().filter(|index| in_section(&passages[*index]) && (numbers.is_empty() || numbers.iter().filter_map(Value::as_u64).any(|number|numbered(&passages[*index],number)))).collect();
        let out = indices.iter().map(|index| {
            let mut passage = passages[*index].clone();
            // Consecutive formulas can share definitions after the group. Stay in this
            // section and keep the search local rather than borrowing another chapter.
            let nearest_text = |backward: bool| {
                for distance in 1..=6 {
                    let adjacent = if backward { index.checked_sub(distance) } else { index.checked_add(distance) };
                    let Some(part) = adjacent.and_then(|adjacent| passages.get(adjacent)) else { break };
                    if part["sectionId"] != passage["sectionId"] || part["section"] != passage["section"] || !in_section(part) { break; }
                    if relevant(part) && part["kind"] != "equation" && text(part,"quote").trim().chars().count() >= 24 {
                        return Some(part.clone());
                    }
                }
                None
            };
            let previous = nearest_text(true);
            let next = nearest_text(false);
            let mut parts = Vec::new();
            if let Some(previous) = previous { parts.push(previous); }
            let mut neighbours = parts.clone();
            parts.push(passage.clone());
            if let Some(next) = next { parts.push(next.clone()); neighbours.push(next); }
            passage["equationQuote"] = passage["quote"].clone();
            passage["equationPage"] = passage["page"].clone();
            passage["equationPageLinkable"] = passage["pageLinkable"].clone();
            passage["equationPageStatus"] = passage["pageStatus"].clone();
            passage["quote"] = json!(parts.iter().map(|part|text(part,"quote")).collect::<Vec<_>>().join("\n\n"));
            if parts.iter().any(|part| part["page"]!=passage["page"] || part["pageLinkable"]!=true) { passage["page"]=Value::Null; passage["pageLinkable"]=json!(false); passage["pageStatus"]=json!("equation-neighbourhood-pages-unverified"); }
            passage["neighbours"] = json!(neighbours);
            passage["parts"] = json!(parts);
            passage["retrievalRole"] = json!("equation");
            passage
        }).collect();
        let missing: Vec<Value> = numbers.iter().filter(|number| !indices.iter().any(|index|number.as_u64().is_some_and(|number|numbered(&passages[*index],number)))).cloned().collect();
        Ok((out,json!({"detected":indices.len(),"documentDetected":all.len(),"sectionPrefix":scope["sectionPrefix"],"numbers":numbers,"missingNumbers":missing,"scope":"indexed-formula-candidates"})))
    }

    /// A budgeted reading of one attachment, organised by section, for summarising tasks.
    /// With `includeParts` every section also lists its text page by page, so a reader of
    /// the result can cite the page a statement stands on instead of the whole section.
    /// `sectionIds` / `roles` read only the chosen sections and give them the whole budget:
    /// a long paper is read as an overview first and in depth where it is needed.
    pub(crate) fn context_document(&self, args: &Value) -> CoreResult<Value> {
        self.context_document_reading(args, false)
    }

    /// Internal summary planning reads the indexed document before allocating each
    /// model request's budget. It must not inherit the overview's head-only sampling.
    pub(crate) fn context_document_complete(&self, args: &Value) -> CoreResult<Value> {
        self.context_document_reading(args, true)
    }

    fn context_document_reading(&self, args: &Value, complete_reading: bool) -> CoreResult<Value> {
        let budget = args["maxCharacters"].as_u64().unwrap_or(40_000).clamp(2_000, 200_000) as usize;
        let want_parts = args["includeParts"] == true;
        let names = |key: &str| args[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<HashSet<String>>();
        let (wanted_ids, wanted_roles) = (names("sectionIds"), names("roles"));
        let chosen = !wanted_ids.is_empty() || !wanted_roles.is_empty();
        let unreachable = if text(args, "paperId").starts_with("local-pdf-") { None } else { self.zotero_unreachable() };
        let source = self.context_source(text(args, "paperId"), text(args, "attachmentKey"), &SourceOptions { excluded: &HashSet::new(), choices: &HashMap::new(), prepare: true, offline: unreachable.is_some(), library_error: unreachable.as_deref().filter(|error| zotero::is_library_mismatch(error)), include_context_excluded: true, allow_unverified_parse: args["allowUnverifiedParse"]==true });
        let base = json!({"paperId":source.paper_id,"title":source.title,"doi":source.doi,"attachmentKey":if source.attachment_key.is_empty(){Value::Null}else{json!(source.attachment_key)},"attachmentLabel":source.attachment_label,"attachmentChosenBy":if source.chosen_by.is_empty(){Value::Null}else{json!(source.chosen_by)},"level":source.level,"reason":source.reason,"cause":source.cause,"listing":if source.listing.is_empty(){Value::Null}else{json!(source.listing)},"listingCachedAt":source.listing_cached_at,"maxCharacters":budget,"snapshot":source.snapshot,"sourceSnapshot":source.snapshot,"libraryIdentity":source.snapshot["libraryIdentity"]});
        let with = |extra: Value| {
            let mut out = base.clone();
            for (key, value) in extra.as_object().into_iter().flatten() {
                out[key] = value.clone();
            }
            out
        };
        if !source.level.starts_with("fulltext") {
            return Ok(with(json!({"sections":[],"abstract":source.abstract_text,"characters":source.abstract_text.chars().count(),"totalCharacters":0,"truncated":false,"candidates":source.candidates,"notice":if source.level=="metadata-abstract"{"没有可用全文，只有 Zotero 摘要。基于它的内容必须标明为摘要级，不能当作全文总结。"}else{"没有可用全文，也没有摘要。"}})));
        }
        let mineru = source.level == "fulltext-mineru";
        let passages = self.passages_of(&source.paper_id, &source.attachment_key, if mineru { "mineru" } else { "pdf-text" })?;
        // Consecutive passages with the same heading form a section; text-layer passages
        // have no headings and are grouped by page.
        struct Section {
            id: String,
            heading: String,
            role: &'static str,
            weight: usize,
            passages: Vec<Value>,
            total: usize,
        }
        let mut sections: Vec<Section> = Vec::new();
        let mut figures = Vec::new();
        let mut references = 0usize;
        let mut footnotes = 0usize;
        for passage in passages {
            let kind = text(&passage, "kind").to_string();
            if kind == "reference" || kind == "footnote" {
                if kind == "reference" { references += 1; } else { footnotes += 1; }
                continue;
            }
            if kind == "figure" {
                if complete_reading || figures.len() < 60 {
                    let caption = if complete_reading { text(&passage, "quote").to_string() } else { text(&passage, "quote").chars().take(400).collect::<String>() };
                    figures.push(json!({"caption":caption,"page":passage["page"],"pageStatus":passage["pageStatus"],"pageLinkable":passage["pageLinkable"],"section":passage["section"]}));
                }
                continue;
            }
            let (id, heading) = if mineru {
                (text(&passage, "sectionId").to_string(), text(&passage, "section").to_string())
            } else {
                let page = passage["page"].as_i64().unwrap_or(0);
                (format!("page-{page}"), format!("第 {page} 页"))
            };
            let length = text(&passage, "quote").chars().count();
            match sections.last_mut() {
                Some(last) if last.id == id && last.heading == heading => {
                    last.total += length;
                    last.passages.push(passage);
                }
                _ => {
                    let (role, weight) = if mineru { section_role(&heading) } else { ("page", 2) };
                    sections.push(Section { id, heading, role, weight, passages: vec![passage], total: length });
                }
            }
        }
        // Back matter (references, declarations) is not part of what there is to read.
        let document_total: usize = sections.iter().filter(|s| s.weight > 0).map(|s| s.total).sum();
        let mut not_requested: HashSet<usize> = HashSet::new();
        if chosen {
            for (index, section) in sections.iter_mut().enumerate() {
                let by_id = wanted_ids.contains(&section.id);
                if !by_id && !wanted_roles.contains(section.role) {
                    if section.weight > 0 {
                        not_requested.insert(index);
                    }
                    section.weight = 0;
                } else if section.weight == 0 && by_id {
                    // Asked for by name, back matter is read like any other section.
                    section.weight = 1;
                }
            }
        }
        let total: usize = sections.iter().filter(|s| s.weight > 0).map(|s| s.total).sum();
        // Share the budget by section weight; what short sections leave over is handed on.
        let mut share: Vec<usize> = if complete_reading {
            sections.iter().map(|section| if section.weight > 0 { section.total } else { 0 }).collect()
        } else {
            vec![0; sections.len()]
        };
        let mut remaining = budget;
        for _ in 0..3 {
            let open: Vec<usize> = (0..sections.len()).filter(|i| sections[*i].weight > 0 && share[*i] < sections[*i].total).collect();
            let weights: usize = open.iter().map(|i| sections[*i].weight).sum();
            if open.is_empty() || weights == 0 || remaining == 0 {
                break;
            }
            let pool = remaining;
            for index in open {
                let grant = (pool * sections[index].weight / weights).min(sections[index].total - share[index]);
                share[index] += grant;
                remaining -= grant.min(remaining);
            }
        }
        let mut used = 0;
        let mut truncated = false;
        let mut linkable = 0;
        let mut out_sections = Vec::new();
        for (index, section) in sections.iter().enumerate() {
            if section.weight == 0 {
                out_sections.push(json!({"sectionId":section.id,"heading":section.heading,"role":section.role,"included":false,"characters":0,"totalCharacters":section.total,"reason":if not_requested.contains(&index){"not-requested"}else{"back-matter"}}));
                continue;
            }
            let mut body = String::new();
            let mut pages: Vec<i64> = Vec::new();
            let mut formulas: Vec<Value> = Vec::new();
            let mut parts: Vec<Value> = Vec::new();
            let mut taken = 0;
            let mut all_verified = true;
            for passage in &section.passages {
                let quote = text(passage, "quote");
                let length = quote.chars().count();
                if taken > 0 && taken + length > share[index] {
                    break;
                }
                let cut: String = if length > share[index] && taken == 0 { quote.chars().take(share[index].max(200)).collect() } else { quote.to_string() };
                if !body.is_empty() {
                    body.push_str("\n\n");
                }
                body.push_str(&cut);
                taken += cut.chars().count();
                if let Some(page) = passage["page"].as_i64() {
                    if !pages.contains(&page) {
                        pages.push(page);
                    }
                }
                all_verified &= passage["pageLinkable"] == true;
                for formula in passage["formulas"].as_array().into_iter().flatten() {
                    if formulas.len() < 12 && !formulas.contains(formula) {
                        formulas.push(formula.clone());
                    }
                }
                if want_parts {
                    // Consecutive passages on the same page, trusted alike, form one part.
                    match parts.last_mut().filter(|last| last["page"] == passage["page"] && last["pageLinkable"] == passage["pageLinkable"] && last["pageStatus"] == passage["pageStatus"]) {
                        Some(last) => last["text"] = json!(format!("{}\n\n{cut}", text(last, "text"))),
                        None => parts.push(json!({"page":passage["page"],"parserPage":passage["parserPage"],"pageStatus":passage["pageStatus"],"pageLinkable":passage["pageLinkable"],"text":cut})),
                    }
                }
            }
            let complete = taken >= section.total;
            truncated |= !complete;
            used += taken;
            if all_verified && !pages.is_empty() {
                linkable += 1;
            }
            let mut out = json!({"sectionId":section.id,"heading":section.heading,"role":section.role,"included":taken>0,"text":body,"pages":pages,"pagesLinkable":all_verified && !pages.is_empty(),"formulas":formulas,"characters":taken,"totalCharacters":section.total,"complete":complete,"sourceSnapshot":source.snapshot});
            if want_parts {
                for part in &mut parts {
                    part["characters"] = json!(text(part, "text").chars().count());
                }
                out["parts"] = json!(parts);
            }
            out_sections.push(out);
        }
        let index_state = self.mineru_index_state(&source.paper_id, &source.attachment_key);
        let fingerprint = if mineru { index_state["fingerprint"].clone() } else { source.index["fingerprint"].clone() };
        let indexed_at = if mineru { index_state["indexedAt"].clone() } else { source.index["indexedAt"].clone() };
        Ok(with(json!({"sections":out_sections,"figures":figures,"abstract":source.abstract_text,"characters":used,"totalCharacters":total,"documentCharacters":document_total,"chosenSections":chosen,"truncated":truncated,"sectionsWithLinkablePages":linkable,"excludedPassages":{"references":references,"footnotes":footnotes},"index":{"fingerprint":fingerprint,"indexedAt":indexed_at,"pageMapping":index_state["pageMapping"],"parser":source.index["parser"],"chunks":source.index["chunks"],"indexRevision":source.index["indexRevision"],"parsedAt":source.index["parsedAt"],"matchedBy":source.index["matchedBy"],"pageStatus":source.index["pageStatus"]},"notice":"按正文范围分配篇幅；参考文献条目与脚注单独计为未纳入。complete 为 false 的读取分组只提供了部分正文；pagesLinkable 为 false 的分组页码未与当前 PDF 核验，不得写成页码链接。"})))
    }

    /// All indexed passages of one attachment in document order.
    pub(crate) fn passages_of(&self, paper_id: &str, attachment_key: &str, parser: &str) -> CoreResult<Vec<Value>> {
        let pattern = if parser == "mineru" { "mineru%" } else { "pdfjs-text" };
        let rows: Vec<Value> = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let mut stmt = db.prepare("SELECT id,paper_id,text,page,source,section,parser_version,attachment_key,kind,section_id,block_index,raw,fingerprint,quote_source FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version LIKE ?3 ORDER BY block_index").map_err(|e| err("原文片段", e))?;
            let mapped = stmt.query_map(params![paper_id, attachment_key, pattern], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"paperId":r.get::<_,String>(1)?,"text":r.get::<_,String>(2)?,"page":r.get::<_,Option<i64>>(3)?,"source":r.get::<_,String>(4)?,"section":r.get::<_,String>(5)?,"parserVersion":r.get::<_,String>(6)?,"attachmentKey":r.get::<_,String>(7)?,"kind":r.get::<_,String>(8)?,"sectionId":r.get::<_,String>(9)?,"blockIndex":r.get::<_,Option<i64>>(10)?,"raw":r.get::<_,Option<String>>(11)?,"fingerprint":r.get::<_,String>(12)?,"quoteSource":r.get::<_,String>(13)?}))
            }).map_err(|e| err("原文片段", e))?;
            mapped.flatten().collect()
        };
        let mut trust = HashMap::new();
        Ok(rows.into_iter().map(|row| self.passage(row, &mut trust)).collect())
    }
}
