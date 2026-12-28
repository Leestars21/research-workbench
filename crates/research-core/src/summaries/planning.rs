//! Build bounded requests from the complete indexed source. A staged reading splits
//! continuous text instead of repeating a sample of every section's opening.
use super::*;
use std::collections::{HashMap, HashSet};

const MAX_READING_STEPS: usize = 128;
const ACADEMIC_READING_PROMPT: &str = include_str!("../../../../prompts/academic-reading.md");

fn selected(evidence: &Value, focus: &[String]) -> (Vec<Value>, bool) {
    let all = evidence["items"].as_array().cloned().unwrap_or_default();
    if focus.is_empty() {
        return (all, false);
    }
    if evidence["level"] == "fulltext-pdf-text" {
        return (all, true);
    }
    let body = focus
        .iter()
        .any(|role| role == "method" || role == "results");
    let chosen: Vec<Value> = all
        .iter()
        .filter(|item| {
            let role = text(item, "role");
            focus.iter().any(|wanted| wanted == role)
                || (body && role == "other")
                || (role == "figures" && focus.iter().any(|wanted| wanted == "results"))
                || role == "page"
        })
        .cloned()
        .collect();
    if chosen.iter().any(|item| item["role"] != "figures") {
        (chosen, false)
    } else {
        (all, true)
    }
}

/// Keep every character. Prefer a paragraph or sentence boundary near the limit;
/// unusually long paragraphs remain consecutive, explicitly numbered parts.
fn split_item(item: &Value, budget: usize) -> Vec<Value> {
    let chars: Vec<char> = text(item, "quote").chars().collect();
    let mut spans = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let mut end = (start + budget).min(chars.len());
        if end < chars.len() {
            let floor = start + budget / 2;
            if let Some(boundary) = (floor..end).rev().find(|index| chars[*index] == '\n') {
                end = boundary + 1;
            } else if let Some(boundary) = (floor..end).rev().find(|index| {
                matches!(
                    chars[*index],
                    '.' | '。' | ';' | '；' | '!' | '！' | '?' | '？'
                )
            }) {
                end = boundary + 1;
            }
        }
        spans.push((start, end));
        start = end;
    }
    let count = spans.len();
    spans
        .into_iter()
        .enumerate()
        .map(|(index, (start, end))| {
            let mut piece = item.clone();
            piece["quote"] = json!(chars[start..end].iter().collect::<String>());
            piece["rangeCharacters"] = json!({"start":start,"end":end,"total":chars.len()});
            piece["partIndex"] = json!(index + 1);
            piece["partCount"] = json!(count);
            piece["complete"] = json!(count == 1 && item["complete"] == true);
            piece["continuation"] = json!(count > 1);
            if count > 1
                && item["pages"]
                    .as_array()
                    .is_none_or(|pages| pages.len() != 1)
            {
                piece["page"] = Value::Null;
                piece["pageLinkable"] = json!(false);
                piece["pageStatus"] = json!("section-range-not-page-mapped");
            }
            // Equations remain verbatim in quote; do not attach equations from another part.
            if count > 1 {
                piece["formulas"] = json!([]);
            }
            piece
        })
        .collect()
}

fn batches(items: &[Value], budget: usize) -> Vec<Vec<Value>> {
    let mut out = Vec::new();
    let mut batch = Vec::new();
    let mut used = 0;
    for piece in items.iter().flat_map(|item| split_item(item, budget)) {
        let length = text(&piece, "quote").chars().count();
        if !batch.is_empty() && used + length > budget {
            out.push(std::mem::take(&mut batch));
            used = 0;
        }
        used += length;
        batch.push(piece);
    }
    if !batch.is_empty() {
        out.push(batch);
    }
    out
}

