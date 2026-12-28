//! Compact only the outbound evidence. The local record retains full provenance.
use serde_json::{json, Map, Value};

const SCIENCE_FIELDS: [&str; 4] = ["quote", "text", "abstract", "equationQuote"];

fn contains_formula(passage: &str, formula: &str) -> bool {
    let normalize = |text: &str| {
        let body = text.trim().trim_matches('$').trim();
        if body.contains("\\text") || body.contains("\\mbox") { body.to_string() }
        else { body.split_whitespace().collect::<Vec<_>>().join(" ") }
    };
    let key = normalize(formula);
    if key.is_empty() { return false; }
    if normalize(passage) == key { return true; }
    // Compare complete math blocks. A prefix such as x^2 is not the formula x^20.
    let bytes = passage.as_bytes();
    let escaped = |at: usize| bytes[..at].iter().rev().take_while(|byte| **byte == b'\\').count() % 2 == 1;
    let mut cursor = 0;
    while cursor < bytes.len() {
        if bytes[cursor] != b'$' || escaped(cursor) { cursor += 1; continue; }
        let width = if bytes.get(cursor + 1) == Some(&b'$') { 2 } else { 1 };
        let start = cursor + width;
        let delimiter = if width == 2 { "$$" } else { "$" };
        let mut search = start;
        let mut closed = false;
        while let Some(offset) = passage[search..].find(delimiter) {
            let end = search + offset;
            if escaped(end) || (width == 1 && (bytes.get(end + 1) == Some(&b'$') || bytes.get(end.wrapping_sub(1)) == Some(&b'$'))) {
                search = end + width;
                continue;
            }
            if normalize(&passage[start..end]) == key { return true; }
            cursor = end + width;
            closed = true;
            break;
        }
        if !closed { cursor = start; }
    }
    false
}

fn compact_snapshot(snapshot: &Value) -> Value {
    let Some(fields) = snapshot.as_object() else { return snapshot.clone() };
    let mut out = Map::new();
    for key in ["paperId", "attachmentKey", "contentSha256", "attachmentSha256", "sourceFacts", "page", "pages", "pageLinkable", "pagesLinkable", "parserPage", "title", "quote", "text"] {
        if let Some(value) = fields.get(key) { out.insert(key.into(), value.clone()); }
    }
    Value::Object(out)
}

fn source_reference(snapshot: &Value, snapshots: &mut Vec<Value>) -> String {
    let compact = compact_snapshot(snapshot);
    let index = snapshots.iter().position(|entry| *entry == compact).unwrap_or_else(|| {
        snapshots.push(compact);
        snapshots.len() - 1
    });
    format!("S{}", index + 1)
}

fn same_part(left: &Value, right: &Value) -> bool {
    ["paperId", "attachmentKey", "page", "parserPage", "pageLinkable", "quote", "text", "equationQuote"]
        .iter().all(|key| left[*key] == right[*key])
}

