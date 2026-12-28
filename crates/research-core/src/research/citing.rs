//! Citation contexts found in the full text of a citing paper, model suggestions for
//! their classification, and the per-paper overview of citation semantics.
//!
//! A context is the sentence in which the citing paper refers to the cited one. It can be
//! located when the citing paper is in the library with an indexed full text: the cited
//! paper is identified in the reference list, and the body is searched for its citation
//! marker. What is found here is a candidate. Only a person turns it into a verified
//! context, and only a verified context can be classified; a model may suggest a
//! classification, which is stored next to the context and decides nothing.

use super::{find_span, folded};
use crate::{err, now, text, Core, CoreResult};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashSet;

const MAX_CANDIDATES: usize = 30;
const CLASSES: [&str; 4] = ["supporting", "contrasting", "mentioning", "unknown"];

/// The citation marker of a reference entry: the number in `[12]`, `12.` or `(12)` right
/// before the entry text.
fn entry_number(before: &str) -> Option<u32> {
    let tail: String = before.chars().rev().take(400).collect::<Vec<_>>().into_iter().rev().collect();
    // The closest bracketed number before the title is the label of this entry.
    if let Some(open) = tail.rfind('[') {
        let inner: String = tail[open + 1..].chars().take_while(|c| *c != ']').collect();
        if tail[open..].contains(']') {
            if let Ok(number) = inner.trim().parse::<u32>() {
                return Some(number);
            }
        }
    }
    // "12. Author, A." at the start of the entry or of a line.
    let line = tail.rsplit('\n').next().unwrap_or(&tail).trim_start();
    let digits: String = line.chars().take_while(char::is_ascii_digit).collect();
    let rest = &line[digits.len()..];
    if !digits.is_empty() && digits.len() <= 3 && (rest.starts_with('.') || rest.starts_with(')')) {
        return digits.parse().ok();
    }
    None
}
/// Whether the text inside one pair of square brackets cites reference `number`:
/// `[12]`, `[3, 12]`, `[10-13]`, `[10–13]`.
fn bracket_cites(inner: &str, number: u32) -> bool {
    if inner.is_empty() || inner.len() > 60 || !inner.chars().all(|c| c.is_ascii_digit() || c.is_whitespace() || matches!(c, ',' | ';' | '-' | '–' | '—')) {
        return false;
    }
    inner.split([',', ';']).any(|part| {
        let bounds: Vec<u32> = part.split(['-', '–', '—']).filter_map(|n| n.trim().parse().ok()).collect();
        match bounds.as_slice() {
            [single] => *single == number,
            [from, to] => from <= &number && &number <= to && to - from <= 50,
            _ => false,
        }
    })
}
/// Byte ranges of the citations of `number` in a passage.
fn numeric_mentions(body: &str, number: u32) -> Vec<usize> {
    let mut found = Vec::new();
    let mut rest = 0;
    while let Some(open) = body[rest..].find('[') {
        let start = rest + open;
        let Some(close) = body[start..].find(']') else { break };
        if bracket_cites(&body[start + 1..start + close], number) {
            found.push(start);
        }
        rest = start + close + 1;
    }
    found
}
/// Positions at which the surname is followed closely by the year: "Smith et al. (2020)".
/// Another number between the two means the year belongs to a different citation.
fn author_year_mentions(body: &str, surname: &str, year: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut rest = 0;
    while let Some(at) = body[rest..].find(surname) {
        let start = rest + at;
        let end = start + surname.len();
        let boundary = body[..start].chars().next_back().map_or(true, |c| !c.is_alphanumeric()) && body[end..].chars().next().map_or(true, |c| !c.is_alphanumeric());
        let window: String = body[end..].chars().take(48).collect();
        let cited = window.find(year).is_some_and(|gap| !window[..gap].contains(|c: char| c.is_ascii_digit()) && !window[gap + year.len()..].starts_with(|c: char| c.is_ascii_digit()));
        if boundary && cited {
            found.push(start);
        }
        rest = end;
    }
    found
}
/// Abbreviations whose full stop does not end a sentence.
const ABBREVIATIONS: [&str; 17] = ["eq", "eqs", "fig", "figs", "ref", "refs", "al", "ie", "eg", "vs", "sec", "tab", "no", "cf", "approx", "resp", "etc"];
/// Whether the sentence ends with the character at `i`.
fn sentence_end(chars: &[char], i: usize) -> bool {
    let c = chars[i];
    if matches!(c, '。' | '？' | '！') {
        return true;
    }
    if !matches!(c, '.' | '?' | '!') {
        return false;
    }
    let mut next = i + 1;
    if next < chars.len() && !chars[next].is_whitespace() {
        return false;
    }
    while next < chars.len() && chars[next].is_whitespace() {
        next += 1;
    }
    if next < chars.len() && !(chars[next].is_uppercase() || matches!(chars[next], '[' | '(' | '"' | '“')) {
        return false;
    }
    if c == '.' {
        // "Eq. (12)", "et al. [3]" and initials such as "A. Smith" continue the sentence.
        let word: String = chars[..i].iter().rev().take_while(|c| c.is_alphabetic()).collect::<Vec<_>>().into_iter().rev().collect::<String>().to_lowercase();
        if word.chars().count() == 1 || ABBREVIATIONS.contains(&word.as_str()) {
            return false;
        }
    }
    true
}
/// The sentence around a byte position, at most about 600 characters.
fn sentence_at(body: &str, at: usize) -> String {
    let chars: Vec<char> = body.chars().collect();
    let position = body[..at].chars().count().min(chars.len());
    let mut start = (0..position).rev().find(|i| sentence_end(&chars, *i)).map_or(0, |i| i + 1);
    while start < position && chars[start].is_whitespace() {
        start += 1;
    }
    // Brackets opened by the citation itself are closed before a sentence may end.
    let mut depth = 0i32;
    let mut end = chars.len();
    for i in position..chars.len() {
        match chars[i] {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            _ => {}
        }
        if depth <= 0 && sentence_end(&chars, i) {
            end = i + 1;
            break;
        }
    }
    let (from, to) = if end - start > 600 { (position.saturating_sub(300).max(start), (position + 300).min(end)) } else { (start, end) };
    chars[from..to].iter().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Core {
    /// `{sourcePaperId, targetPaperId, attachmentKey?}`: sentences of the citing paper that
    /// cite the target, located through the reference list of the indexed full text.
    /// Nothing is saved. `status` says why there are no candidates when there are none.
    pub(crate) fn citation_context_candidates(&self, args: &Value) -> CoreResult<Value> {
        let source = self.paper(text(args, "sourcePaperId"))?;
        let target = self.paper(text(args, "targetPaperId"))?;
        let source_id = text(&source, "id").to_string();
        if source_id == text(&target, "id") {
            return Err("引用上下文必须关联不同的源论文和被引用论文".into());
        }
        let empty = |status: &str, message: String, extra: Value| -> CoreResult<Value> {
            let mut out = json!({"status":status,"message":message,"candidates":[],"sourcePaperId":source_id,"targetPaperId":target["id"]});
            for (key, value) in extra.as_object().into_iter().flatten() {
                out[key] = value.clone();
            }
            Ok(out)
        };
        let choice = self.resolve_attachment(&source_id, text(args, "attachmentKey"))?;
        if choice["status"] != "resolved" {
            return empty("attachment-unresolved", text(&choice, "message").to_string(), json!({"attachmentCandidates":choice["candidates"]}));
        }
        let key = text(&choice["attachment"], "key").to_string();
        // The parser output tells the reference list from the body; the text layer does not.
        let structured = self.mineru_index(&json!({"paperId":source_id,"attachmentKey":key})).is_ok() || self.mineru_index_state(&source_id, &key)["indexed"] == true;
        let text_layer = self.text_index_state(&source_id, &key);
        let parser = if structured {
            "mineru"
        } else if text_layer["indexed"] == true && text_layer["current"] == true {
            "pdf-text"
        } else {
            return empty("no-fulltext", "引用它的这篇论文还没有可用的全文索引。请先读取它的 MinerU 解析缓存，或在阅读器中打开该 PDF。".into(), json!({"attachmentKey":key}));
        };
        let passages = self.passages_of(&source_id, &key, parser)?;
        // ---- the cited paper in the reference list
        let (title_probe, _) = folded(text(&target, "title"));
        let probe: String = title_probe.chars().take(60).collect();
        let doi = text(&target, "doi").to_lowercase();
        let is_reference = |p: &&Value| if structured { text(p, "kind") == "reference" } else { true };
        let mut entry: Option<(&Value, usize, &'static str)> = None;
        // Reference lists come last; with the text layer the last match is the list entry.
        for passage in passages.iter().filter(is_reference) {
            let body = text(passage, "quote");
            let by_title = if probe.chars().count() >= 20 { find_span(body, &probe).map(|(at, _)| (at, "title")) } else { None };
            let by_doi = || if doi.is_empty() { None } else { body.to_lowercase().find(&doi).map(|at| (at, "doi")) };
            if let Some((at, by)) = by_title.or_else(by_doi) {
                // Offsets come from a case-folded copy; stay on a character boundary.
                let mut at = at.min(body.len());
                while !body.is_char_boundary(at) {
                    at -= 1;
                }
                entry = Some((passage, at, by));
                if structured {
                    break;
                }
            }
        }
        let Some((entry_passage, at, matched_by)) = entry else {
            let reason = if probe.chars().count() < 20 && doi.is_empty() { "被引论文的题名过短且没有 DOI，无法在参考文献列表中可靠定位。" } else if structured { "在引用论文的参考文献列表中没有找到被引论文的题名或 DOI。可能确实没有引用，也可能是解析结果中的参考文献不完整。" } else { "在引用论文的 PDF 文本中没有找到被引论文的题名或 DOI。" };
            return empty("target-not-in-references", reason.to_string(), json!({"attachmentKey":key,"parser":parser}));
        };
        let entry_text = text(entry_passage, "quote");
        let number = entry_number(&entry_text[..at]);
        let surname = target["authors"].as_array().and_then(|a| a.first()).and_then(Value::as_str).and_then(|name| name.split([' ', ',']).filter(|part| part.chars().count() >= 2 && part.chars().next().is_some_and(char::is_uppercase)).last().map(str::to_string)).filter(|_| target["year"].as_i64().is_some());
        let year = target["year"].as_i64().map(|y| y.to_string()).unwrap_or_default();
        let entry_index = entry_passage["blockIndex"].as_i64().unwrap_or(i64::MAX);
        // ---- the body
        let mut candidates = Vec::new();
        let mut seen = HashSet::new();
        for passage in &passages {
            let in_body = if structured { text(passage, "kind") == "text" } else { passage["blockIndex"].as_i64().unwrap_or(0) < entry_index };
            if !in_body {
                continue;
            }
            let body = text(passage, "quote");
            let mut hits: Vec<(usize, String, &str)> = Vec::new();
            if let Some(number) = number {
                hits.extend(numeric_mentions(body, number).into_iter().map(|at| (at, format!("[{number}]"), "numeric")));
            }
            if let Some(surname) = &surname {
                hits.extend(author_year_mentions(body, surname, &year).into_iter().map(|at| (at, format!("{surname} {year}"), "author-year")));
            }
            for (position, marker, style) in hits {
                let quote = sentence_at(body, position);
                if quote.chars().count() < 20 || !seen.insert((text(passage, "id").to_string(), quote.clone())) || candidates.len() >= MAX_CANDIDATES {
                    continue;
                }
                candidates.push(json!({
                    "quote":quote,"page":passage["page"],"parserPage":passage["parserPage"],"pageStatus":passage["pageStatus"],"pageLinkable":passage["pageLinkable"],
                    "section":passage["section"],"attachmentKey":key,"passageId":passage["id"],"marker":marker,"markerStyle":style,
                    "parserVersion":passage["parserVersion"],"source":passage["source"],"quoteSource":passage["quoteSource"]
                }));
            }
        }
        let reference = json!({"entry":entry_text.chars().take(500).collect::<String>(),"number":number,"matchedBy":matched_by,"authorYear":surname.as_ref().map(|s| format!("{s} {year}"))});
        if number.is_none() && surname.is_none() {
            return empty("marker-unknown", "在参考文献列表中找到了被引论文，但无法确定它的引用标记（编号或作者年份）。请在阅读器中查找引用位置后手动填写。".into(), json!({"attachmentKey":key,"parser":parser,"reference":reference}));
        }
        let status = if candidates.is_empty() { "no-mentions" } else { "found" };
        Ok(json!({
            "status":status,"candidates":candidates,"sourcePaperId":source_id,"targetPaperId":target["id"],"attachmentKey":key,"parser":parser,"reference":reference,
            "message":if candidates.is_empty(){"参考文献列表中有被引论文，但在正文中没有找到对应的引用标记。上标或图片形式的引用无法识别。"}else{""},
            "notice":"这些是按引用标记在正文中定位的候选句子，尚未保存。保存前请对照 PDF 核对原文和页码；是否支持或质疑只能在核对后由人工判断。"
        }))
    }

    /// `{id, classification, rationale, model?, route?}`: stores a model's suggestion next
    /// to a context that has a real quote. The classification of the context is not changed.
    pub(crate) fn citation_context_suggest(&self, args: &Value) -> CoreResult<Value> {
        let class = text(args, "classification");
        if !CLASSES.contains(&class) {
            return Err("引用分类建议只能为supporting、contrasting、mentioning或unknown".into());
        }
        let rationale: String = text(args, "rationale").trim().chars().take(1200).collect();
        if rationale.is_empty() {
            return Err("引用分类建议需要说明依据".into());
        }
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let stored: String = db.query_row("SELECT data FROM citation_contexts WHERE id=?1", [text(args, "id")], |r| r.get(0)).map_err(|_| "引用分类建议：上下文不存在".to_string())?;
        let mut item: Value = serde_json::from_str(&stored).map_err(|e| err("引用上下文JSON", e))?;
        if text(&item, "quote").trim().is_empty() {
            return Err("没有真实引用原文的上下文不能生成分类建议".into());
        }
        item["suggestion"] = json!({"classification":class,"rationale":rationale,"model":text(args,"model").chars().take(120).collect::<String>(),"route":text(args,"route").chars().take(40).collect::<String>(),"createdAt":now(),"status":"pending-human-review","note":"模型建议，未经人工确认；不计入引用语义统计。"});
        if let Some(model_id) = args.get("modelRunId").filter(|id| !id.is_null()) {
            if !crate::reading::valid_id(model_id.as_str().unwrap_or("")) { return Err("引用分类建议：原模型任务标识无效".into()); }
            item["suggestion"]["modelRunId"] = model_id.clone();
        }
        db.execute("UPDATE citation_contexts SET data=?1 WHERE id=?2", params![item.to_string(), text(&item, "id")]).map_err(|e| err("引用分类建议", e))?;
        Ok(json!({"context":item}))
    }

    pub(crate) fn citation_context_delete(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("删除引用上下文需要明确确认 confirmed:true".into());
        }
        let stored: String = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.query_row("SELECT data FROM citation_contexts WHERE id=?1", [text(args, "id")], |r| r.get(0)).map_err(|_| "引用上下文不存在".to_string())?;
        let item: Value = serde_json::from_str(&stored).map_err(|e| err("引用上下文JSON", e))?;
        self.citation_context_remove(text(&item, "id"), text(&item, "sourcePaperId"), text(&item, "targetPaperId"))?;
        Ok(json!({"id":item["id"],"deleted":true}))
    }

    /// `{paperId}`: who cites this paper and whom it cites, as far as the workbench knows,
    /// with the classification that verified contexts support. Edges without a verified
    /// context are `unknown`; citation counts play no part.
    pub(crate) fn citation_overview(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        let paper_id = text(&paper, "id").to_string();
        let pairs: Vec<(String, String)> = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let mut stmt = db.prepare("SELECT source_id,target_id FROM citations WHERE source_id=?1 OR target_id=?1 UNION SELECT source_paper_id,target_paper_id FROM citation_contexts WHERE source_paper_id=?1 OR target_paper_id=?1").map_err(|e| err("引用概览", e))?;
            let rows = stmt.query_map([&paper_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| err("引用概览", e))?;
            rows.flatten().collect()
        };
        let mut incoming = Vec::new();
        let mut outgoing = Vec::new();
        let tally = || json!({"supporting":0,"contrasting":0,"mentioning":0,"mixed":0,"unknown":0});
        let mut counts = json!({"incoming":tally(),"outgoing":tally()});
        for (source, target) in pairs.iter().take(600) {
            let direction = if *target == paper_id { "incoming" } else { "outgoing" };
            let other = if direction == "incoming" { source } else { target };
            let summary = self.citation_classification(&json!({"sourcePaperId":source,"targetPaperId":target}))?;
            let class = text(&summary, "classification").to_string();
            counts[direction][class.as_str()] = json!(counts[direction][class.as_str()].as_u64().unwrap_or(0) + 1);
            let other_paper = self.paper(other).unwrap_or(json!({"id":other}));
            let row = json!({"paperId":other,"title":other_paper["title"],"year":other_paper["year"],"doi":other_paper["doi"],"inLibrary":!text(&other_paper,"key").is_empty(),"classification":class,"contextCount":summary["contextCount"],"classifiedContexts":summary["classifiedContexts"],"reason":summary["reason"]});
            if direction == "incoming" { incoming.push(row) } else { outgoing.push(row) }
        }
        Ok(json!({"paperId":paper_id,"title":paper["title"],"incoming":incoming,"outgoing":outgoing,"counts":counts,"truncated":pairs.len() > 600,"citationCount":paper["citationCount"],"citationCountSource":if paper["citationCount"].is_number(){json!("OpenAlex/Crossref 元数据")}else{Value::Null},"notice":"这里只包含工作站已取得的引用关系和已记录的引用语境，不是这篇论文的全部引用。没有经人工核验语境的关系一律为“未知”；被引次数不参与分类。"}))
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn citation_markers_are_read_from_reference_entries_and_found_in_sentences() {
        assert_eq!(entry_number("[11] A. Other, Something else, 2019.\n[12] B. Li, C. Wang, "), Some(12));
        assert_eq!(entry_number("12. Li B., Wang C. "), Some(12));
        assert_eq!(entry_number("Li B., Wang C. (2020). "), None);
        assert!(bracket_cites("12", 12) && bracket_cites("3, 12", 12) && bracket_cites("10–13", 12) && bracket_cites("10-13; 20", 12));
        assert!(!bracket_cites("13", 12) && !bracket_cites("1-200", 12) && !bracket_cites("i,j", 12) && !bracket_cites("", 12));
        let body = "Earlier work used fixed priors [3]. The calibrated strength agrees with the values reported in [10–13], although Eq. (12) differs. A third sentence follows.";
        let hits = numeric_mentions(body, 12);
        assert_eq!(hits.len(), 1);
        assert_eq!(sentence_at(body, hits[0]), "The calibrated strength agrees with the values reported in [10–13], although Eq. (12) differs.");
        let narrative = "This contradicts the trend found by Li and Wang (2020) for thick laminates. Li (2018) studied something else.";
        let named = author_year_mentions(narrative, "Li", "2020");
        assert_eq!(named.len(), 1);
        assert!(sentence_at(narrative, named[0]).starts_with("This contradicts"));
        // Folding survives hyphenation and case differences between title and reference entry.
        assert_eq!(find_span("[7] B. Li, Probabilistic failure pre-\ndiction of wings, 2020.", "probabilisticfailurepredictionofwings").map(|(at, _)| at), Some(11));
        // A year that follows another citation's year is not this author's.
        assert!(author_year_mentions("Li (2018) and later work in 2020 differ.", "Li", "2020").is_empty());
        assert!(author_year_mentions("Li et al., 20201 samples", "Li", "2020").is_empty());
    }
}
