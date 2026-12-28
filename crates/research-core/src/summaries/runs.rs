//! Preparing, running and recording summaries.
//!
//! For each paper Core reports a source-based call plan (`summaries.prepare`), then
//! snapshots bounded requests from the chosen attachment (`summaries.run.start`).
//! The caller asks the model and reports each answer (`summaries.run.record`). A run keeps
//! every step with its state, failure reason, model and the evidence it was given, so a
//! failed step can be retried alone. A run whose steps are all done becomes a new version.

use super::{level_label, new_id, paper_brief, templates};
use crate::{attachments, err, hash, now, text, zotero, Core, CoreResult};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

#[path = "planning.rs"]
mod planning;

/// Attachment listings this recent are reused, so a batch does not ask Zotero per step.
const LISTING_AGE: Duration = Duration::from_secs(30 * 60);
const MAX_TARGETS: usize = 2000;
const PREPARE_BATCH: usize = 100;
/// The agent runtime refuses a context above 1 MB; stay clearly below it.
const MAX_CONTEXT_BYTES: usize = 900 * 1024;
const MAX_ANSWER_CHARS: usize = 400_000;
const ABSTRACT_CHARS: usize = 6_000;

struct Options {
    template_id: String,
    regenerate: bool,
    allow_abstract: bool,
    /// "auto", "original" or "translation"
    scope: String,
}

fn or_missing(value: &str) -> String {
    match value.trim() {
        "" => "（未提供）".to_string(),
        value => value.to_string(),
    }
}

/// The text `{{evidence}}` stands for: which passages accompany the request. The passages
/// themselves travel as structured evidence, never inside the prompt.
fn manifest(evidence: &Value, references: &[String], focused: bool, fallback: bool) -> String {
    let source = &evidence["source"];
    let mut out = format!("随本请求附带的文献证据共 {} 条，来源等级：{}", references.len(), level_label(text(evidence, "level")));
    if !text(source, "attachmentKey").is_empty() {
        let name = [text(source, "attachmentFilename"), text(source, "attachmentLabel")].into_iter().find(|n| !n.is_empty()).unwrap_or("附件");
        out.push_str(&format!("；附件：{name}"));
    }
    out.push_str("。证据正文在本请求的结构化数据中；下列编号用于溯源，正文仅在关键数据处简洁提示出处：\n");
    for item in evidence["items"].as_array().into_iter().flatten().filter(|i| references.iter().any(|r| r == text(i, "reference"))) {
        let mut line = format!("- {} · {}", text(item, "reference"), text(item, "section"));
        if item["complete"] == false {
            line.push_str("（本步骤提供部分正文；具体连续范围见证据数据）");
        }
        // Only pages checked against the current PDF are named; a parser's own page is not.
        // Text-layer sections are pages already and say so in their heading.
        if item["pageLinkable"] == true && item["role"] != "page" {
            let pages: Vec<String> = item["pages"].as_array().into_iter().flatten().filter_map(Value::as_i64).map(|p| p.to_string()).collect();
            if !pages.is_empty() {
                line.push_str(&format!("，第 {} 页", pages.join("、")));
            }
        }
        out.push_str(&line);
        out.push('\n');
    }
    if fallback {
        out.push_str("（这一步指定的章节类型在这份文献中没有识别到，因此读取全部可用正文范围。）\n");
    } else if focused {
        out.push_str("（这一步只提供与其任务相关的正文范围，其他范围在其余步骤或覆盖记录中说明。）\n");
    }
    if evidence["truncated"] == true && text(evidence, "level") != "metadata-abstract" {
        out.push_str("（本步骤提供部分正文范围，未提供的内容不能推断。连续分块位置见证据数据。）\n");
        let unread: Vec<&str> = evidence["omitted"].as_array().into_iter().flatten().filter(|o| o["reason"] == "context-budget").map(|o| text(o, "section")).collect();
        if !unread.is_empty() {
            out.push_str(&format!("（因篇幅没有提供的正文片段共 {} 个：{}{}。）\n", unread.len(), unread.iter().take(8).copied().collect::<Vec<_>>().join("、"), if unread.len() > 8 { " 等" } else { "" }));
        }
    }
    out.trim_end().to_string()
}

/// Keep factual boundaries without turning the reading text into an audit log. The
/// structured context and stored coverage carry the detailed provenance.
fn stage_rules(evidence: &Value, language: &str, staged: bool) -> String {
    let coverage = match text(evidence, "level") {
        "metadata-abstract" => "5. 本次只有文献库中的摘要。只概括摘要支持的内容，不补写方法细节、实验设置或数值。来源提示由工作站显示；缺少的信息仅在影响理解时简短说明。",
        _ if evidence["truncated"] == true => "5. 本次提供的是按篇幅预算选择的正文范围，详细覆盖记录由工作站显示。未提供的内容不能推断；影响方法或结果解释的缺口在相关位置简短说明。",
        _ => "5. 只解释本请求列出的正文范围；其他部分可能在后续步骤提供。当前范围没有涉及某项信息，不代表论文没有报告。不要重复列举覆盖记录。",
    };
    let heading = if staged { "这一步的标题由工作站添加，正文不要以标题开头。" } else { "" };
    [
        "【写作与证据规则】（由工作站附加，与上文冲突时以这里为准）",
        "1. 只依据随本请求提供的文献证据（编号 E1、E2……）和上文给出的题录信息作答，不要用你对这篇文献的记忆或其他外部知识补充事实。",
        "2. 用自然、连贯的中文解释论文，先讲核心内容，再展开方法与结果。读者有领域通用基础，但缺少这个小方向的背景。不要逐段附加内容类型标签或堆砌证据编号；关键数据可用简洁的出处提示。作者结论、你的综合判断和建议在措辞上分清；建议集中放在单独的小节。",
        "3. 不得捏造或改写实验数据、数值、单位、公式、方法名称、数据集名称和结论。数值与单位按证据原样转写，公式保持 LaTeX 原样。",
        "4. 只引用实际提供的证据编号。只使用已经与当前 PDF 核对并提供入口的物理页码，其余按实际章节定位。",
        "正文只写论文总结与分析。不要把来源等级、附件名称或标识、覆盖记录、模型、模板和生成时间作为正文前缀；这些信息由工作站在来源与生成记录中独立显示。重要证据缺口仍在相关结论处说明。",
        coverage,
        &format!("6. 使用{language}输出，格式为 Markdown。{heading}"),
    ]
    .join("\n")
}

fn merge_rules(evidence: &Value, language: &str) -> String {
    let coverage = match text(evidence, "level") {
        "metadata-abstract" => "4. 各阶段只有摘要。只概括摘要支持的内容，不写出暗示已经阅读全文的方法细节或实验结论。",
        _ if evidence["truncated"] == true => "4. 各阶段有未覆盖的正文。保留会影响主要结论的具体信息缺口，完整覆盖记录由工作站显示。",
        _ => "4. 阶段结果中明确的信息缺口保持准确，不推断为论文没有报告，也不凭空补全。",
    };
    [
        "【整合规则】（由工作站附加，与上文冲突时以这里为准）",
        "1. 只整合上面各阶段的结果，不新增其中没有的事实、数据、公式、方法名称或结论。",
        "2. 写成结构清楚、适合阅读的 Markdown。去掉重复说明与逐段内容标签，保留关键数值的简洁出处。作者结论与自己的建议分开表达。",
        "正文保留所选模板的章节结构，只写论文总结与分析。来源等级、附件名称或标识、覆盖记录、模型、模板和生成时间由工作站独立显示，不写入正文前缀。",
        "3. 阶段结果之间有出入时并列指出，不要自行取舍或补全。",
        coverage,
        &format!("5. 使用{language}输出，格式为 Markdown。"),
    ]
    .join("\n")
}

/// The evidence one step receives: the sections its `focus` names, or everything.
/// Body sections that could not be placed (`other`) go to both the method and the results
/// stages, so that a section named after its technique is not lost to either.
/// Returns the context for the model, the references in it and whether the focus found
/// nothing in this document (in which case the step reads everything).
fn step_context(evidence: &Value, focus: &[String]) -> CoreResult<(Value, Vec<String>, bool)> {
    let all: Vec<&Value> = evidence["items"].as_array().into_iter().flatten().collect();
    let body = focus.iter().any(|f| f == "method" || f == "results");
    let wanted = |item: &Value| {
        let role = text(item, "role");
        focus.iter().any(|f| f == role) || (role == "other" && body) || (role == "figures" && focus.iter().any(|f| f == "results"))
    };
    let mut chosen: Vec<&Value> = if focus.is_empty() { all.clone() } else { all.iter().copied().filter(|i| wanted(i)).collect() };
    let fallback = !focus.is_empty() && !chosen.iter().any(|i| text(i, "role") != "figures");
    if fallback {
        chosen = all.clone();
    }
    let references: Vec<String> = chosen.iter().map(|i| text(i, "reference").to_string()).collect();
    let characters: usize = chosen.iter().map(|i| text(i, "quote").chars().count()).sum();
    let source = &evidence["source"];
    let level = text(evidence, "level");
    let mut omitted = evidence["omitted"].as_array().cloned().unwrap_or_default();
    for item in all.iter().filter(|i| !references.iter().any(|r| r == text(i, "reference"))) {
        omitted.push(json!({"paperId":source["paperId"],"attachmentKey":item["attachmentKey"],"section":item["section"],"reason":"not-in-step-focus"}));
    }
    let abstract_only = level == "metadata-abstract";
    let notice = if abstract_only {
        "以下资料只有文献库中的摘要。内容应准确说明仅依据摘要，不暗示已经阅读全文。"
    } else {
        "以下资料为当前论文附件的章节原文，关键事实可用所附证据编号注明。只提供开头的章节按实际范围解释；只使用已经与当前 PDF 核对的页码。尚未提供的内容不能解释为论文没有报告。"
    };
    let attachment = match text(source, "attachmentKey") {
        "" => Value::Null,
        key => json!(key),
    };
    let context = json!({
        "items":chosen,
        "sources":[{"paperId":source["paperId"],"title":source["title"],"doi":source["doi"],"attachmentKey":attachment,"attachmentLabel":source["attachmentLabel"],"level":level,"reason":source["reason"],"retrieval":"document-sections","included":chosen.len(),"snapshot":source["snapshot"],"sourceSnapshot":source["sourceSnapshot"],"libraryIdentity":source["libraryIdentity"]}],
        "scope":{"kind":"summary","note":"一篇文献的按章节读取"},
        "coverage":{"sources":1,"fullText":usize::from(level.starts_with("fulltext")),"fullTextMineru":usize::from(level=="fulltext-mineru"),"fullTextPdfLayer":usize::from(level=="fulltext-pdf-text"),"abstractOnly":usize::from(abstract_only),"excluded":0,"unavailable":0,"withoutEvidence":0,"passages":chosen.len(),"truncated":evidence["truncated"]},
        "omitted":omitted,
        "warnings":[],
        "characters":characters,
        "maxCharacters":evidence["maxCharacters"],
        "partialCoverage":evidence["truncated"] == true || !level.starts_with("fulltext"),
        "notice":notice,
    });
    if serde_json::to_string(&context).map(|encoded| encoded.len()).unwrap_or(usize::MAX) > MAX_CONTEXT_BYTES {
        return Err("AI总结：这一步的证据超过 900KB，上下文过长。请在模板中调低证据篇幅上限，或为阶段限定章节范围。".into());
    }
    Ok((context, references, fallback))
}