fn compact_row(value: &mut Value, snapshots: &mut Vec<Value>, parent_quote: Option<&str>, parent_equation: Option<&str>, preserve_prose_formulas: bool) {
    let Some(row) = value.as_object_mut() else { return };
    // These fields describe indexing and local storage, not the selected paper passage.
    for key in ["id", "blockIndex", "sectionId", "parserVersion", "libraryIdentity", "cache", "index", "listing", "retrieval", "retrievalRole", "parserText", "raw", "rects"] { row.remove(key); }
    let mut references = Vec::new();
    for key in ["snapshot", "sourceSnapshot", "selectionSnapshot"] {
        if let Some(snapshot) = row.remove(key).filter(|value| value.is_object()) {
            let reference = source_reference(&snapshot, snapshots);
            if !references.contains(&reference) { references.push(reference); }
        }
    }
    if !references.is_empty() {
        row.insert("sourceRefs".into(), json!(references));
        row.remove("contentSha256");
        row.remove("attachmentSha256");
    }
    if row.get("text").is_some_and(|text| row.get("quote") == Some(text)) { row.remove("text"); }
    let quote = row.get("quote").and_then(Value::as_str).map(str::to_string);
    let equation = row.get("equationQuote").and_then(Value::as_str).map(str::to_string);
    if let Some(formulas) = row.get_mut("formulas").and_then(Value::as_array_mut) {
        formulas.retain(|formula| !formula.as_str().is_some_and(|formula| {
            equation.as_deref().is_some_and(|equation| contains_formula(equation, formula))
                || parent_equation.is_some_and(|parent| contains_formula(parent, formula))
                || !preserve_prose_formulas && (quote.as_deref().is_some_and(|quote| contains_formula(quote, formula))
                    || parent_quote.is_some_and(|parent| contains_formula(parent, formula)))
        }));
        if formulas.is_empty() { row.remove("formulas"); }
    }
    if let Some(parent) = parent_quote {
        for key in ["quote", "text"] {
            if let Some(text) = row.get(key).and_then(Value::as_str).filter(|text| !text.is_empty()) {
                if let Some(start_byte) = parent.find(text) {
                    let start = parent[..start_byte].chars().count();
                    let end = start + text.chars().count();
                    row.remove(key);
                    row.insert(format!("{key}Range"), json!([start, end]));
                }
            }
        }
    }
    // Neighbours are already present in an equation's ordered parts in ordinary reads.
    if let Some(Value::Array(neighbours)) = row.remove("neighbours") {
        let parts = row.get("parts").and_then(Value::as_array).cloned().unwrap_or_default();
        let unique: Vec<_> = neighbours.into_iter().filter(|neighbour| !parts.iter().any(|part| same_part(neighbour, part))).collect();
        if !unique.is_empty() { row.insert("neighbours".into(), Value::Array(unique)); }
    }
    for key in ["items", "parts", "neighbours", "sections", "segments", "sources"] {
        if let Some(children) = row.get_mut(key).and_then(Value::as_array_mut) {
            for child in children { compact_row(child, snapshots, quote.as_deref(), equation.as_deref().or(parent_equation), preserve_prose_formulas); }
        }
    }
    let parent_identity = ["paperId", "attachmentKey", "sourceRefs", "section"].map(|key| (key, row.get(key).cloned()));
    for key in ["parts", "neighbours"] {
        for child in row.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(part) = child.as_object_mut() {
                for (identity, parent) in &parent_identity {
                    if parent.is_some() && part.get(*identity) == parent.as_ref() { part.remove(*identity); }
                }
                if let Some(facts) = part.get_mut("sourceFacts").and_then(Value::as_object_mut) {
                    facts.retain(|key, _| matches!(key.as_str(), "页码说明"|"公式页码说明"|"解析页码提示"));
                    if facts.is_empty() { part.remove("sourceFacts"); }
                }
            }
        }
    }
    if let Some(selection) = row.get_mut("selection") { compact_row(selection, snapshots, quote.as_deref(), equation.as_deref().or(parent_equation), preserve_prose_formulas); }
}

fn collect_formula_texts(value: &mut Value, formulas: &mut Vec<String>) {
    match value {
        Value::Object(fields) => {
            if let Some(Value::Array(entries)) = fields.remove("formulas") {
                let mut references = Vec::new();
                let mut other = Vec::new();
                for formula in entries {
                    if let Some(text) = formula.as_str() {
                        let index = formulas.iter().position(|entry| entry == text).unwrap_or_else(|| {
                            formulas.push(text.to_string()); formulas.len() - 1
                        });
                        let reference = format!("F{}", index + 1);
                        if !references.contains(&reference) { references.push(reference); }
                    } else { other.push(formula); }
                }
                if !references.is_empty() { fields.insert("formulaRefs".into(), json!(references)); }
                if !other.is_empty() { fields.insert("formulas".into(), Value::Array(other)); }
            }
            for key in ["items", "parts", "neighbours", "sections", "segments", "sources", "selection"] {
                if let Some(child) = fields.get_mut(key) { collect_formula_texts(child, formulas); }
            }
        }
        Value::Array(children) => for child in children { collect_formula_texts(child, formulas); },
        _ => {}
    }
}