fn sampled(items: &[Value], budget: usize) -> Vec<Value> {
    let lengths: Vec<usize> = items
        .iter()
        .map(|item| text(item, "quote").chars().count())
        .collect();
    let late: Vec<bool> = items
        .iter()
        .map(|item| item["role"] == "appendix")
        .collect();
    let shares = fit(&lengths, &late, budget);
    items
        .iter()
        .zip(shares)
        .filter_map(|(item, share)| {
            if share == 0 {
                return None;
            }
            let mut piece = item.clone();
            let quote = cut(text(item, "quote"), share);
            let kept = quote.chars().count();
            piece["quote"] = json!(quote);
            piece["rangeCharacters"] =
                json!({"start":0,"end":kept,"total":text(item,"quote").chars().count()});
            piece["complete"] =
                json!(item["complete"] == true && kept >= text(item, "quote").chars().count());
            if piece["complete"] != true {
                piece["formulas"] = json!([]);
            }
            Some(piece)
        })
        .collect()
}

fn chapter_units(evidence: &Value) -> Vec<(String, Vec<Value>)> {
    let items = evidence["items"].as_array().cloned().unwrap_or_default();
    if evidence["level"] == "fulltext-pdf-text" || evidence["level"] == "metadata-abstract" {
        return vec![(
            if evidence["level"] == "metadata-abstract" {
                "摘要"
            } else {
                "连续正文"
            }
            .into(),
            items,
        )];
    }
    let mut tops = HashMap::new();
    for heading in evidence["outline"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .chain(items.iter().map(|item| text(item, "section")))
    {
        if let Numbering::Main(parts) = numbering(heading) {
            if parts.len() == 1 {
                tops.entry(parts[0]).or_insert_with(|| heading.to_string());
            }
        }
    }
    let mut units: Vec<(String, Vec<Value>)> = Vec::new();
    let mut current = String::new();
    for item in items {
        let heading = text(&item, "section");
        let own = heading_role(heading);
        let title = if item["kind"] == "figure-captions" {
            "图表说明（解析结果）".to_string()
        } else if let Numbering::Main(parts) = numbering(heading) {
            tops.get(&parts[0])
                .cloned()
                .unwrap_or_else(|| heading.to_string())
        } else if !own.is_empty() || matches!(numbering(heading), Numbering::Appendix) {
            heading.to_string()
        } else if current.is_empty() {
            if heading == "（文首，无标题）" {
                "文首正文".into()
            } else {
                heading.to_string()
            }
        } else {
            current.clone()
        };
        if current != title || units.is_empty() {
            units.push((title.clone(), Vec::new()));
        }
        current = title;
        units.last_mut().unwrap().1.push(item);
    }
    units
}

fn request_step(
    raw: &Value,
    values: &BTreeMap<String, String>,
    evidence: &Value,
    items: Vec<Value>,
    title: &str,
    step_id: &str,
    fallback: bool,
    staged: bool,
) -> CoreResult<Value> {
    let references: Vec<String> = items
        .iter()
        .map(|item| text(item, "reference").to_string())
        .collect();
    let partial = items.iter().any(|item| item["complete"] != true);
    let mut omitted = evidence["omitted"].as_array().cloned().unwrap_or_default();
    for item in evidence["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            !references
                .iter()
                .any(|reference| reference == text(item, "reference"))
        })
    {
        omitted.push(json!({"paperId":item["paperId"],"attachmentKey":item["attachmentKey"],"section":item["section"],"reason":if focus_of(raw).is_empty(){"other-reading-part"}else{"not-in-step-focus"}}));
    }
    let segment = json!({"items":items,"source":evidence["source"],"level":evidence["level"],"omitted":omitted,"truncated":partial,"maxCharacters":evidence["maxCharacters"]});
    let (mut context, _, _) = step_context(&segment, &[])?;
    context["notice"] = json!("items 是本步骤实际发送的正文范围。rangeCharacters 标明连续分块位置，其他范围在其他步骤提供；本步骤没有某项内容不代表论文没有报告。页码只有 pageLinkable 为 true 才能链接。");
    let mut replaced = values.clone();
    replaced.insert(
        "evidence".into(),
        manifest(&segment, &references, !focus_of(raw).is_empty(), fallback),
    );
    let body = templates::render(text(raw, "prompt"), &replaced)?;
    let prompt = format!(
        "{}\n\n{}",
        body.trim(),
        stage_rules(
            &segment,
            values
                .get("language")
                .map(String::as_str)
                .unwrap_or("简体中文"),
            staged
        )
    );
    Ok(
        json!({"id":step_id,"templateStepId":raw["id"],"title":title,"kind":"stage","status":"pending","attempts":0,"focus":raw["focus"],"focusFallback":fallback,"references":references,"evidenceCharacters":context["characters"],"prompt":prompt,"context":context}),
    )
}