fn focus_of(step: &Value) -> Vec<String> {
    step["focus"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

/// Shares a character budget among sections: the main text first, the sections marked
/// `late` (appendices) with what is left. Within each group short sections stay whole and
/// only the longest are shortened, all to the same length.
pub(super) fn fit(lengths: &[usize], late: &[bool], budget: usize) -> Vec<usize> {
    let mut shares = vec![0; lengths.len()];
    let mut remaining = budget;
    for group in [false, true] {
        let members: Vec<usize> = (0..lengths.len()).filter(|index| late[*index] == group).collect();
        let total: usize = members.iter().map(|index| lengths[*index]).sum();
        if total <= remaining {
            for index in &members {
                shares[*index] = lengths[*index];
            }
            remaining -= total;
            continue;
        }
        let mut sorted: Vec<usize> = members.iter().map(|index| lengths[*index]).collect();
        sorted.sort_unstable();
        let mut left = remaining;
        let mut cap = usize::MAX;
        for (position, length) in sorted.iter().enumerate() {
            let even = left / (sorted.len() - position);
            if *length <= even {
                left -= length;
            } else {
                cap = even;
                break;
            }
        }
        for index in &members {
            shares[*index] = lengths[*index].min(cap);
        }
        remaining = 0;
    }
    shares
}
/// The beginning of a section within `share` characters: whole paragraphs, then the start of
/// the next one up to the end of a sentence. A section that gets a share always keeps at
/// least the start of its first paragraph.
fn cut(body: &str, share: usize) -> String {
    if body.chars().count() <= share {
        return body.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for paragraph in body.split("\n\n") {
        let gap = if out.is_empty() { 0 } else { 2 };
        let length = paragraph.chars().count() + gap;
        if used + length <= share {
            if gap > 0 {
                out.push_str("\n\n");
            }
            out.push_str(paragraph);
            used += length;
            continue;
        }
        let room = if out.is_empty() { share.max(200) } else { share.saturating_sub(used + gap) };
        if room >= 300 || out.is_empty() {
            let piece: Vec<char> = paragraph.chars().take(room).collect();
            let ends_sentence = |index: usize| match piece[index] {
                '。' | '！' | '？' | '；' | '\n' => true,
                '.' | '!' | '?' | ';' => piece.get(index + 1).is_none_or(|next| next.is_whitespace()),
                _ => false,
            };
            let end = (piece.len() / 3..piece.len()).rev().find(|index| ends_sentence(*index)).map(|index| index + 1).unwrap_or(piece.len());
            if gap > 0 {
                out.push_str("\n\n");
            }
            out.extend(&piece[..end]);
        }
        break;
    }
    out
}

enum Numbering {
    /// `2.` → [2], `2.3.1.` → [2, 3, 1]
    Main(Vec<u32>),
    /// `Appendix B`, `A.1.`
    Appendix,
    None,
}
fn numbering(heading: &str) -> Numbering {
    let trimmed = heading.trim_start();
    let lower = trimmed.to_lowercase();
    if ["appendix", "supplementary", "附录"].iter().any(|word| lower.starts_with(word)) {
        return Numbering::Appendix;
    }
    let mut chars = trimmed.chars();
    if let (Some(letter), Some('.'), Some(digit)) = (chars.next(), chars.next(), chars.next()) {
        if letter.is_ascii_uppercase() && digit.is_ascii_digit() {
            return Numbering::Appendix;
        }
    }
    let token = trimmed.split_whitespace().next().unwrap_or("").trim_end_matches('.');
    let numeric = !token.is_empty() && token.split('.').all(|part| (1..=3).contains(&part.len()) && part.chars().all(|c| c.is_ascii_digit()));
    if numeric && trimmed.len() > token.len() {
        let parts: Vec<u32> = token.split('.').filter_map(|part| part.parse().ok()).collect();
        if parts.first().is_some_and(|first| (1..=40).contains(first)) {
            return Numbering::Main(parts);
        }
    }
    Numbering::None
}
/// What a heading says about its section by itself; empty when it says nothing.
fn heading_role(heading: &str) -> &'static str {
    let lower = heading.to_lowercase();
    // Some publishers letter-space headings: "a b s t r a c t".
    let words: Vec<&str> = lower.split_whitespace().collect();
    let squeezed = if words.len() > 3 && words.iter().all(|word| word.chars().count() == 1) { words.concat() } else { lower.clone() };
    let has = |keywords: &[&str]| keywords.iter().any(|keyword| squeezed.contains(keyword));
    if has(&["reference", "bibliograph", "acknowledg", "declaration", "credit author", "data availability", "funding", "competing interest", "conflict of interest", "参考文献", "致谢"]) {
        "back-matter"
    } else if has(&["appendix", "supplementary", "附录"]) {
        "appendix"
    } else if has(&["abstract", "highlights", "keywords", "摘要", "关键词"]) {
        "abstract"
    } else if has(&["introduction", "background", "motivation", "related work", "literature review", "引言", "绪论", "背景", "相关工作"]) {
        "introduction"
    } else if has(&["conclusion", "concluding", "summary", "future work", "limitation", "outlook", "结论", "总结", "展望", "局限"]) {
        "conclusion"
    } else if has(&["result", "experiment", "validation", "verification", "evaluation", "case study", "application", "benchmark", "discussion", "performance", "结果", "实验", "验证", "讨论", "算例"]) {
        "results"
    } else if has(&["method", "model", "framework", "approach", "formulation", "theory", "algorithm", "方法", "模型", "理论", "算法"]) {
        "method"
    } else {
        ""
    }
}
/// The part each section plays, judged from the outline of the whole document and not from
/// one heading alone. `headings` are the sections that have text, in order; `outline` is
/// every heading of the document, including parents such as "1. Introduction" that have no
/// text of their own. A numbered section takes the role of its top-level section; an
/// unnumbered one (a table caption parsed as a heading) stays with the section around it;
/// the first numbered section introduces and the last concludes when no heading says so.
/// Sections that cannot be placed are `other`: body text that may be method or results.
pub(super) fn section_roles(headings: &[String], outline: &[String]) -> Vec<&'static str> {
    let mut tops: std::collections::HashMap<u32, &'static str> = std::collections::HashMap::new();
    let mut numbers: Vec<u32> = Vec::new();
    let mut named: HashSet<&'static str> = HashSet::new();
    for heading in outline.iter().chain(headings.iter()) {
        let own = heading_role(heading);
        named.insert(own);
        if let Numbering::Main(parts) = numbering(heading) {
            if !numbers.contains(&parts[0]) {
                numbers.push(parts[0]);
            }
            if parts.len() == 1 && !own.is_empty() {
                tops.insert(parts[0], own);
            }
        }
    }
    if numbers.len() >= 3 {
        if let (Some(first), Some(last)) = (numbers.iter().min(), numbers.iter().max()) {
            if !named.contains("introduction") {
                tops.entry(*first).or_insert("introduction");
            }
            if !named.contains("conclusion") {
                tops.entry(*last).or_insert("conclusion");
            }
        }
    }
    let mut roles = Vec::new();
    let mut current: Option<u32> = None;
    let mut in_appendix = false;
    let mut structured = false;
    let mut carried = "";
    for heading in headings {
        let own = heading_role(heading);
        let role = match numbering(heading) {
            _ if own == "back-matter" => own,
            Numbering::Appendix => {
                in_appendix = true;
                "appendix"
            }
            Numbering::Main(parts) => {
                in_appendix = false;
                structured = true;
                current = Some(parts[0]);
                tops.get(&parts[0]).copied().unwrap_or(own)
            }
            Numbering::None if !own.is_empty() => {
                if own != "abstract" && current.is_none() {
                    structured = true;
                    carried = own;
                }
                own
            }
            Numbering::None if in_appendix => "appendix",
            Numbering::None => match current {
                Some(top) => tops.get(&top).copied().unwrap_or(""),
                // The title block before the first section belongs with the abstract.
                None if !structured => "abstract",
                None => carried,
            },
        };
        roles.push(if role.is_empty() { "other" } else { role });
    }
    roles
}

/// A run without the evidence snapshot, with counts for display.
fn run_view(run: &Value) -> Value {
    let mut out = run.clone();
    if let Some(map) = out.as_object_mut() {
        map.remove("evidence");
    }
    for step in out["steps"].as_array_mut().into_iter().flatten() {
        if let Some(map) = step.as_object_mut() { map.remove("context"); }
    }
    let steps = run["steps"].as_array().cloned().unwrap_or_default();
    let count = |status: &str| steps.iter().filter(|s| s["status"] == status).count();
    out["stepsTotal"] = json!(steps.len());
    out["stepsDone"] = json!(count("done"));
    out["stepsFailed"] = json!(count("failed"));
    out["stepsCancelled"] = json!(count("cancelled"));
    out
}

/// Which step is handed out next: stages in order, then the merge once every stage is done.
fn next_step(run: &Value) -> Option<usize> {
    let steps = run["steps"].as_array()?;
    if let Some(index) = steps.iter().position(|s| s["kind"] == "stage" && s["status"] == "pending") {
        return Some(index);
    }
    if steps.iter().filter(|s| s["kind"] == "stage").all(|s| s["status"] == "done") {
        return steps.iter().position(|s| s["kind"] == "merge" && s["status"] == "pending");
    }
    None
}

fn sample_paper() -> Value {
    json!({"id":"sample","title":"（示例）复合材料层合板失效的概率预测","authors":["张三","Li Si"],"year":2025,"venue":"（示例期刊）","doi":"10.0000/example","abstract":"（示例摘要）本文提出一种用于层合板失效预测的概率方法……"})
}
fn sample_evidence(budget: u64) -> Value {
    let item = |reference: &str, section: &str, role: &str, complete: bool| json!({"reference":reference,"paperId":"sample","paperTitle":"（示例）","attachmentKey":"SAMPLE01","quote":"（示例证据）","page":Value::Null,"pageStatus":"unknown","pageLinkable":false,"section":section,"role":role,"level":"fulltext-mineru","complete":complete,"kind":"section"});
    json!({
        "level":"fulltext-mineru","sample":true,
        "items":[item("E1", "Abstract", "abstract", true), item("E2", "1. Introduction", "introduction", true), item("E3", "2. Methodology", "method", false), item("E4", "3. Results and discussion", "results", true), item("E5", "4. Conclusions", "conclusion", true)],
        "sections":[],"omitted":[],
        "source":{"paperId":"sample","title":"（示例）","level":"fulltext-mineru","levelLabel":level_label("fulltext-mineru"),"attachmentKey":"SAMPLE01","attachmentFilename":"示例.pdf","truncated":true,"maxCharacters":budget},
        "characters":0,"totalCharacters":0,"maxCharacters":budget,"truncated":true,
    })
}

impl Core {
    fn summary_setting(&self, key: &str) -> CoreResult<String> {
        Ok(self.get_setting(key)?.and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default())
    }
    /// Evidence budget in characters: the request, else the template, else the setting.
    fn summary_budget(&self, args: &Value, template: &Value) -> CoreResult<u64> {
        let configured = self.get_setting("summaryMaxCharacters")?.and_then(|v| v.as_u64());
        let budget = args["maxCharacters"].as_u64().or(template["maxCharacters"].as_u64()).or(configured).unwrap_or(templates::DEFAULT_EVIDENCE_CHARS);
        Ok(budget.clamp(templates::MIN_EVIDENCE_CHARS, templates::MAX_EVIDENCE_CHARS))
    }
    /// Values of the template variables for one paper. `evidence` is added per step.
    fn summary_values(&self, paper: &Value, template: &Value, args: &Value) -> CoreResult<BTreeMap<String, String>> {
        let mut language = text(args, "language").trim().to_string();
        if language.is_empty() {
            language = text(template, "language").trim().to_string();
        }
        if language.is_empty() {
            language = self.summary_setting("summaryLanguage")?;
        }
        if language.trim().is_empty() {
            language = "简体中文".into();
        }
        let mut question = text(args, "researchQuestion").trim().to_string();
        if question.is_empty() {
            question = self.summary_setting("researchTopic")?.trim().to_string();
        }
        let authors: Vec<&str> = paper["authors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let authors = if authors.len() > 12 { format!("{} 等 {} 人", authors[..12].join("、"), authors.len()) } else { authors.join("、") };
        let year = paper["year"].as_i64().map(|year| year.to_string()).unwrap_or_default();
        let abstract_text: String = text(paper, "abstract").trim().chars().take(ABSTRACT_CHARS).collect();
        let mut values = BTreeMap::new();
        values.insert("title".to_string(), or_missing(text(paper, "title")));
        values.insert("authors".to_string(), or_missing(&authors));
        values.insert("year".to_string(), or_missing(&year));
        values.insert("journal".to_string(), or_missing(text(paper, "venue")));
        values.insert("abstract".to_string(), or_missing(&abstract_text));
        values.insert("doi".to_string(), or_missing(text(paper, "doi")));
        values.insert("language".to_string(), language.trim().chars().take(40).collect());
        values.insert("researchQuestion".to_string(), if question.is_empty() { "（未指定）".to_string() } else { question.chars().take(600).collect() });
        Ok(values)
    }

    /// Papers of a collection, optionally with its sub-collections, refreshed from Zotero
    /// when it is reachable. Returns the papers, warnings and whether the list was cut.
    fn summary_collection_papers(&self, key: &str, include_sub: bool) -> CoreResult<(Vec<Value>, Vec<Value>, bool)> {
        if !zotero::valid_key(key) {
            return Err("AI总结：Zotero 分类 key 无效".into());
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
        let mut papers = Vec::new();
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
                        papers.push(paper.clone());
                    }
                }
                offset += items.len();
                let total = page["total"].as_u64().unwrap_or(0) as usize;
                if items.len() < 100 || (total > 0 && offset >= total) {
                    break;
                }
                if papers.len() >= MAX_TARGETS {
                    truncated = true;
                    break 'collections;
                }
            }
        }
        Ok((papers, warnings, truncated))
    }

    /// Resolves what the user pointed at into a list of papers:
    /// `{papers?: [paperId | {paperId, attachmentKey}], collectionKey?, includeSubcollections?}`.
    pub(super) fn summary_targets(&self, args: &Value) -> CoreResult<Value> {
        let collection = text(args, "collectionKey");
        let explicit = args["papers"].as_array();
        if explicit.is_none() && collection.is_empty() {
            return Err("AI总结：请选择文献，或选择一个分类".into());
        }
        let row = |paper: &Value, key: &str| json!({"paperId":paper["id"],"attachmentKey":key,"title":paper["title"],"year":paper["year"],"authors":paper["authors"].as_array().cloned().unwrap_or_default()});
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut missing = Vec::new();
        let mut warnings = Vec::new();
        let mut truncated = false;
        for target in explicit.into_iter().flatten() {
            let (requested, key) = match target.as_str() {
                Some(paper_id) => (paper_id, ""),
                None => (text(target, "paperId"), text(target, "attachmentKey")),
            };
            if requested.is_empty() {
                return Err("AI总结：文献标识不能为空".into());
            }
            match self.paper(requested) {
                Ok(paper) => {
                    if seen.insert((text(&paper, "id").to_string(), key.to_string())) {
                        items.push(row(&paper, key));
                    }
                }
                Err(_) => missing.push(json!({"paperId":requested,"message":"工作站中没有这篇文献的记录"})),
            }
        }
        let mut scope = json!({"kind":"papers"});
        if !collection.is_empty() {
            let include_sub = args["includeSubcollections"] == true;
            let (papers, found, cut) = self.summary_collection_papers(collection, include_sub)?;
            warnings.extend(found);
            truncated = cut;
            for paper in &papers {
                if seen.insert((text(paper, "id").to_string(), String::new())) {
                    items.push(row(paper, ""));
                }
            }
            let cached = self.json_records("SELECT data FROM collections WHERE ?1=''", "")?;
            let name = cached["items"].as_array().into_iter().flatten().find(|c| text(c, "key") == collection).map(|c| c["name"].clone()).unwrap_or(Value::Null);
            scope = json!({"kind":"collection","collectionKey":collection,"name":name,"includeSubcollections":include_sub});
        }
        if items.len() > MAX_TARGETS {
            items.truncate(MAX_TARGETS);
            truncated = true;
        }
        Ok(json!({"items":items,"total":items.len(),"truncated":truncated,"missing":missing,"warnings":warnings,"scope":scope}))
    }

    /// Decides which attachment a summary reads. Never picks one of several: with several
    /// PDFs and no explicit, preferred or role-based decision the answer says so.
    fn summary_attachment(&self, paper_id: &str, requested: &str, scope: &str) -> (Value, Option<Value>) {
        let failed = |status: &str, message: String, candidates: Vec<Value>| (json!({"status":status,"message":message,"candidates":candidates}), None);
        let mut wanted = requested.to_string();
        let mut by_role = false;
        if wanted.is_empty() && matches!(scope, "original" | "translation") {
            let label = attachments::ROLES.iter().find(|(role, _)| *role == scope).map(|(_, label)| *label).unwrap_or(scope);
            let listing = match self.attachment_listing(paper_id, LISTING_AGE) {
                Ok(listing) => listing,
                Err(error) => return failed("listing-failed", error, Vec::new()),
            };
            let mut candidates = Vec::new();
            let mut matching = Vec::new();
            for attachment in listing["items"].as_array().into_iter().flatten().filter(|a| attachments::is_pdf(a)) {
                let key = text(attachment, "key");
                let role = self.attachment_state(paper_id, key).map(|state| text(&state, "role").to_string()).unwrap_or_default();
                if role == scope {
                    matching.push(key.to_string());
                }
                candidates.push(json!({"key":key,"title":attachment["title"],"filename":attachment["filename"],"role":role,"isPdf":true}));
            }
            match matching.len() {
                1 => {
                    wanted = matching.remove(0);
                    by_role = true;
                }
                0 => return failed("no-role-match", format!("此文献没有标注为“{label}”的 PDF 附件。请在文献详情中标注附件角色，或单独为它选择附件。"), candidates),
                count => return failed("ambiguous-role", format!("此文献有 {count} 个标注为“{label}”的 PDF 附件，请选择其中一个。"), candidates),
            }
        }
        let choice = match self.resolve_attachment_within(paper_id, &wanted, LISTING_AGE) {
            Ok(choice) => choice,
            Err(error) => return failed("listing-failed", error, Vec::new()),
        };
        if choice["status"] != "resolved" {
            return failed(text(&choice, "status"), text(&choice, "message").to_string(), choice["candidates"].as_array().cloned().unwrap_or_default());
        }
        let attachment = choice["attachment"].clone();
        let role = text(&attachment, "role");
        let label = attachments::ROLES.iter().find(|(known, _)| *known == role).map(|(_, label)| label.to_string()).unwrap_or_else(|| text(&attachment, "filename").to_string());
        let by = if by_role { format!("role-{scope}") } else { text(&choice, "by").to_string() };
        (json!({"status":"resolved","by":by,"attachmentKey":attachment["key"],"filename":attachment["filename"],"title":attachment["title"],"role":role,"label":label,"candidates":[]}), Some(attachment))
    }

    /// Summary notes Zotero plugins wrote for a paper (read-only). With `content` the
    /// converted Markdown is included for viewing.
    pub(super) fn summary_plugin_notes(&self, paper_id: &str, content: bool) -> (Vec<Value>, Value) {
        let listing = match self.attachment_listing(paper_id, LISTING_AGE) {
            Ok(listing) => listing,
            Err(error) => return (Vec::new(), json!(error)),
        };
        let notes = listing["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|note| note["origin"]["kind"] == "ai-summary-note")
            .map(|note| {
                let origin = &note["origin"];
                let mut out = json!({"key":note["key"],"title":note["title"],"label":origin["label"],"category":origin["category"],"reusable":origin["reusableAsSummary"]==true,"complete":origin["complete"],"incompleteReasons":origin["incompleteReasons"],"basis":origin["basis"],"model":origin["generation"]["model"],"generatedAt":origin["generation"]["generatedAt"],"dateModified":note["dateModified"],"readOnly":true});
                if content {
                    out["markdown"] = note["markdown"].clone();
                }
                out
            })
            .collect();
        (notes, listing.get("warning").cloned().unwrap_or(Value::Null))
    }

    /// Everything that is checked before a paper is summarised.
    fn summary_check(&self, target: &Value, options: &Options) -> Value {
        let (requested, requested_key) = match target.as_str() {
            Some(paper_id) => (paper_id, ""),
            None => (text(target, "paperId"), text(target, "attachmentKey")),
        };
        let regenerate = options.regenerate || target["regenerate"] == true;
        let paper = match self.paper(requested) {
            Ok(paper) => paper,
            Err(_) => return json!({"paperId":requested,"attachmentKey":requested_key,"title":"","decision":"unavailable","message":"工作站中没有这篇文献的记录"}),
        };
        let paper_id = text(&paper, "id").to_string();
        let has_abstract = !text(&paper, "abstract").trim().is_empty();

        // ---- existing summaries
        let records = self.summary_records(&paper_id).unwrap_or_default();
        let brief = |r: &Value| json!({"id":r["id"],"version":r["version"],"status":r["status"],"templateId":r["template"]["id"],"templateName":r["template"]["name"],"createdAt":r["createdAt"],"edited":r["edited"]==true,"sourceLevel":r["sourceLevel"]});
        let same_template = records.iter().find(|r| text(&r["template"], "id") == options.template_id);
        let (plugin_notes, listing_warning) = self.summary_plugin_notes(&paper_id, false);
        let reusable_note = plugin_notes.iter().find(|n| n["reusable"] == true);
        let existing = json!({
            "count":records.len(),
            "latest":records.first().map(brief),
            "sameTemplate":same_template.map(brief),
            "edited":records.iter().any(|r| r["edited"] == true),
            "pluginNotes":plugin_notes,
        });

        // ---- attachment and the level that can be expected
        let (attachment, resolved) = self.summary_attachment(&paper_id, requested_key, &options.scope);
        // An unfinished generation can only be continued for the attachment it was reading.
        let considered = resolved.as_ref().map(|found| text(found, "key")).unwrap_or("");
        let pending_run = self.summary_runs(&paper_id).unwrap_or_default().into_iter().find(|run| text(&run["template"], "id") == options.template_id && text(&run["source"], "consideredAttachmentKey") == considered);
        let mut level = "none";
        let mut fulltext = json!({"mineru":"none","textLayer":false});
        let reason: String = if let Some(found) = &resolved {
            let key = text(found, "key");
            let index = self.mineru_index_state(&paper_id, key);
            if index["indexed"] == true {
                level = "fulltext-mineru";
                fulltext["mineru"] = json!("indexed");
                "已有 MinerU 解析索引".into()
            } else {
                let cache = self.mineru_attachment_status(&paper_id, text(&paper, "key"), found);
                fulltext["mineruStatus"] = cache["status"].clone();
                if matches!(text(&cache, "status"), "cache-found" | "mapped-by-user") {
                    level = "fulltext-mineru";
                    fulltext["mineru"] = json!("cache-found");
                    "发现 MinerU 缓存，生成时读取并核验".into()
                } else {
                    let layer = self.text_index_state(&paper_id, key);
                    if layer["indexed"] == true && layer["current"] == true {
                        level = "fulltext-pdf-text";
                        fulltext["textLayer"] = json!(true);
                        "没有 MinerU 缓存，使用 PDF 文本层索引".into()
                    } else {
                        "这个附件没有 MinerU 缓存，也没有 PDF 文本索引（在阅读器中打开它即可建立）".into()
                    }
                }
            }
        } else {
            text(&attachment, "message").to_string()
        };
        if level == "none" && has_abstract {
            level = "metadata-abstract";
        }

        // ---- decision
        let needs_choice = matches!(text(&attachment, "status"), "ambiguous" | "preferred-unavailable" | "not-found" | "not-pdf" | "unavailable" | "no-role-match" | "ambiguous-role");
        let (decision, message): (&str, String) = if let Some(found) = same_template.filter(|_| !regenerate) {
            let edited = if found["edited"] == true { "，已人工修改" } else { "" };
            ("existing", format!("已有总结（{} v{}{edited}），默认不重新生成", text(&found["template"], "name"), found["version"]))
        } else if let Some(note) = reusable_note.filter(|_| !regenerate) {
            ("existing", format!("已有 Zotero 插件生成的总结笔记“{}”，默认不重新生成", text(note, "title")))
        } else if resolved.is_none() && needs_choice {
            ("needs-attachment", reason.clone())
        } else if level.starts_with("fulltext") {
            ("ready", reason.clone())
        } else if level == "metadata-abstract" && options.allow_abstract {
            ("ready", format!("只有摘要，结果将标为“仅依据摘要”。{reason}"))
        } else if level == "metadata-abstract" {
            ("abstract-only", format!("只有摘要，未允许仅依据摘要生成。{reason}"))
        } else {
            ("unavailable", format!("没有可用全文，也没有摘要，无法总结。{reason}"))
        };
        json!({
            "paperId":paper_id,"attachmentKey":requested_key,"title":paper["title"],"authors":paper["authors"].as_array().cloned().unwrap_or_default(),"year":paper["year"],
            "attachment":attachment,
            "expectedLevel":level,"expectedLevelLabel":level_label(level),"fulltext":fulltext,"hasAbstract":has_abstract,"abstractOnly":level=="metadata-abstract",
            "existing":existing,
            "pendingRun":pending_run.map(|run| json!({"runId":run["id"],"status":run["status"],"stepsDone":run["stepsDone"],"stepsTotal":run["stepsTotal"],"updatedAt":run["updatedAt"]})),
            "regenerate":regenerate,
            "decision":decision,"message":message,
            "warning":listing_warning,
        })
    }
    fn summary_options(&self, args: &Value) -> CoreResult<(Options, Value)> {
        let template = self.summary_template(text(args, "templateId"))?;
        let scope = match text(args, "attachmentScope") {
            "" | "auto" => "auto",
            "original" => "original",
            "translation" => "translation",
            _ => return Err("AI总结：附件范围只能是 auto、original 或 translation".into()),
        };
        let options = Options { template_id: text(&template, "id").to_string(), regenerate: args["regenerate"] == true, allow_abstract: args["allowAbstractOnly"] == true, scope: scope.to_string() };
        Ok((options, template))
    }

    /// `{papers: [paperId | {paperId, attachmentKey?, regenerate?}], templateId?,
    /// regenerate?, allowAbstractOnly?, attachmentScope?}`: one check result per paper.
    pub(super) fn summary_prepare(&self, args: &Value) -> CoreResult<Value> {
        let targets = args["papers"].as_array().ok_or("AI总结：请提供要检查的文献")?;
        if targets.is_empty() || targets.len() > PREPARE_BATCH {
            return Err(format!("AI总结：一次检查 1 至 {PREPARE_BATCH} 篇文献，更多文献请分批检查"));
        }
        let (options, template) = self.summary_options(args)?;
        let mut items: Vec<Value> = targets.iter().map(|target| self.summary_check(target, &options)).collect();
        for item in items.iter_mut().filter(|item| item["decision"] == "ready") {
            let planned = (|| {
                let paper = self.paper(text(item, "paperId"))?;
                let (_, attachment) = self.summary_attachment(text(&paper, "id"), text(item, "attachmentKey"), &options.scope);
                let budget = self.summary_budget(args, &template)?;
                let evidence = self.summary_evidence(&paper, attachment.as_ref(), budget)?;
                let values = self.summary_values(&paper, &template, args)?;
                let (_, _, plan) = planning::build(&template, &values, &evidence, budget)?;
                Ok::<Value, String>(plan)
            })();
            match planned {
                Ok(plan) => { item["calls"] = plan["calls"].clone(); item["readingPlan"] = plan; }
                Err(error) => { item["decision"] = json!("unavailable"); item["message"] = json!(error); }
            }
        }
        let count = |decision: &str| items.iter().filter(|i| i["decision"] == decision).count();
        Ok(json!({
            "items":items,
            "totals":{"total":items.len(),"ready":count("ready"),"existing":count("existing"),"needsAttachment":count("needs-attachment"),"abstractOnly":count("abstract-only"),"unavailable":count("unavailable")},
            "template":{"id":template["id"],"name":template["name"],"version":template["version"],"mode":template["mode"],"modeLabel":template["modeLabel"],"calls":template["calls"],"issues":template["issues"]},
            "options":{"regenerate":options.regenerate,"allowAbstractOnly":options.allow_abstract,"attachmentScope":options.scope},
        }))
    }

    /// Read the indexed source before per-step planning. Model requests remain bounded;
    /// collecting the source must not erase the latter half of a long section.
    fn summary_evidence(&self, paper: &Value, attachment: Option<&Value>, budget: u64) -> CoreResult<Value> {
        let paper_id = text(paper, "id");
        let title = text(paper, "title");
        let requested = attachment.map(|a| text(a, "key")).unwrap_or("");
        let mut level = "none".to_string();
        let mut reason = String::new();
        let mut items: Vec<Value> = Vec::new();
        let mut sections: Vec<Value> = Vec::new();
        let mut omitted: Vec<Value> = Vec::new();
        let mut document = Value::Null;
        let mut outline: Vec<String> = Vec::new();
        let mut captions = 0usize;
        let mut characters = 0u64;
        let mut truncated = false;
        if !requested.is_empty() {
            // Read the source before choosing each step's range. Staged reading must not
            // inherit the overview sampler's truncation of long sections.
            document = self.context_document_complete(&json!({"paperId":paper_id,"attachmentKey":requested}))?;
            reason = text(&document, "reason").to_string();
            if text(&document, "level").starts_with("fulltext") {
                level = text(&document, "level").to_string();
                let listed: Vec<&Value> = document["sections"].as_array().into_iter().flatten().collect();
                let headings: Vec<String> = listed.iter().map(|s| text(s, "heading").trim().to_string()).collect();
                // The parser's outline also names parent sections that have no text of their own.
                outline = if level == "fulltext-mineru" {
                    self.mineru_read(&json!({"paperId":paper_id,"attachmentKey":requested,"includeMarkdown":false}))
                        .ok()
                        .map(|read| read["sections"].as_array().into_iter().flatten().map(|s| text(s, "heading").to_string()).collect())
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                // Text-layer passages are grouped by page and have no headings to judge by.
                let roles: Vec<&str> = section_roles(&headings, &outline).into_iter().zip(&listed).map(|(placed, section)| if level == "fulltext-pdf-text" { "page" } else if section["role"] == "back-matter" { "back-matter" } else { placed }).collect();
                let readable: Vec<bool> = listed.iter().map(|section| section["included"] == true && !text(section, "text").trim().is_empty()).collect();
                let lengths: Vec<usize> = listed.iter().zip(&readable).map(|(section, readable)| if *readable { text(section, "text").chars().count() } else { 0 }).collect();
                let shares = lengths.clone();
                for (index, section) in listed.into_iter().enumerate() {
                    let role = roles[index];
                    let heading = match text(section, "heading").trim() {
                        "" => "（文首，无标题）".to_string(),
                        heading => heading.to_string(),
                    };
                    let included = readable[index] && shares[index] > 0;
                    let body = if included { cut(text(section, "text"), shares[index]) } else { String::new() };
                    let kept = body.chars().count();
                    let complete = included && kept >= lengths[index] && section["complete"] == true;
                    let linkable = section["pagesLinkable"] == true;
                    let pages = section["pages"].as_array().cloned().unwrap_or_default();
                    let mut row = json!({"sectionId":section["sectionId"],"heading":heading,"role":role,"included":included,"complete":complete,"characters":kept,"totalCharacters":if included { json!(lengths[index]) } else { section["totalCharacters"].clone() },"pages":pages,"pagesLinkable":linkable});
                    if included {
                        characters += kept as u64;
                        truncated |= !complete;
                        let reference = format!("E{}", items.len() + 1);
                        row["reference"] = json!(reference);
                        let status = if linkable { "section-pages-verified" } else if pages.is_empty() { "unknown" } else { "parser-page-unverified" };
                        items.push(json!({
                            "reference":reference,"paperId":paper_id,"paperTitle":title,"attachmentKey":requested,"quote":body,
                            "page":if linkable { pages.first().cloned().unwrap_or(Value::Null) } else { Value::Null },"pages":pages,"pageStatus":status,"pageLinkable":linkable,
                            "section":heading,"sectionId":section["sectionId"],"role":role,"level":level,"complete":complete,"formulas":section["formulas"],"kind":"section",
                        }));
                    } else {
                        let why = match section.get("reason").and_then(Value::as_str) {
                            Some(why) if !readable[index] => why,
                            _ => "context-budget",
                        };
                        truncated |= why == "context-budget";
                        row["reason"] = json!(why);
                        omitted.push(json!({"paperId":paper_id,"attachmentKey":requested,"section":heading,"reason":why}));
                    }
                    sections.push(row);
                }
                if items.is_empty() {
                    level = "none".into();
                    reason = "解析结果中没有可用的正文章节".into();
                    sections.clear();
                    omitted.clear();
                } else {
                    // Figure captions help with results; they are parser output without a checked page.
                    let mut lines = String::new();
                    for figure in document["figures"].as_array().into_iter().flatten() {
                        let caption = text(figure, "caption").trim();
                        if caption.is_empty() {
                            continue;
                        }
                        lines.push_str(caption);
                        lines.push('\n');
                        captions += 1;
                    }
                    if captions > 0 {
                        items.push(json!({"reference":format!("E{}", items.len() + 1),"paperId":paper_id,"paperTitle":title,"attachmentKey":requested,"quote":lines.trim_end(),"page":Value::Null,"pages":[],"pageStatus":"unknown","pageLinkable":false,"section":"图表标题（解析结果）","sectionId":"figures","role":"figures","level":level,"complete":true,"kind":"figure-captions"}));
                    }
                }
            }
        }
        let fulltext = level.starts_with("fulltext");
        let mut total: u64 = if fulltext { items.iter().map(|item| text(item, "quote").chars().count() as u64).sum() } else { 0 };
        if !fulltext {
            let whole = text(paper, "abstract").trim();
            let abstract_text: String = whole.chars().take(ABSTRACT_CHARS).collect();
            if abstract_text.is_empty() {
                level = "none".into();
            } else {
                level = "metadata-abstract".into();
                items.push(json!({"reference":"E1","paperId":paper_id,"paperTitle":title,"attachmentKey":Value::Null,"quote":abstract_text,"page":Value::Null,"pages":[],"pageStatus":"metadata-abstract","pageLinkable":false,"section":"摘要（Zotero 元数据）","sectionId":"abstract","role":"abstract","level":"metadata-abstract","complete":true,"kind":"abstract","verification":"zotero-metadata"}));
            }
            characters = abstract_text.chars().count() as u64;
            total = whole.chars().count() as u64;
            truncated = total > characters;
            if reason.is_empty() {
                reason = if requested.is_empty() { "没有选定可用的 PDF 附件" } else { "没有可用全文" }.to_string();
            }
        }
        let used = if fulltext { requested } else { "" };
        let sha256 = if used.is_empty() { Value::Null } else { self.attachment_state(paper_id, used)?["sha256"].clone() };
        let label = match text(&document, "attachmentLabel") {
            "" => attachment.map(|a| text(a, "filename")).unwrap_or(""),
            label => label,
        };
        let digest = hash(items.iter().map(|i| format!("{}\u{1f}{}\u{1e}", text(i, "reference"), text(i, "quote"))).collect::<String>().as_bytes());
        let source = json!({
            "paperId":paper_id,"title":title,"doi":paper["doi"],"level":level,"levelLabel":level_label(&level),
            "attachmentKey":used,"consideredAttachmentKey":requested,"attachmentLabel":if used.is_empty() { "" } else { label },
            "attachmentFilename":if used.is_empty() { Value::Null } else { attachment.map(|a| a["filename"].clone()).unwrap_or(Value::Null) },
            "attachmentTitle":if used.is_empty() { Value::Null } else { attachment.map(|a| a["title"].clone()).unwrap_or(Value::Null) },
            "attachmentSha256":sha256,"reason":reason,
            "snapshot":document["snapshot"],"sourceSnapshot":document["sourceSnapshot"],"libraryIdentity":document["libraryIdentity"],"contentStatus":document["snapshot"]["contentStatus"],"contentSha256":document["snapshot"]["contentSha256"],
            "indexFingerprint":document["index"]["fingerprint"],"indexedAt":document["index"]["indexedAt"],"pageMapping":document["index"]["pageMapping"],
            "maxCharacters":budget,"characters":characters,"totalCharacters":total,"truncated":truncated,"figureCaptions":captions,
            "excludedPassages":document["excludedPassages"],
            "evidenceFingerprint":digest,"readAt":now(),
        });
        Ok(json!({"level":level,"items":items,"sections":sections,"outline":outline,"omitted":omitted,"source":source,"characters":characters,"totalCharacters":total,"maxCharacters":budget,"truncated":truncated}))
    }

    /// `{template | templateId, paperId?, attachmentKey?, researchQuestion?, language?}`:
    /// the prompts exactly as they would be sent. With a paper its real metadata and
    /// evidence manifest are used; without one, sample values that are labelled as such.
    pub(super) fn template_preview(&self, args: &Value) -> CoreResult<Value> {
        let template = if args["template"].is_object() {
            let checked = templates::check(&args["template"]);
            if !checked.errors.is_empty() {
                return Ok(json!({"ok":false,"errors":checked.errors,"warnings":checked.warnings,"variables":checked.variables,"steps":[]}));
            }
            checked.template
        } else {
            let stored = self.summary_template(text(args, "templateId"))?;
            if stored["issues"].as_array().is_some_and(|issues| !issues.is_empty()) {
                return Ok(json!({"ok":false,"errors":stored["issues"],"warnings":[],"steps":[]}));
            }
            stored
        };
        let budget = self.summary_budget(args, &template)?;
        let sample = text(args, "paperId").is_empty();
        let mut attachment_note = Value::Null;
        let (paper, evidence) = if sample {
            (sample_paper(), sample_evidence(budget))
        } else {
            let paper = self.paper(text(args, "paperId"))?;
            let (attachment, resolved) = self.summary_attachment(text(&paper, "id"), text(args, "attachmentKey"), "auto");
            if resolved.is_none() {
                attachment_note = attachment["message"].clone();
            }
            let evidence = self.summary_evidence(&paper, resolved.as_ref(), budget)?;
            (paper, evidence)
        };
        let values = self.summary_values(&paper, &template, args)?;
        let budget = evidence["maxCharacters"].as_u64().unwrap_or(templates::DEFAULT_EVIDENCE_CHARS);
        let (evidence, mut steps, reading_plan) = planning::build(&template, &values, &evidence, budget)?;
        if let Some(merge) = steps.iter_mut().find(|s| s["kind"] == "merge") {
            let mut merge_values = values.clone();
            merge_values.insert(templates::STAGE_RESULTS.to_string(), "（生成时，这里放入各阶段的实际结果）".to_string());
            let merge_prompt = merge["mergePrompt"].as_str().unwrap_or_else(|| text(&template["merge"], "prompt"));
            let body = templates::render(merge_prompt, &merge_values)?;
            merge["prompt"] = json!(format!("{}\n\n{}", body.trim(), merge_rules(&evidence, values.get("language").map(String::as_str).unwrap_or("简体中文"))));
        }
        for step in &mut steps {
            step["characters"] = json!(text(step, "prompt").chars().count());
            if let Some(map) = step.as_object_mut() {
                map.remove("status");
                map.remove("attempts");
            }
        }
        let mut shown = serde_json::Map::new();
        for (name, value) in &values {
            shown.insert(name.clone(), json!(value));
        }
        shown.insert("evidence".into(), json!(manifest(&evidence, &evidence["items"].as_array().into_iter().flatten().map(|i| text(i, "reference").to_string()).collect::<Vec<_>>(), false, false)));
        let checked = templates::check(&template);
        Ok(json!({"ok":true,"sample":sample,"variables":shown,"steps":steps,"source":evidence["source"],"level":evidence["level"],"levelLabel":level_label(text(&evidence, "level")),"calls":steps.len(),"readingPlan":reading_plan,"attachmentNote":attachment_note,"errors":[],"warnings":checked.warnings}))
    }

    pub(super) fn summary_run(&self, run_id: &str) -> CoreResult<Value> {
        let stored: Option<String> = self
            .db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .query_row("SELECT data FROM summary_runs WHERE id=?1", [run_id], |r| r.get(0))
            .optional()
            .map_err(|e| err("AI总结", e))?;
        let stored = stored.ok_or("AI总结：没有找到这次生成的记录")?;
        serde_json::from_str(&stored).map_err(|e| err("AI总结记录", e))
    }
    pub(super) fn summary_run_store(&self, run: &mut Value) -> CoreResult<()> {
        run["updatedAt"] = json!(now());
        self.db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .execute(
                "INSERT INTO summary_runs(id,paper_id,status,data,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO UPDATE SET status=excluded.status,data=excluded.data,updated_at=excluded.updated_at",
                params![text(run, "id"), text(run, "paperId"), text(run, "status"), run.to_string(), text(run, "createdAt"), text(run, "updatedAt")],
            )
            .map_err(|e| err("AI总结记录保存", e))?;
        Ok(())
    }
    /// Runs of a paper that did not become a version: running, failed or cancelled.
    pub(super) fn summary_runs(&self, paper_id: &str) -> CoreResult<Vec<Value>> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut stmt = db.prepare("SELECT data FROM summary_runs WHERE paper_id=?1 AND status NOT IN ('done','superseded') ORDER BY updated_at DESC LIMIT 50").map_err(|e| err("AI总结", e))?;
        let rows = stmt.query_map([paper_id], |r| r.get::<_, String>(0)).map_err(|e| err("AI总结", e))?;
        Ok(rows.flatten().filter_map(|data| serde_json::from_str::<Value>(&data).ok()).map(|run| run_view(&run)).collect())
    }

    /// Marks the next step as running and returns what to send to the model, or `Null`
    /// when nothing is left to hand out.
    fn summary_hand_out(&self, run: &mut Value) -> CoreResult<Value> {
        let Some(index) = next_step(run) else { return Ok(Value::Null) };
        let total = run["steps"].as_array().map(Vec::len).unwrap_or(0);
        let step = run["steps"][index].clone();
        let language = step["forceLanguage"].as_str().unwrap_or_else(|| text(&run["variables"], "language")).to_string();
        let (prompt, context) = if step["kind"] == "merge" {
            let mut results = String::new();
            for (position, stage) in run["steps"].as_array().into_iter().flatten().filter(|s| s["kind"] == "stage").enumerate() {
                let cut = if stage["truncated"] == true { "\n（这个阶段的模型输出在长度上限处被截断，内容不完整。）" } else { "" };
                results.push_str(&format!("### 阶段 {}：{}\n\n{}{cut}\n\n", position + 1, text(stage, "title"), crate::source_facts::ai_history_for_model(text(stage, "text").trim())));
            }
            let mut values: BTreeMap<String, String> = run["variables"].as_object().into_iter().flatten().map(|(name, value)| (name.clone(), value.as_str().unwrap_or("").to_string())).collect();
            values.insert(templates::STAGE_RESULTS.to_string(), results.trim_end().to_string());
            let merge_prompt = step["mergePrompt"].as_str().unwrap_or_else(|| text(&run["template"]["merge"], "prompt"));
            let body = templates::render(merge_prompt, &values)?;
            if body.len() > MAX_CONTEXT_BYTES { return Err("AI总结：阶段输出合计超过单次整合的 900KB 上限。各阶段回答已保留，请缩短阶段输出或调整模板后重新整理；尚未发出整合调用。".into()); }
            (format!("{}\n\n{}", body.trim(), merge_rules(&run["evidence"], &language)), Value::Null)
        } else {
            let context = match step.get("context").filter(|context| context.is_object()) {
                Some(context) => context.clone(),
                None => step_context(&run["evidence"], &focus_of(&step))?.0,
            };
            (text(&step, "prompt").to_string(), context)
        };
        let template_name = text(&run["template"], "name").to_string();
        let purpose = if total > 1 { format!("AI 总结 · {template_name} · {}", text(&step, "title")) } else { format!("AI 总结 · {template_name}") };
        let attempt = step["attempts"].as_u64().unwrap_or(0) + 1;
        let characters = prompt.chars().count() + context["characters"].as_u64().unwrap_or(0) as usize;
        let target = &mut run["steps"][index];
        target["status"] = json!("running");
        target["attempts"] = json!(attempt);
        target["startedAt"] = json!(now());
        target["prompt"] = json!(prompt);
        target["context"] = context.clone();
        if let Some(map) = target.as_object_mut() {
            map.remove("error");
        }
        Ok(json!({"runId":run["id"],"stepId":step["id"],"title":step["title"],"kind":step["kind"],"index":index,"total":total,"attempt":attempt,"purpose":purpose,"prompt":prompt,"context":context,"characters":characters,"conversation":run["conversation"]}))
    }

    /// Starts the generation for one paper:
    /// `{paperId, attachmentKey?, templateId?, regenerate?, allowAbstractOnly?,
    /// attachmentScope?, researchQuestion?, language?, maxCharacters?, route?}`.
    ///
    /// Returns `{status:"started", run, next, check}` where `next` is the first request for
    /// the model (`{stepId, purpose, prompt, context, …}`), or `{status:"skipped", reason,
    /// message, check}` when there is nothing to do: `existing-summary`, `needs-attachment`,
    /// `abstract-only` or `no-source`. A skip is a result, not an error.
    pub(super) fn summary_run_start(&self, args: &Value) -> CoreResult<Value> {
        let (options, template) = self.summary_options(args)?;
        if let Some(problems) = template["issues"].as_array().filter(|issues| !issues.is_empty()) {
            return Err(format!("AI总结：模板“{}”有未解决的问题：{}", text(&template, "name"), templates::messages(problems)));
        }
        let check = self.summary_check(&json!({"paperId":text(args, "paperId"),"attachmentKey":text(args, "attachmentKey")}), &options);
        let skipped = |reason: &str, message: &str, check: &Value| Ok(json!({"status":"skipped","reason":reason,"message":message,"check":check}));
        match text(&check, "decision") {
            "existing" => return skipped("existing-summary", text(&check, "message"), &check),
            "needs-attachment" => return skipped("needs-attachment", text(&check, "message"), &check),
            "abstract-only" => return skipped("abstract-only", text(&check, "message"), &check),
            "unavailable" => return skipped("no-source", text(&check, "message"), &check),
            _ => {}
        }
        let paper = self.paper(text(&check, "paperId"))?;
        let paper_id = text(&paper, "id").to_string();
        let (_, resolved) = self.summary_attachment(&paper_id, text(args, "attachmentKey"), &options.scope);
        let budget = self.summary_budget(args, &template)?;
        let evidence = self.summary_evidence(&paper, resolved.as_ref(), budget)?;
        // The reading decides, not the forecast: a cache that could not be read leaves the abstract.
        match text(&evidence, "level") {
            "none" => return skipped("no-source", &format!("没有可用全文，也没有摘要，无法总结。{}", text(&evidence["source"], "reason")), &check),
            "metadata-abstract" if !options.allow_abstract => return skipped("abstract-only", &format!("只有摘要，未允许仅依据摘要生成。{}", text(&evidence["source"], "reason")), &check),
            _ => {}
        }
        let values = self.summary_values(&paper, &template, args)?;
        let (evidence, steps, reading_plan) = planning::build(&template, &values, &evidence, budget)?;
        if let Some(expected) = args["expectedPlanFingerprint"].as_str() {
            if expected != text(&reading_plan, "fingerprint") { return Err("AI总结：文献或处理计划已变化，请重新检查并确认实际调用次数。尚未调用模型。".into()); }
        }
        let route = &args["route"];
        let short = |value: &Value| value.as_str().map(|s| s.chars().take(120).collect::<String>());
        let mut run = json!({
            "id":new_id("summary-run", &paper_id),
            "paperId":paper_id,
            "status":"running",
            "template":{"id":template["id"],"name":template["name"],"version":template["version"],"builtin":template["builtin"],"overridden":template["overridden"],"mode":template["mode"],"modeLabel":template["modeLabel"],"fingerprint":template["fingerprint"],"merge":template["merge"]},
            "paper":paper_brief(&paper),
            "variables":values,
            "source":evidence["source"],
            "sections":evidence["sections"],
            "evidence":evidence,
            "steps":steps,
            "readingPlan":reading_plan,
            "requestedRoute":{"kind":short(&route["kind"]),"providerId":short(&route["providerId"]),"model":short(&route["model"]),"label":short(&route["label"])},
            "generationRequest":args["generationRequest"],
            "regenerate":check["regenerate"],
            "createdAt":now(),
        });
        for (key, value) in crate::reading::owner_snapshot().as_object().into_iter().flatten() { run[key] = value.clone(); }
        let next = self.summary_hand_out(&mut run)?;
        self.summary_run_store(&mut run)?;
        Ok(json!({"status":"started","run":run_view(&run),"next":next,"check":check}))
    }

    /// Records what the model answered for one step:
    /// `{runId, stepId, outcome}` with `outcome` one of
    /// `{status:"done", text, model?, route?, providerId?, truncated?, usage?, elapsedMs?}`,
    /// `{status:"failed", category?, message, retryable?}` or `{status:"cancelled"}`.
    ///
    /// Returns `{run, next, summary}`: the next request, or the saved version once every
    /// step is done. A step that is done is never overwritten.
    pub(super) fn summary_run_record(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.summary_run(text(args, "runId"))?;
        if text(&run, "status") != "running" {
            return Err("AI总结：这次生成不在进行中，不能记录步骤结果。失败或取消的生成请先重试。".into());
        }
        if crate::reading::owner_alive(&run)==Some(true) && run["ownerPid"].as_u64()!=Some(std::process::id() as u64) { return Err("AI总结：任务仍由另一运行实例处理，未记录或中断它的步骤。".into()); }
        let step_id = text(args, "stepId");
        let index = run["steps"].as_array().into_iter().flatten().position(|s| text(s, "id") == step_id).ok_or("AI总结：这次生成没有这个步骤")?;
        match text(&run["steps"][index], "status") {
            "done" => return Err("AI总结：这个步骤已经完成，不会被覆盖".into()),
            "running" => {}
            _ => return Err("AI总结：这个步骤尚未开始，不能记录结果".into()),
        }
        let outcome = &args["outcome"];
        let conversation = if outcome["route"] == "provider" || run["requestedRoute"]["kind"] == "provider" { None } else { super::activity::conversation(&outcome["conversation"]) };
        let answer = text(outcome, "text").trim();
        let format_error = if run["source"]["readingStrategy"]=="chapters" && run["steps"][index]["kind"]=="merge" { planning::validate_academic_note(answer).err() } else { None };
        let failure = |category: &str, message: &str, retryable: bool| json!({"category":category,"message":message.chars().take(600).collect::<String>(),"retryable":retryable});
        let step = &mut run["steps"][index];
        step["finishedAt"] = json!(now());
        step["generation"] = crate::reading::generation_audit(&Value::Null, &outcome["generation"]);
        if let Some(model_id) = outcome.get("modelRunId").filter(|id| !id.is_null()) {
            if !crate::reading::valid_id(model_id.as_str().unwrap_or("")) { return Err("AI总结：原模型任务标识无效".into()); }
            step["modelRunId"] = model_id.clone();
        }
        if let Some(activity) = outcome.get("activity").filter(|value| !value.is_null()) { step["activity"] = crate::reading::model_activity(activity)?; }
        else { step.as_object_mut().unwrap().remove("activity"); }
        if matches!(text(outcome, "status"), "failed" | "cancelled") {
            if answer.chars().count() > MAX_ANSWER_CHARS { return Err("AI总结：未完成的模型正文超过保存上限".into()); }
            if answer.is_empty() { step.as_object_mut().unwrap().remove("text"); }
            else { step["text"] = json!(answer); }
        }
        if let Some(prompt) = outcome["requestPrompt"].as_str().filter(|prompt| prompt.len() <= MAX_CONTEXT_BYTES + 64 * 1024) { step["requestPrompt"] = json!(prompt); }
        if let Some(ref identity) = conversation { step["conversation"] = identity.clone(); }
        let mut cancelled = false;
        match text(outcome, "status") {
            "done" if answer.is_empty() => {
                step["status"] = json!("failed");
                step["error"] = failure("empty", "模型没有返回内容。", true);
            }
            "done" if answer.chars().count() > MAX_ANSWER_CHARS => {
                step["status"] = json!("failed");
                step["error"] = failure("too-long", "模型返回的内容超过长度上限，未保存。", false);
            }
            "done" if format_error.is_some() => {
                let message = format_error.as_deref().unwrap();
                step["status"] = json!("failed");
                step["text"] = json!(answer);
                step["error"] = failure("output-format", message, true);
                let mut rejected = step["rejectedOutputs"].as_array().cloned().unwrap_or_default();
                rejected.push(json!({"text":answer,"message":message,"model":outcome["model"],"generation":step["generation"],"conversation":step["conversation"],"recordedAt":now()}));
                step["rejectedOutputs"] = json!(rejected);
            }
            "done" => {
                step["status"] = json!("done");
                step["text"] = json!(answer);
                step["model"] = json!(text(outcome, "model").chars().take(200).collect::<String>());
                step["route"] = json!(match text(outcome, "route") {
                    "provider" => "provider",
                    "agent" => "agent",
                    _ => "",
                });
                step["providerId"] = json!(text(outcome, "providerId").chars().take(60).collect::<String>());
                step["truncated"] = json!(outcome["truncated"] == true);
                step["elapsedMs"] = json!(outcome["elapsedMs"].as_u64());
                let usage = &outcome["usage"];
                step["usage"] = if usage.is_object() { json!({"promptTokens":usage["promptTokens"].as_u64(),"completionTokens":usage["completionTokens"].as_u64(),"totalTokens":usage["totalTokens"].as_u64()}) } else { Value::Null };
            }
            "failed" => {
                let message = match text(outcome, "message").trim() {
                    "" => "模型调用失败，没有给出原因。",
                    message => message,
                };
                let category = match text(outcome, "category") {
                    "" => "unknown",
                    category => category,
                };
                step["status"] = json!("failed");
                step["error"] = failure(&category.chars().take(40).collect::<String>(), message, outcome["retryable"] == true);
            }
            "cancelled" => {
                step["status"] = json!("cancelled");
                cancelled = true;
            }
            _ => return Err("AI总结：步骤结果的状态只能是 done、failed 或 cancelled".into()),
        }
        if let Some(identity) = conversation { run["conversation"] = identity; }
        let mut next = Value::Null;
        let mut summary = Value::Null;
        if cancelled {
            run["status"] = json!("cancelled");
        } else {
            next = match self.summary_hand_out(&mut run) {
                Ok(next) => next,
                Err(error) => {
                    if let Some(index) = next_step(&run) {
                        run["steps"][index]["status"] = json!("failed");
                        run["steps"][index]["error"] = failure("too-long", &error, false);
                        run["steps"][index]["finishedAt"] = json!(now());
                    }
                    Value::Null
                }
            };
            if next.is_null() {
                let all_done = run["steps"].as_array().into_iter().flatten().all(|s| s["status"] == "done");
                if all_done {
                    summary = self.summary_finalize(&mut run)?;
                } else {
                    run["status"] = json!("failed");
                }
            }
        }
        if run["status"] != "running" && run["finishedAt"].is_null() { run["finishedAt"] = json!(now()); }
        self.summary_run_store(&mut run)?;
        Ok(json!({"run":run_view(&run),"next":next,"summary":summary}))
    }

    /// Saves a run whose steps are all done as a new version. Always an insert: existing
    /// versions, edited or not, are never touched.
    fn summary_finalize(&self, run: &mut Value) -> CoreResult<Value> {
        let steps = run["steps"].as_array().cloned().unwrap_or_default();
        let content = if run["source"]["readingStrategy"] == "chapters" {
            steps.iter().find(|step| step["kind"] == "merge").map(|step| text(step,"text").trim().to_string()).unwrap_or_default()
        } else { match text(&run["template"], "mode") {
            "staged" => steps
                .iter()
                .map(|s| {
                    let cut = if s["truncated"] == true { "\n\n> 这个阶段的模型输出在长度上限处被截断，内容不完整。" } else { "" };
                    format!("## {}\n\n{}{cut}", text(s, "title"), text(s, "text").trim())
                })
                .collect::<Vec<_>>()
                .join("\n\n"),
            "staged-merge" => steps.iter().find(|s| s["kind"] == "merge").map(|s| text(s, "text").trim().to_string()).unwrap_or_default(),
            _ => steps.first().map(|s| text(s, "text").trim().to_string()).unwrap_or_default(),
        }};
        if content.trim().is_empty() {
            return Err("AI总结：没有可保存的内容".into());
        }
        let truncated_output = steps.iter().any(|s| s["truncated"] == true);
        let distinct = |field: &str| {
            let mut seen: Vec<String> = Vec::new();
            for value in steps.iter().map(|s| text(s, field)).filter(|v| !v.is_empty()) {
                if !seen.iter().any(|known| known == value) {
                    seen.push(value.to_string());
                }
            }
            seen
        };
        let models = distinct("model");
        let routes = distinct("route");
        let providers = distinct("providerId");
        let source = run["source"].clone();
        let level = text(&source, "level").to_string();
        let sections = run["sections"].as_array().cloned().unwrap_or_default();
        let included = sections.iter().filter(|s| s["included"] == true).count();
        let partial = sections.iter().filter(|s| s["included"] == true && s["complete"] != true).count();
        let unread = sections.iter().filter(|s| s["included"] != true && s["reason"] == "context-budget").count();
        let coverage = json!({
            "level":level,"abstractOnly":level=="metadata-abstract","truncated":source["truncated"],
            "characters":source["characters"],"totalCharacters":source["totalCharacters"],"maxCharacters":source["maxCharacters"],
            "sectionsTotal":sections.len(),"sectionsIncluded":included,"sectionsPartial":partial,"sectionsOmitted":unread,"figureCaptions":source["figureCaptions"],
            "unitLabel":source["unitLabel"],"excludedPassages":source["excludedPassages"],"readingStrategy":source["readingStrategy"],
            "sections":sections.iter().map(|s| json!({"reference":s["reference"],"heading":s["heading"],"role":s["role"],"included":s["included"],"complete":s["complete"],"pages":s["pages"],"pagesLinkable":s["pagesLinkable"],"characters":s["characters"],"totalCharacters":s["totalCharacters"],"reason":s["reason"],"ranges":s["ranges"]})).collect::<Vec<_>>(),
        });
        let mut template = run["template"].clone();
        if let Some(map) = template.as_object_mut() {
            map.remove("merge");
        }
        let data = json!({
            "content":content,
            "edited":false,
            "template":template,
            "model":models.join("、"),"models":models,
            "route":routes.join("+"),"routeLabel":run["requestedRoute"]["label"],"providerId":providers.first(),
            "sourceLevel":level,"source":source,"coverage":coverage,
            "steps":steps.iter().map(|s| { let mut step = json!({"id":s["id"],"title":s["title"],"kind":s["kind"],"status":s["status"],"model":s["model"],"route":s["route"],"truncated":s["truncated"],"references":s["references"],"focus":s["focus"],"focusFallback":s["focusFallback"],"evidenceCharacters":s["evidenceCharacters"],"attempts":s["attempts"],"elapsedMs":s["elapsedMs"],"usage":s["usage"],"text":s["text"],"conversation":s["conversation"],"generation":s["generation"],"startedAt":s["startedAt"],"finishedAt":s["finishedAt"]}); for key in ["modelRunId","activity"] { if let Some(value) = s.get(key) { step[key] = value.clone(); } } step }).collect::<Vec<_>>(),
            "conversation":run["conversation"],"readingPlan":run["readingPlan"],"readingSessionId":run["readingSessionId"],
            "truncatedOutput":truncated_output,
            "variables":{"language":run["variables"]["language"],"researchQuestion":run["variables"]["researchQuestion"]},
            "paper":run["paper"],
            "runId":run["id"],
            "noteId":Value::Null,
        });
        let paper_id = text(run, "paperId").to_string();
        let run_id = text(run, "id").to_string();
        let template_id = text(&run["template"], "id").to_string();
        let summary_id = new_id("summary", &run_id);
        let status = if truncated_output { "incomplete" } else { "complete" };
        let created = now();
        {
            let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| err("AI总结事务", e))?;
            let same_template = |stored: &str| serde_json::from_str::<Value>(stored).map(|value| text(&value["template"], "id") == template_id).unwrap_or(false);
            let considered = text(&data["source"], "consideredAttachmentKey").to_string();
            let same_reading = |stored: &str| serde_json::from_str::<Value>(stored).map(|value| text(&value["template"], "id") == template_id && text(&value["source"], "consideredAttachmentKey") == considered).unwrap_or(false);
            let mut version = 0i64;
            let mut superseded: Vec<String> = Vec::new();
            {
                let mut stmt = tx.prepare("SELECT version,data FROM summaries WHERE paper_id=?1").map_err(|e| err("AI总结版本", e))?;
                let rows = stmt.query_map([&paper_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map_err(|e| err("AI总结版本", e))?;
                for (stored_version, stored) in rows.flatten() {
                    if same_template(&stored) {
                        version = version.max(stored_version);
                    }
                }
                // Unfinished earlier attempts with the same template for the same attachment
                // are superseded by this result. Attempts for another attachment stay.
                let mut stmt = tx.prepare("SELECT id,data FROM summary_runs WHERE paper_id=?1 AND status!='done' AND id!=?2").map_err(|e| err("AI总结记录", e))?;
                let rows = stmt.query_map(params![paper_id, run_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| err("AI总结记录", e))?;
                for (other, stored) in rows.flatten() {
                    let active = serde_json::from_str::<Value>(&stored).ok().is_some_and(|prior|prior["status"]=="running" && crate::reading::owner_alive(&prior)==Some(true));
                    if same_reading(&stored) && !active {
                        superseded.push(other);
                    }
                }
            }
            tx.execute(
                "INSERT INTO summaries(id,paper_id,attachment_key,version,status,data,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?7)",
                params![summary_id, paper_id, text(&data["source"], "attachmentKey"), version + 1, status, data.to_string(), created],
            )
            .map_err(|e| err("AI总结保存", e))?;
            for other in &superseded {
                let stored: String = tx.query_row("SELECT data FROM summary_runs WHERE id=?1",[other],|row|row.get(0)).map_err(|error|err("AI总结记录",error))?;
                let mut prior: Value = serde_json::from_str(&stored).map_err(|error|err("AI总结记录",error))?;
                prior["status"] = json!("superseded");
                prior["supersededBySummaryId"] = json!(summary_id);
                prior["updatedAt"] = json!(created);
                tx.execute("UPDATE summary_runs SET status='superseded',data=?1,updated_at=?2 WHERE id=?3",params![prior.to_string(),created,other]).map_err(|e| err("AI总结记录", e))?;
            }
            tx.commit().map_err(|e| err("AI总结事务", e))?;
        }
        run["status"] = json!("done");
        run["summaryId"] = json!(summary_id);
        run["finishedAt"] = json!(created);
        if let Some(map) = run.as_object_mut() {
            // Discard the extra whole-document snapshot; each step retains the actual
            // request context, prompt, answer and audit for tracing and explicit reuse.
            map.remove("evidence");
        }
        self.summary_view(&self.summary_record(&summary_id)?)
    }

    /// `{runId}`: makes the failed, cancelled or interrupted steps of a run pending again
    /// and hands out the first of them. Steps that are done keep their results.
    pub(super) fn summary_run_retry(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.summary_run(text(args, "runId"))?;
        if text(&run, "status") == "done" {
            return Err("AI总结：这次生成已经完成。需要新的结果时请重新生成，它会保存为新版本。".into());
        }
        if run["status"] == "superseded" { return Err("AI总结：已有后续版本，旧尝试保留在近期任务中；需要新的内容时请重新生成。".into()); }
        if run["status"] == "running" && crate::reading::owner_alive(&run) == Some(true) && run["ownerPid"].as_u64()!=Some(std::process::id() as u64) { return Err("AI总结：另一运行实例仍在生成，请先在该实例停止任务。".into()); }
        if !run["evidence"].is_object() {
            return Err("AI总结：这次生成缺少证据记录，无法继续，请重新生成".into());
        }
        let mut reset = 0;
        for step in run["steps"].as_array_mut().into_iter().flatten() {
            if matches!(text(step, "status"), "failed" | "cancelled" | "running") {
                if !step["error"].is_null() {
                    step["lastError"] = step["error"].clone();
                }
                step["status"] = json!("pending");
                reset += 1;
            }
        }
        run["status"] = json!("running");
        run["retriedAt"] = json!(now());
        run.as_object_mut().unwrap().remove("finishedAt");
        for (key, value) in crate::reading::owner_snapshot().as_object().into_iter().flatten() { run[key] = value.clone(); }
        let next = self.summary_hand_out(&mut run)?;
        if next.is_null() {
            return Err("AI总结：这次生成没有可以重试的步骤".into());
        }
        self.summary_run_store(&mut run)?;
        Ok(json!({"status":"started","run":run_view(&run),"next":next,"retriedSteps":reset}))
    }
    /// `{runId}`: stops a running run between steps. What is done stays; it can be retried.
    pub(super) fn summary_run_cancel(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.summary_run(text(args, "runId"))?;
        if text(&run, "status") == "running" {
            if crate::reading::owner_alive(&run)==Some(true) && run["ownerPid"].as_u64()!=Some(std::process::id() as u64) { return Err("AI总结：任务由另一运行实例处理，请在原实例取消；这里没有中断它。".into()); }
            for step in run["steps"].as_array_mut().into_iter().flatten() {
                if text(step, "status") == "running" {
                    step["status"] = json!("cancelled");
                    step["finishedAt"] = json!(now());
                }
            }
            run["status"] = json!("cancelled");
            run["finishedAt"] = json!(now());
            self.summary_run_store(&mut run)?;
        }
        Ok(json!({"run":run_view(&run)}))
    }
    pub(super) fn summary_run_get(&self, args: &Value) -> CoreResult<Value> {
        Ok(json!({"run":run_view(&self.summary_run(text(args, "runId"))?)}))
    }
    pub(super) fn summary_run_list(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        Ok(json!({"paperId":paper["id"],"items":self.summary_runs(text(&paper, "id"))?}))
    }
    /// `{runId}`: drops a run that did not become a version.
    pub(super) fn summary_run_discard(&self, args: &Value) -> CoreResult<Value> {
        if self.summary_run(text(args,"runId")).ok().is_some_and(|run|run["status"]=="running" && crate::reading::owner_alive(&run)==Some(true) && run["ownerPid"].as_u64()!=Some(std::process::id() as u64)) { return Err("AI总结：任务仍由另一运行实例处理，请先在原实例停止，未丢弃它的进行中记录。".into()); }
        let removed = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("DELETE FROM summary_runs WHERE id=?1 AND status!='done'", [text(args, "runId")]).map_err(|e| err("AI总结记录", e))?;
        Ok(json!({"runId":text(args, "runId"),"discarded":removed > 0}))
    }
}