fn collect_source_facts(value: &mut Value, groups: &mut Vec<Value>) {
    match value {
        Value::Object(fields) => {
            if let Some(facts) = fields.remove("sourceFacts").filter(Value::is_object) {
                let index = groups.iter().position(|entry| *entry == facts).unwrap_or_else(|| {
                    groups.push(facts); groups.len() - 1
                });
                fields.insert("sourceFactsRef".into(), json!(format!("SF{}", index + 1)));
            }
            for key in ["items", "parts", "neighbours", "sections", "segments", "sources", "selection", "sourceSnapshots"] {
                if let Some(child) = fields.get_mut(key) { collect_source_facts(child, groups); }
            }
        }
        Value::Array(children) => for child in children { collect_source_facts(child, groups); },
        _ => {}
    }
}

#[derive(Default)]
struct Budget {
    used: usize,
    limit: usize,
    omitted_passages: usize,
    omitted_characters: usize,
}

fn visit_science(value: &mut Value, budget: &mut Budget, equations: bool) -> Result<(), String> {
    match value {
        Value::Object(fields) => {
            for key in SCIENCE_FIELDS {
                if (key == "equationQuote") != equations { continue; }
                let Some(text) = fields.get(key).and_then(Value::as_str) else { continue };
                let size = text.chars().count();
                if budget.used + size <= budget.limit { budget.used += size; }
                else if equations { return Err("已选公式正文超过当前资料预算，请提高预算或选择具体公式；公式没有被截断，问题尚未发送。".into()); }
                else {
                    budget.omitted_passages += 1;
                    budget.omitted_characters += size;
                    fields.remove(key);
                    fields.insert(format!("{key}OmittedForBudget"), Value::Bool(true));
                    // Ranges refer to the selected parent quote. They cannot survive its omission.
                    for child_key in ["items", "parts", "neighbours", "sections", "segments", "sources"] {
                        for child in fields.get_mut(child_key).and_then(Value::as_array_mut).into_iter().flatten() {
                            if let Some(part) = child.as_object_mut() {
                                if part.remove("quoteRange").is_some() { part.insert("quoteOmittedForBudget".into(), Value::Bool(true)); }
                                if part.remove("textRange").is_some() { part.insert("textOmittedForBudget".into(), Value::Bool(true)); }
                            }
                        }
                    }
                }
            }
            if equations {
                if let Some(formulas) = fields.get("formulas").and_then(Value::as_array) {
                    let size: usize = formulas.iter().filter_map(Value::as_str).map(|formula| formula.chars().count()).sum();
                    if budget.used + size > budget.limit { return Err("已选公式正文超过当前资料预算，请提高预算或选择具体公式；公式没有被截断，问题尚未发送。".into()); }
                    budget.used += size;
                }
            }
            for key in ["items", "parts", "neighbours", "sections", "segments", "sources", "selection", "sourceSnapshots", "formulaTexts"] {
                if let Some(child) = fields.get_mut(key) { visit_science(child, budget, equations)?; }
            }
        }
        Value::Array(children) => for child in children { visit_science(child, budget, equations)?; },
        _ => {}
    }
    Ok(())
}

pub(crate) fn compact(evidence: Value, limit: usize) -> Result<(Value, Value), String> {
    let (compact, budget) = compact_once(evidence.clone(), limit, false)?;
    if budget["omittedPassages"] == 0 { return Ok((compact, budget)); }
    // A formula deduplicated against prose must survive when that prose is omitted.
    // Rebuild from the original evidence, reserving these complete formulas first.
    compact_once(evidence, limit, true)
}