/// Return the source coverage, actual steps and a reviewable call plan before inference.
pub(super) fn build(
    template: &Value,
    values: &BTreeMap<String, String>,
    source: &Value,
    budget: u64,
) -> CoreResult<(Value, Vec<Value>, Value)> {
    let chapters = template["id"] == "builtin-detailed" && template["overridden"] != true;
    let staged = text(template, "mode") != "single";
    let mut steps = Vec::new();
    let mut expected = HashSet::new();
    let mut units = Vec::new();
    if chapters {
        for (unit_index, (title, items)) in chapter_units(source).into_iter().enumerate() {
            for item in &items {
                expected.insert(text(item, "reference").to_string());
            }
            let parts = batches(&items, budget as usize);
            units.push(json!({"title":title,"parts":parts.len(),"kind":if source["level"]=="fulltext-pdf-text" {"continuous-text"} else {"source-heading"}}));
            let raw = json!({"id":format!("unit-{}",unit_index+1),"focus":[],"prompt":format!("请讲解文献《{{{{title}}}}》的“{title}”所提供的正文范围。读者有领域通用基础，但没有这个小方向的基础。\n\n{{{{evidence}}}}\n\n围绕本部分的作用、关键概念与论证、方法和技术细节、后续阅读需要的基础组织讲解。有公式、定义、实验或图表时说明其含义及与结论的关系。使用清楚的 Markdown 小标题，不寒暄、不重复题目，不补写其他部分。")});
            let count = parts.len();
            for (part, batch) in parts.into_iter().enumerate() {
                let label = if count > 1 {
                    format!("{title}（第 {}/{count} 部分）", part + 1)
                } else {
                    title.clone()
                };
                steps.push(request_step(
                    &raw,
                    values,
                    source,
                    batch,
                    &label,
                    &format!("unit-{}-part-{}", unit_index + 1, part + 1),
                    false,
                    true,
                )?);
            }
        }
        let merge_prompt = format!("{ACADEMIC_READING_PROMPT}\n\n论文题录：\n- 标题：{{{{title}}}}\n- 作者：{{{{authors}}}}\n- 年份：{{{{year}}}}\n- 期刊或会议：{{{{journal}}}}\n- DOI：{{{{doi}}}}\n- 我的研究问题：{{{{researchQuestion}}}}\n\n以下是按实际正文范围连续读取后得到的阶段材料。原文章节只用于内部读取，最终笔记严格采用上面的九节结构：\n\n{{{{stageResults}}}}\n\n只依据这些阶段材料与题录整合，不补造未提供的信息。来源与覆盖详情由工作站单独保存，不在正文逐段加入类型标签或冗长的 E 编号清单。只输出最终九节笔记。");
        steps.push(json!({"id":"reading-overview","title":"九节阅读笔记整合","kind":"merge","status":"pending","attempts":0,"references":[],"evidenceCharacters":0,"prompt":null,"mergePrompt":merge_prompt,"forceLanguage":"简体中文"}));
    } else {
        for raw in template["steps"].as_array().into_iter().flatten() {
            let (items, fallback) = selected(source, &focus_of(raw));
            for item in &items {
                expected.insert(text(item, "reference").to_string());
            }
            let parts = if staged {
                batches(&items, budget as usize)
            } else {
                vec![sampled(&items, budget as usize)]
            };
            let count = parts.len();
            for (part, batch) in parts.into_iter().enumerate() {
                let title = if count > 1 {
                    format!("{}（第 {}/{count} 部分）", text(raw, "title"), part + 1)
                } else {
                    text(raw, "title").to_string()
                };
                let step_id = if count > 1 {
                    format!("{}-part-{}", text(raw, "id"), part + 1)
                } else {
                    text(raw, "id").to_string()
                };
                steps.push(request_step(
                    raw, values, source, batch, &title, &step_id, fallback, staged,
                )?);
            }
        }
        if text(template, "mode") == "staged-merge" {
            steps.push(json!({"id":"merge","title":template["merge"]["title"],"kind":"merge","status":"pending","attempts":0,"references":[],"evidenceCharacters":0,"prompt":null}));
        }
    }
    if steps.is_empty() || steps.len() > MAX_READING_STEPS {
        return Err(format!("AI总结：本次连续阅读需要 {} 次调用，支持最多 {MAX_READING_STEPS} 次。请提高每步证据篇幅或缩小模板范围后重新检查；尚未调用模型。", steps.len()));
    }
    let mut ranges: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    for item in steps
        .iter()
        .flat_map(|step| step["context"]["items"].as_array().into_iter().flatten())
    {
        ranges
            .entry(text(item, "reference").to_string())
            .or_default()
            .push((
                item["rangeCharacters"]["start"].as_u64().unwrap_or(0) as usize,
                item["rangeCharacters"]["end"].as_u64().unwrap_or(0) as usize,
            ));
    }
    let mut evidence = source.clone();
    let mut sections = source["sections"].as_array().cloned().unwrap_or_default();
    let mut characters = 0usize;
    let mut truncated = source["truncated"] == true;
    for item in source["items"].as_array().into_iter().flatten() {
        let reference = text(item, "reference");
        let total = text(item, "quote").chars().count();
        let mut spans = ranges.remove(reference).unwrap_or_default();
        spans.sort_unstable();
        let mut used = 0usize;
        let mut end = 0usize;
        for (start, next) in &spans {
            used += next.saturating_sub(end.max(*start));
            end = end.max(*next);
        }
        characters += used;
        let complete = used >= total && item["complete"] == true;
        let reason = if expected.contains(reference) {
            "context-budget"
        } else {
            "not-in-template-focus"
        };
        truncated |= expected.contains(reference) && !complete;
        let row = if let Some(index) = sections
            .iter()
            .position(|section| text(section, "reference") == reference)
        {
            &mut sections[index]
        } else {
            sections.push(json!({"reference":reference,"heading":item["section"],"sectionId":item["sectionId"],"role":item["role"],"pages":item["pages"],"pagesLinkable":item["pageLinkable"],"totalCharacters":total}));
            sections.last_mut().unwrap()
        };
        row["included"] = json!(used > 0);
        row["complete"] = json!(complete);
        row["characters"] = json!(used);
        row["ranges"] = json!(spans
            .iter()
            .map(|(start, end)| json!({"start":start,"end":end}))
            .collect::<Vec<_>>());
        if used == 0 {
            row["reason"] = json!(reason);
        }
    }
    evidence["sections"] = json!(sections);
    evidence["truncated"] = json!(truncated);
    evidence["characters"] = json!(characters);
    evidence["source"]["characters"] = json!(characters);
    evidence["source"]["truncated"] = json!(truncated);
    evidence["source"]["readingStrategy"] = json!(if chapters {
        "chapters"
    } else if staged {
        "continuous-parts"
    } else {
        "single-budgeted"
    });
    evidence["source"]["unitLabel"] = json!(if source["level"] == "fulltext-pdf-text" {
        "页/正文片段"
    } else {
        "正文片段"
    });
    let plan_steps: Vec<Value> = steps.iter().map(|step| json!({"id":step["id"],"title":step["title"],"kind":step["kind"],"evidenceCharacters":step["evidenceCharacters"]})).collect();
    let prompt_sha256 = if chapters {
        json!(hash(ACADEMIC_READING_PROMPT.as_bytes()))
    } else {
        Value::Null
    };
    let fingerprint = hash(json!({"source":source["source"]["evidenceFingerprint"],"template":template["fingerprint"],"readingPromptSha256":prompt_sha256,"maxCharacters":budget,"steps":plan_steps}).to_string().as_bytes());
    let plan = json!({"fingerprint":fingerprint,"calls":steps.len(),"stepCount":steps.len(),"steps":plan_steps,"units":units,"maxCharacters":budget,"sourceCharacters":source["totalCharacters"],"characters":characters,"complete":!truncated,"strategy":evidence["source"]["readingStrategy"],"readingPromptSha256":prompt_sha256,"outputStructure":if chapters{"academic-reading-nine-sections"}else{"template"},"excludedPassages":source["source"]["excludedPassages"]});
    Ok((evidence, steps, plan))
}