fn compact_once(mut evidence: Value, limit: usize, preserve_prose_formulas: bool) -> Result<(Value, Value), String> {
    let mut snapshots = Vec::new();
    if let Some(row) = evidence.as_object_mut() {
        for key in ["notice", "scope", "sourcesOnly"] { row.remove(key); }
        if let Some(existing) = row.remove("sourceSnapshots").and_then(|value| value.as_array().cloned()) {
            for snapshot in existing { source_reference(&snapshot, &mut snapshots); }
        }
    }
    compact_row(&mut evidence, &mut snapshots, None, None, preserve_prose_formulas);
    let mut formulas = Vec::new();
    collect_formula_texts(&mut evidence, &mut formulas);
    if let Some(row) = evidence.as_object_mut() {
        if !formulas.is_empty() {
            row.insert("formulaTexts".into(), Value::Array(formulas.into_iter().enumerate().map(|(index, formula)| json!({"reference":format!("F{}",index+1),"equationQuote":formula})).collect()));
        }
        if !snapshots.is_empty() {
            row.insert("sourceSnapshots".into(), Value::Array(snapshots.into_iter().enumerate().map(|(index, mut snapshot)| {
                if let Some(fields) = snapshot.as_object_mut() { fields.insert("reference".into(), json!(format!("S{}", index + 1))); }
                snapshot
            }).collect()));
        }
    }
    let mut fact_groups = Vec::new();
    collect_source_facts(&mut evidence, &mut fact_groups);
    if !fact_groups.is_empty() {
        evidence["sourceFactGroups"] = Value::Array(fact_groups.into_iter().enumerate().map(|(index, facts)| json!({"reference":format!("SF{}",index+1),"facts":facts})).collect());
    }
    let mut budget = Budget { limit, ..Budget::default() };
    if evidence["bundleKind"]=="journal-club-synthesis"&&evidence["readingRecordBudget"]["formatVersion"]==1&&evidence["readingRecordBudget"]["recordsInPrompt"]==true {
        let captions=evidence["figureRecommendationPlan"]["candidates"].as_array().ok_or("组会实际图注发送计划损坏。")?.iter().map(|candidate|candidate["captionReference"].clone()).collect::<Vec<_>>();
        for item in evidence["items"].as_array_mut().into_iter().flatten().filter(|item|item["candidateId"].is_string()) {
            if captions.contains(&item["reference"]){continue;}
            if let Some(quote)=item.as_object_mut().and_then(|fields|fields.remove("quote")).and_then(|value|value.as_str().map(str::to_owned)) {
                budget.omitted_passages+=1;budget.omitted_characters+=quote.chars().count();
                item["quoteOmittedForBudget"]=json!(true);
                item["budgetOmissionReason"]=json!("journal-club-candidate-budget");
            }
        }
    }
    // Formula strings take priority. Only whole surrounding passages can be omitted.
    visit_science(&mut evidence, &mut budget, true)?;
    visit_science(&mut evidence, &mut budget, false)?;
    let mut provided = Vec::new();
    let mut omitted = Vec::new();
    let mut partial = Vec::new();
    for item in evidence["items"].as_array().into_iter().flatten() {
        let Some(reference) = item["reference"].as_str() else { continue };
        if has_science(item, &evidence, &evidence) { provided.push(reference.to_string()); } else { omitted.push(reference.to_string()); }
        if has_omitted_prose(item) { partial.push(reference.to_string()); }
    }
    let receipt = json!({"limitCharacters":limit,"scientificCharacters":budget.used,"omittedPassages":budget.omitted_passages,"omittedCharacters":budget.omitted_characters,"providedReferences":provided,"omittedReferences":omitted,"omittedPassageReferences":partial});
    if let Some(row) = evidence.as_object_mut() {
        if budget.omitted_passages > 0 {
            row.insert("partialCoverage".into(), Value::Bool(true));
            row.insert("budgetNote".into(), json!(format!("当前资料预算为 {limit} 字符；已保留公式正文，另有 {} 段周边原文未提供。未提供的原文不能写成论文没有报告。", budget.omitted_passages)));
        }
    }
    Ok((evidence, receipt))
}

fn supplied_quote(row: &Value, parent: &Value, evidence: &Value) -> String {
    if let Some(text) = row["quote"].as_str().filter(|text| !text.is_empty()).or(row["text"].as_str().filter(|text| !text.is_empty())) { return text.to_string(); }
    if let Some(range) = row["quoteRange"].as_array().or(row["textRange"].as_array()) {
        if let (Some(start), Some(end), Some(quote)) = (range.first().and_then(Value::as_u64), range.get(1).and_then(Value::as_u64), parent["quote"].as_str()) {
            if start <= end && end <= quote.chars().count() as u64 { return quote.chars().skip(start as usize).take((end-start) as usize).collect(); }
        }
    }
    row["formulaRefs"].as_array().into_iter().flatten().filter_map(|reference| {
        evidence["formulaTexts"].as_array().into_iter().flatten().find(|formula| formula["reference"] == *reference).and_then(|formula| formula["equationQuote"].as_str())
    }).collect::<Vec<_>>().join("\n\n")
}