/// A malformed nine-section result stays a failed integration step. Its raw output is
/// retained, and a retry does not repeat the completed source-reading steps.
pub(super) fn validate_academic_note(note: &str) -> Result<(), String> {
    let required = [
        "论文基本信息",
        "整体概括",
        "方法",
        "数据集",
        "实验结果",
        "局限",
        "启发",
        "术语",
        "一句话总结",
    ];
    let mut headings = Vec::new();
    let mut fence = false;
    let mut display = false;
    let mut bold = 0;
    for line in note.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        if trimmed == "$$" {
            display = !display;
            continue;
        }
        if display {
            continue;
        }
        if trimmed.contains("$$") {
            return Err("块级公式的 $$ 必须单独占行，公式前后保留空行。".into());
        }
        let mut dollars = 0;
        let mut escaped = false;
        for character in line.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            if character == '\\' {
                escaped = true;
                continue;
            }
            if character == '$' {
                dollars += 1;
            }
        }
        if dollars % 2 != 0 {
            return Err("存在未闭合的行内数学公式。".into());
        }
        bold += trimmed.matches("**").count();
        let hashes = trimmed
            .chars()
            .take_while(|character| *character == '#')
            .count();
        if hashes > 4 {
            return Err("标题层级不能超过四级。".into());
        }
        if hashes > 0 && trimmed[hashes..].starts_with(' ') {
            headings.push(trimmed[hashes..].trim().to_string());
        }
        if ["<div", "<p>", "<h1", "<h2", "<table", "<script", "<details"]
            .iter()
            .any(|tag| trimmed.to_lowercase().contains(tag))
        {
            return Err("最终阅读笔记应使用标准 Markdown，不能包含网页标签。".into());
        }
    }
    if fence || display || bold % 2 != 0 {
        return Err("存在未闭合的代码块、公式块或加粗标记。".into());
    }
    let mut position = 0;
    for name in required {
        let Some(offset) = headings[position..]
            .iter()
            .position(|heading| heading.contains(name))
        else {
            return Err(format!("九节阅读笔记缺少按顺序排列的“{name}”标题。"));
        };
        position += offset + 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuous_parts_keep_unicode_and_the_latter_half() {
        let quote = format!(
            "{}\n\n{}",
            "方法前文。".repeat(900),
            "结果后文与公式 $x=1$。".repeat(700)
        );
        let item = json!({"reference":"E1","quote":quote,"complete":true});
        let parts = split_item(&item, 2000);
        assert!(parts.len() > 2);
        assert!(parts
            .iter()
            .all(|part| text(part, "quote").chars().count() <= 2000));
        let joined: String = parts.iter().map(|part| text(part, "quote")).collect();
        assert_eq!(joined, quote);
        assert!(text(parts.last().unwrap(), "quote").contains("结果后文"));
    }

    #[test]
    fn parsed_subsections_stay_under_real_top_level_headings() {
        let source = json!({"level":"fulltext-mineru","outline":["1. Introduction","2. Methodology"],"items":[
            {"section":"1.1 Motivation","quote":"intro","reference":"E1"},
            {"section":"2.1 Calibration","quote":"method first","reference":"E2"},
            {"section":"Table 1. Parameters","quote":"method table","reference":"E3"},
            {"section":"2.2 Inference","quote":"method latter","reference":"E4"}
        ]});
        let units = chapter_units(&source);
        assert_eq!(units.len(), 2);
        assert_eq!(units[1].0, "2. Methodology");
        assert_eq!(units[1].1.len(), 3);
        let pages = chapter_units(
            &json!({"level":"fulltext-pdf-text","items":[{"section":"第 1 页"},{"section":"第 2 页"}]}),
        );
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].0, "连续正文");
    }
}