fn has_science(row: &Value, parent: &Value, evidence: &Value) -> bool {
    !supplied_quote(row, parent, evidence).is_empty() || row["equationQuote"].as_str().is_some_and(|quote| !quote.is_empty()) || row["abstract"].as_str().is_some_and(|text| !text.is_empty())
        || ["parts", "neighbours", "sections", "segments"].iter().any(|key| row[*key].as_array().into_iter().flatten().any(|part| has_science(part, row, evidence)))
}

fn has_omitted_prose(row: &Value) -> bool {
    row["quoteOmittedForBudget"] == true || row["textOmittedForBudget"] == true || row["abstractOmittedForBudget"] == true
        || ["parts", "neighbours", "sections", "segments"].iter().any(|key| row[*key].as_array().into_iter().flatten().any(has_omitted_prose))
}

/// Citation metadata remains local; only passages actually present in the final
/// prompt may retain a usable link after a budget omission.
pub(crate) fn citation_context(context: &Value, evidence: &Value) -> Value {
    let mut kept = context.clone();
    kept["partialCoverage"] = evidence["partialCoverage"].clone();
    if let Some(items) = kept.get_mut("items").and_then(Value::as_array_mut) {
        for (index, item) in items.iter_mut().enumerate() {
            let sent = &evidence["items"][index];
            item["quote"] = json!(supplied_quote(sent, evidence, evidence));
            if sent["equationQuote"].as_str().is_none() { item["equationQuote"] = Value::Null; }
            for key in ["parts", "neighbours"] {
                if let Some(parts) = item.get_mut(key).and_then(Value::as_array_mut) {
                    for (part_index, part) in parts.iter_mut().enumerate() {
                        let old_quote = part["quote"].as_str().unwrap_or("").to_string();
                        let body = if !old_quote.is_empty() && sent["quote"].as_str().is_some_and(|quote| quote.contains(&old_quote)) { old_quote }
                        else if key == "parts" || parts_length_matches(context, evidence, index, key) { supplied_quote(&sent[key][part_index], sent, evidence) }
                        else { String::new() };
                        part["quote"] = json!(body);
                    }
                }
            }
        }
        items.retain(|item| item["quote"].as_str().is_some_and(|quote| !quote.is_empty()) || item["equationQuote"].as_str().is_some_and(|quote| !quote.is_empty()) || ["parts","neighbours"].iter().any(|key| item[*key].as_array().into_iter().flatten().any(|part| part["quote"].as_str().is_some_and(|quote| !quote.is_empty()))));
    }
    for key in ["segments", "sections"] {
        if let Some(rows) = kept.get_mut(key).and_then(Value::as_array_mut) {
            for (index, row) in rows.iter_mut().enumerate() {
                let body = supplied_quote(&evidence[key][index], evidence, evidence);
                row[if key == "sections" { "text" } else { "quote" }] = json!(body);
                if key == "sections" && body.is_empty() { row["included"] = Value::Bool(false); }
            }
            if key == "segments" { rows.retain(|row| row["quote"].as_str().is_some_and(|quote| !quote.is_empty())); }
        }
    }
    kept["quote"] = json!(supplied_quote(evidence, &Value::Null, evidence));
    if evidence["quote"].as_str().is_none() && evidence["text"].as_str().is_none() { kept["pageLinkable"] = Value::Bool(false); }
    kept
}

fn parts_length_matches(context: &Value, evidence: &Value, item: usize, key: &str) -> bool {
    context["items"][item][key].as_array().map(Vec::len) == evidence["items"][item][key].as_array().map(Vec::len)
}

#[cfg(test)]
mod tests {
    use super::contains_formula;

    #[test]
    fn math_spacing_never_merges_tex_control_words_or_text_labels() {
        assert!(contains_formula(r"$\alpha x$", r"\alpha   x"));
        assert!(!contains_formula(r"$\alpha x$", r"\alphax"));
        assert!(!contains_formula(r"$\text{A B}=x$", r"\text{AB}=x"));
        assert!(!contains_formula("$x^20$", "$x^2$"));
        assert!(!contains_formula("$xy$", "$x$"));
        assert!(contains_formula("Before $$x^2$$ after", "$x^2$"));
        assert!(contains_formula("Before $x$ and $y$ after", "$y$"));
        assert!(!contains_formula(r"A price is \$x and not math", "$x$"));
    }
}
