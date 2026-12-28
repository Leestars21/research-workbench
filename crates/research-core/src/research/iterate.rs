//! Iterative literature discovery: a plan of queries, several bounded rounds of keyword
//! search and citation expansion, and a record of what each round actually did.
//!
//! A round is one operation, so the caller sees real progress and may stop between rounds.
//! What is planned next is decided by `next_step` from the state of the run alone; a model
//! may only contribute the initial plan (sub-questions and queries), which the caller passes
//! in. Rounds that were not executed are never reported, failed requests stay failures with
//! an unknown count, and nothing is imported into Zotero.

use super::graph::{short_id, work_facts};
use crate::{
    context::retrieval_terms,
    discovery::{crossref_paper, doi_work_path, safe_id},
    err, id, now, text, Core, CoreResult,
};
use chrono::{Duration, Utc};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;

const SOURCES: [&str; 2] = ["OpenAlex", "Crossref"];
/// Candidates at least this relevant may seed citation expansion and query feedback.
const SEED_RELEVANCE: f64 = 0.5;
const ABSTRACT_KEPT: usize = 1500;

/// Interchangeable phrasings used to vary a query when no model wrote the plan.
const SYNONYMS: [&[&str]; 16] = [
    &["uncertainty quantification", "uncertainty analysis", "probabilistic analysis"],
    &["bayesian calibration", "bayesian inference", "bayesian model updating"],
    &["calibration", "parameter identification", "inverse problem"],
    &["surrogate model", "metamodel", "emulator"],
    &["machine learning", "deep learning", "neural network"],
    &["finite element", "numerical simulation"],
    &["reliability", "failure probability"],
    &["sensitivity analysis", "global sensitivity"],
    &["optimization", "optimisation"],
    &["composite", "laminate"],
    &["failure", "damage"],
    &["fatigue", "cyclic loading"],
    &["prediction", "estimation"],
    &["review", "survey"],
    &["validation", "verification"],
    &["stochastic", "probabilistic"],
];
/// English phrases of the shared glossary that must stay together in a query.
const PHRASES: [&str; 5] = ["neural network", "machine learning", "deep learning", "finite element", "future work"];
/// Function words: left out of a query.
const STOP: [&str; 42] = [
    "the", "and", "for", "with", "that", "this", "from", "are", "was", "were", "what", "how", "which", "does", "did", "can", "into", "have", "has", "about", "their", "these", "those", "between", "using", "used", "there", "they", "its", "not", "but", "under", "over", "via", "toward", "towards", "through", "within", "among", "when", "where",
    "why",
];
/// Words of research prose that do not tell one topic from another: kept in a query, but
/// not counted when a candidate is compared with it.
const GENERIC: [&str; 22] = ["based", "paper", "papers", "study", "studies", "novel", "new", "approach", "approaches", "method", "methods", "analysis", "model", "models", "modeling", "modelling", "results", "effect", "effects", "application", "applications", "affect"];

/// English words of a text that can be searched for.
fn query_words(value: &str) -> Vec<String> {
    value
        .split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .map(|w| w.trim_matches('-').to_lowercase())
        .filter(|w| w.chars().count() >= 3 && w.is_ascii() && !w.chars().all(|c| c.is_ascii_digit()) && !STOP.contains(&w.as_str()))
        .collect()
}
/// The words of a query or title that carry its topic.
fn words(value: &str) -> Vec<String> {
    query_words(value).into_iter().filter(|w| !GENERIC.contains(&w.as_str())).collect()
}
fn mostly_ascii(value: &str) -> bool {
    let letters = value.chars().filter(|c| c.is_alphabetic()).count();
    letters > 0 && value.chars().filter(|c| c.is_ascii_alphabetic()).count() * 10 >= letters * 8
}
fn unique_push(list: &mut Vec<String>, value: String) {
    if !value.is_empty() && !list.iter().any(|v| v.eq_ignore_ascii_case(&value)) {
        list.push(value);
    }
}

/// A short keyword query for one (sub-)question, and how it was obtained.
fn keyword_query(part: &str) -> (String, &'static str, String) {
    if mostly_ascii(part) {
        let mut kept: Vec<String> = Vec::new();
        for word in query_words(part) {
            if kept.len() < 8 {
                unique_push(&mut kept, word);
            }
        }
        if kept.is_empty() {
            return (part.trim().chars().take(200).collect(), "question", "原问题".into());
        }
        return (kept.join(" "), "question", "原问题去除虚词后的关键词".into());
    }
    let (_, expanded) = retrieval_terms(part);
    let matched: Vec<(&str, &str)> = expanded.iter().map(|e| (text(e, "term"), text(e, "searchedAs"))).collect();
    let mut kept: Vec<String> = Vec::new();
    // English words the user already wrote come first.
    for word in part.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).map(|w| w.trim_matches('-')).filter(|w| w.len() >= 3) {
        unique_push(&mut kept, word.to_lowercase());
    }
    let mut basis = Vec::new();
    for (term, english) in &matched {
        // "材料" inside "复合材料" is the same word, not a second concept.
        if matched.iter().any(|(other, _)| other != term && other.contains(term)) {
            continue;
        }
        let lower = english.to_lowercase();
        let chosen = PHRASES.iter().find(|p| lower.starts_with(**p)).map(|p| p.to_string()).unwrap_or_else(|| lower.split_whitespace().next().unwrap_or("").to_string());
        if kept.len() < 8 && !chosen.is_empty() {
            basis.push(format!("{term}→{chosen}"));
            unique_push(&mut kept, chosen);
        }
    }
    if kept.is_empty() {
        return (part.trim().chars().take(200).collect(), "question", "未能生成英文检索词，使用原文".into());
    }
    (kept.join(" "), "glossary", format!("内置术语表：{}", basis.join("、")))
}
fn synonym_variants(query: &str, limit: usize) -> Vec<(String, String)> {
    let lower = query.to_lowercase();
    let mut out = Vec::new();
    for group in SYNONYMS {
        if out.len() >= limit {
            break;
        }
        let Some(found) = group.iter().find(|member| {
            lower.find(**member).is_some_and(|at| {
                let before = lower[..at].chars().next_back().map_or(true, |c| !c.is_alphanumeric());
                let after = lower[at + member.len()..].chars().next().map_or(true, |c| !c.is_alphanumeric());
                before && after
            })
        }) else {
            continue;
        };
        if let Some(other) = group.iter().find(|member| *member != found && !lower.contains(**member)) {
            out.push((lower.replacen(found, other, 1), format!("内置同义词表：{found} → {other}")));
        }
    }
    out
}
/// A plan made without a model: sentence splitting, stop-word removal, the shared glossary
/// for Chinese terms and a small synonym table.
fn rule_plan(question: &str) -> Value {
    let parts: Vec<String> = question.split(['?', '？', ';', '；', '。', '\n']).map(str::trim).filter(|p| p.chars().count() >= 4).map(str::to_string).take(4).collect();
    let parts = if parts.is_empty() { vec![question.trim().to_string()] } else { parts };
    let mut queries: Vec<Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut notes = Vec::new();
    let mut add = |query: String, origin: &str, basis: String, queries: &mut Vec<Value>| {
        let key = query.to_lowercase();
        if !query.trim().is_empty() && !seen.contains(&key) && queries.len() < 8 {
            seen.push(key);
            queries.push(json!({"query":query,"origin":origin,"basis":basis}));
        }
    };
    for (index, part) in parts.iter().enumerate() {
        let (query, origin, basis) = keyword_query(part);
        if basis.contains("未能生成英文检索词") {
            notes.push(format!("“{}”没有可用的英文检索词：公开索引以英文文献为主，建议改写为英文或使用模型拆解。", part.chars().take(40).collect::<String>()));
        }
        add(query, if index == 0 { origin } else { "sub-question" }, basis, &mut queries);
    }
    if let Some(main) = queries.first().map(|q| text(q, "query").to_string()) {
        for (variant, basis) in synonym_variants(&main, 3) {
            add(variant, "synonym", basis, &mut queries);
        }
    }
    if parts.len() == 1 {
        notes.push("问题只有一个子句，未做拆解。".to_string());
    }
    json!({
        "question":question,"method":"rule-based",
        "subQuestions":if parts.len() > 1 { json!(parts) } else { json!([]) },
        "queries":queries,"notes":notes,
        "notice":"规则生成：按标点拆分子问题，去除虚词，中文术语按内置术语表换成英文检索词，并用内置同义词表生成变体。没有使用模型，开始前可以修改。"
    })
}
/// The plan a run starts from: the caller's (a model's or the user's) when it has queries,
/// otherwise the rule-based one.
fn normalized_plan(question: &str, given: Option<&Value>) -> Value {
    let Some(given) = given.filter(|g| g["queries"].as_array().is_some_and(|q| !q.is_empty())) else {
        return rule_plan(question);
    };
    let mut queries = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for entry in given["queries"].as_array().into_iter().flatten() {
        let query: String = entry.as_str().unwrap_or_else(|| text(entry, "query")).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
        if query.is_empty() || seen.contains(&query.to_lowercase()) || queries.len() >= 12 {
            continue;
        }
        seen.push(query.to_lowercase());
        let origin = match text(entry, "origin") {
            "" => "user",
            other => other,
        };
        queries.push(json!({"query":query,"origin":origin.chars().take(40).collect::<String>(),"basis":text(entry,"basis").chars().take(300).collect::<String>()}));
    }
    if queries.is_empty() {
        return rule_plan(question);
    }
    let sub: Vec<String> = given["subQuestions"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|s| s.trim().chars().take(300).collect::<String>()).filter(|s| !s.is_empty()).take(8).collect();
    let method = match text(given, "method") {
        "model" => "model",
        "rule-based" => "rule-based",
        _ => "user",
    };
    json!({"question":question,"method":method,"model":text(given,"model").chars().take(120).collect::<String>(),"subQuestions":sub,"queries":queries,"notes":given["notes"].as_array().cloned().unwrap_or_default().into_iter().filter(|n| n.is_string()).take(8).collect::<Vec<_>>()})
}

struct Budget {
    rounds: u64,
    requests: u64,
    candidates: u64,
    per_query: u64,
    queries_per_round: u64,
    seeds_per_round: u64,
}
fn budget(v: &Value) -> Budget {
    Budget {
        rounds: v["maxRounds"].as_u64().unwrap_or(3).clamp(1, 6),
        requests: v["maxRequests"].as_u64().unwrap_or(24).clamp(2, 80),
        candidates: v["maxCandidates"].as_u64().unwrap_or(120).clamp(10, 400),
        per_query: v["perQuery"].as_u64().unwrap_or(15).clamp(5, 40),
        queries_per_round: v["queriesPerRound"].as_u64().unwrap_or(3).clamp(1, 6),
        seeds_per_round: v["seedsPerRound"].as_u64().unwrap_or(2).clamp(1, 5),
    }
}
fn budget_json(b: &Budget) -> Value {
    json!({"maxRounds":b.rounds,"maxRequests":b.requests,"maxCandidates":b.candidates,"perQuery":b.per_query,"queriesPerRound":b.queries_per_round,"seedsPerRound":b.seeds_per_round})
}

/// Share of a query's significant words found in the title or abstract; the best query counts.
fn relevance(paper: &Value, queries: &[Vec<String>]) -> f64 {
    let hay = format!("{} {}", text(paper, "title"), text(paper, "abstract")).to_lowercase();
    queries
        .iter()
        .filter(|terms| !terms.is_empty())
        .map(|terms| terms.iter().filter(|t| hay.contains(t.as_str())).count() as f64 / terms.len() as f64)
        .fold(0.0, f64::max)
}
fn tier(score: f64) -> &'static str {
    if score >= 0.6 {
        "high"
    } else if score >= 0.3 {
        "medium"
    } else {
        "low"
    }
}
fn plan_terms(run: &Value) -> Vec<Vec<String>> {
    run["plan"]["queries"].as_array().into_iter().flatten().map(|q| words(text(q, "query"))).filter(|w| !w.is_empty()).collect()
}
fn items_of(run: &Value) -> &[Value] {
    run["items"].as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn rounds_of(run: &Value) -> &[Value] {
    run["rounds"].as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn requests_used(run: &Value) -> u64 {
    run["usage"]["requests"].as_u64().unwrap_or(0)
}

enum Step {
    Search(Vec<Value>),
    Citations(Vec<String>),
    Stop(&'static str, String),
}
impl Step {
    fn json(&self) -> Value {
        match self {
            Step::Search(queries) => json!({"kind":"search","queries":queries}),
            Step::Citations(seeds) => json!({"kind":"citations","seeds":seeds}),
            Step::Stop(reason, detail) => json!({"kind":"stop","reason":reason,"detail":detail}),
        }
    }
}
/// Highly relevant candidates that were not expanded yet and can be looked up in OpenAlex.
fn seed_candidates(run: &Value, wanted: usize) -> Vec<String> {
    let expanded: HashSet<&str> = run["expandedSeeds"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let mut ranked: Vec<&Value> = items_of(run)
        .iter()
        .filter(|p| p["relevanceScore"].as_f64().unwrap_or(0.0) >= SEED_RELEVANCE && !expanded.contains(text(p, "id")) && (!text(p, "openalexId").is_empty() || !text(p, "doi").is_empty()))
        .collect();
    ranked.sort_by(|a, b| {
        b["relevanceScore"].as_f64().unwrap_or(0.0).total_cmp(&a["relevanceScore"].as_f64().unwrap_or(0.0)).then(b["citationCount"].as_u64().unwrap_or(0).cmp(&a["citationCount"].as_u64().unwrap_or(0))).then(text(a, "id").cmp(text(b, "id")))
    });
    ranked.into_iter().take(wanted).map(|p| text(p, "id").to_string()).collect()
}
/// New queries from words that recur in the titles of the most relevant candidates and
/// that no executed query contained (pseudo-relevance feedback).
fn feedback_queries(run: &Value, wanted: usize) -> Vec<Value> {
    let executed: HashSet<String> = run["usedQueries"].as_array().into_iter().flatten().filter_map(Value::as_str).flat_map(words).collect();
    let mut top: Vec<&Value> = items_of(run).iter().filter(|p| p["relevanceScore"].as_f64().unwrap_or(0.0) >= SEED_RELEVANCE).collect();
    top.sort_by(|a, b| b["relevanceScore"].as_f64().unwrap_or(0.0).total_cmp(&a["relevanceScore"].as_f64().unwrap_or(0.0)).then(text(a, "id").cmp(text(b, "id"))));
    top.truncate(20);
    if top.len() < 3 {
        return Vec::new();
    }
    let mut frequency: HashMap<String, usize> = HashMap::new();
    for paper in &top {
        let unique: HashSet<String> = words(text(paper, "title")).into_iter().filter(|w| w.len() >= 5 && !executed.contains(w)).collect();
        for word in unique {
            *frequency.entry(word).or_default() += 1;
        }
    }
    let threshold = 2.max((top.len() + 4) / 5);
    let mut ranked: Vec<(String, usize)> = frequency.into_iter().filter(|(_, count)| *count >= threshold).collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let base: Vec<String> = run["plan"]["queries"].as_array().and_then(|q| q.first()).map(|q| words(text(q, "query"))).unwrap_or_default().into_iter().take(4).collect();
    if base.is_empty() {
        return Vec::new();
    }
    ranked
        .into_iter()
        .take(wanted)
        .map(|(word, count)| json!({"query":format!("{} {word}", base.join(" ")),"origin":"feedback","basis":format!("高相关候选题名中的高频词“{word}”（{count} / {} 篇）", top.len())}))
        .collect()
}
/// What the run does next, decided from its recorded state alone.
fn next_step(run: &Value) -> Step {
    let b = budget(&run["budget"]);
    let rounds = rounds_of(run);
    let requests = requests_used(run);
    if rounds.len() as u64 >= b.rounds {
        return Step::Stop("max-rounds", format!("已执行设定的 {} 轮", b.rounds));
    }
    if requests + 2 > b.requests {
        return Step::Stop("max-requests", format!("请求预算 {} 次已用 {requests} 次，不足以再执行一轮", b.requests));
    }
    if items_of(run).len() as u64 >= b.candidates {
        return Step::Stop("max-candidates", format!("候选已达到设定的上限 {} 篇", b.candidates));
    }
    let all_failed = |round: &Value| round["attempted"].as_u64().unwrap_or(0) > 0 && round["failed"] == round["attempted"];
    if rounds.last().is_some_and(all_failed) {
        return Step::Stop("sources-failed", "上一轮的全部来源请求都失败，为避免继续消耗预算而停止；失败不代表没有相关文献".into());
    }
    if rounds.len() >= 2 && rounds[rounds.len() - 2..].iter().all(|r| r["new"].as_u64().unwrap_or(0) == 0) {
        return Step::Stop("saturated", "连续两轮没有新增候选".into());
    }
    let pending: Vec<Value> = run["pendingQueries"].as_array().cloned().unwrap_or_default();
    if !pending.is_empty() {
        return Step::Search(pending.into_iter().take(b.queries_per_round as usize).collect());
    }
    let last_kind = rounds.last().map(|r| text(r, "kind")).unwrap_or("");
    let seeds = if run["expandCitations"] == false { Vec::new() } else { seed_candidates(run, b.seeds_per_round as usize) };
    let feedback = feedback_queries(run, 2);
    // Alternate the two ways of widening the search when both are available.
    if !seeds.is_empty() && (last_kind != "citations" || feedback.is_empty()) {
        return Step::Citations(seeds);
    }
    if !feedback.is_empty() {
        return Step::Search(feedback);
    }
    Step::Stop("no-further-queries", "计划内的查询已全部执行，没有可用于引用扩展的高相关候选，也没有可生成的新查询".into())
}

/// A multi-round run is `waiting` between rounds and `running` only while a round (or its
/// final report) is being produced. The lease is that transition: taking it fails when
/// another caller, in this or another process, holds it, and it is given back on every
/// exit path. A waiting run does not keep the workspace busy.
struct Lease<'a> {
    core: &'a Core,
    run_id: String,
}
impl<'a> Lease<'a> {
    /// `Ok(Err(state))` when the run is not waiting; the state is empty when it does not exist.
    fn claim(core: &'a Core, run_id: &str) -> CoreResult<Result<Self, String>> {
        let db = core.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        // The shared discovery table also stores role and other discovery records.
        // Check mode before any UPDATE; missing/malformed mode was never valid for iterative_load.
        let raw: Option<String> = db.query_row("SELECT data FROM discovery_runs WHERE id=?1", [run_id], |r| r.get(0))
            .optional().map_err(|e| err("Read iterative discovery mode", e))?;
        if let Some(raw) = raw {
            let run: Value = serde_json::from_str(&raw).map_err(|e| err("Read iterative discovery mode", e))?;
            if run["mode"] != "iterative" {
                return Err("This record is not an iterative discovery run; no state was changed.".into());
            }
        }
        // The process that executes the round becomes its owner, for crash recovery.
        let changed = db.execute("UPDATE discovery_runs SET state='running',updated_at=?1,data=json_set(data,'$.ownerPid',?2) WHERE id=?3 AND state='waiting' AND json_valid(data) AND json_extract(data,'$.mode')='iterative'", params![now(), std::process::id(), run_id]).map_err(|e| err("检索状态", e))?;
        if changed == 0 {
            let state: Option<String> = db.query_row("SELECT state FROM discovery_runs WHERE id=?1", [run_id], |r| r.get(0)).optional().map_err(|e| err("检索状态", e))?;
            return Ok(Err(state.unwrap_or_default()));
        }
        Ok(Ok(Self { core, run_id: run_id.to_string() }))
    }
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Ok(db) = self.core.db.lock() {
            // A run that was cancelled or closed meanwhile keeps that state.
            let _ = db.execute("UPDATE discovery_runs SET state='waiting' WHERE id=?1 AND state='running' AND json_valid(data) AND json_extract(data,'$.mode')='iterative'", [&self.run_id]);
        }
    }
}

/// The candidates of a run while a round is executing.
struct Pool {
    items: Vec<Value>,
    index: HashMap<String, usize>,
    queries: Vec<Vec<String>>,
    cap: usize,
    round: usize,
    added: Vec<Value>,
}
enum Admission {
    New,
    Duplicate,
    Capped,
}
impl Pool {
    fn of(run: &Value, round: usize) -> Self {
        let items = items_of(run).to_vec();
        let index = items.iter().enumerate().map(|(i, p)| (text(p, "id").to_string(), i)).collect();
        Self { items, index, queries: plan_terms(run), cap: budget(&run["budget"]).candidates as usize, round, added: Vec::new() }
    }
    /// Adds a stored paper as a candidate, or records another origin on a known one.
    fn admit(&mut self, paper: &Value, origin: Value) -> Admission {
        let paper_id = text(paper, "id").to_string();
        if let Some(position) = self.index.get(&paper_id) {
            let origins = self.items[*position]["origins"].as_array_mut();
            if let Some(origins) = origins.filter(|o| o.len() < 8) {
                origins.push(origin);
            }
            return Admission::Duplicate;
        }
        if self.items.len() >= self.cap {
            return Admission::Capped;
        }
        let score = relevance(paper, &self.queries);
        let abstract_text: String = text(paper, "abstract").chars().take(ABSTRACT_KEPT).collect();
        let candidate = json!({
            "id":paper_id,"title":paper["title"],"doi":paper["doi"],"year":paper["year"],"venue":paper["venue"],"authors":paper["authors"],
            "abstract":abstract_text,"openalexId":paper["openalexId"],"key":paper["key"],"source":paper["source"],"sources":paper["sources"],
            "citationCount":paper["citationCount"],"citationStatus":paper["citationStatus"],"status":paper["status"],
            "inLibrary":!text(paper,"key").is_empty(),
            "relevanceScore":score,"relevanceTier":tier(score),"screening":"metadata-candidate-unreviewed",
            "evidenceLevel":if abstract_text.is_empty(){"title"}else{"metadata-abstract"},
            "firstRound":self.round,"origins":[origin]
        });
        self.index.insert(paper_id, self.items.len());
        self.added.push(candidate.clone());
        self.items.push(candidate);
        Admission::New
    }
}

impl Core {
    /// `{question}`: sub-questions and query variants made by rules, for review before a run.
    pub(crate) fn discovery_plan(&self, args: &Value) -> CoreResult<Value> {
        let question = text(args, "question").trim();
        if question.is_empty() {
            return Err("文献发现：请输入研究问题".into());
        }
        Ok(rule_plan(question))
    }

    fn iterative_load(&self, run_id: &str) -> CoreResult<(Value, String)> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let (data, state): (String, String) = db.query_row("SELECT data,state FROM discovery_runs WHERE id=?1", [run_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|_| "文献发现：没有找到这次检索".to_string())?;
        let run: Value = serde_json::from_str(&data).map_err(|e| err("检索记录", e))?;
        if run["mode"] != "iterative" {
            return Err("文献发现：这不是一次多轮检索".into());
        }
        Ok((run, state))
    }
    /// Saves the record of a run unless the run was closed in the meantime: a round that
    /// ends after the final report was written must not replace it.
    fn iterative_store(&self, run_id: &str, run: &Value) -> CoreResult<()> {
        self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("UPDATE discovery_runs SET data=?1,updated_at=?2 WHERE id=?3 AND json_extract(data,'$.finishedAt') IS NULL", params![run.to_string(), now(), run_id]).map_err(|e| err("检索进度保存", e))?;
        Ok(())
    }

    /// `{question, plan?, budget?, windowDays?, expandCitations?, runId?}`: records a run and
    /// its plan. No request is made yet; the run waits for its first round.
    pub(crate) fn discovery_iterative_start(&self, args: &Value) -> CoreResult<Value> {
        let question = match text(args, "question").trim() {
            "" => text(args, "query").trim(),
            question => question,
        };
        if question.is_empty() {
            return Err("文献发现：请输入研究问题或查询词".into());
        }
        for source in SOURCES {
            self.scholarly_url(source, "works")?;
        }
        let run_id = if text(args, "runId").is_empty() { id("discovery") } else { safe_id(text(args, "runId"))?.to_string() };
        let plan = normalized_plan(question, args.get("plan"));
        let limits = budget(&args["budget"]);
        let days = args["windowDays"].as_i64().filter(|d| *d > 0).map(|d| d.clamp(1, 36_500));
        let from = days.map(|d| (Utc::now() - Duration::days(d)).date_naive().to_string());
        let mut run = json!({
            "runId":run_id,"mode":"iterative","query":question,"question":question,"ownerPid":std::process::id(),
            "state":"waiting","stage":"已建立检索计划，尚未发出请求","startedAt":now(),
            "plan":plan,"queries":plan["queries"].as_array().into_iter().flatten().map(|q| q["query"].clone()).collect::<Vec<_>>(),
            "budget":budget_json(&limits),"windowDays":days,"fromDate":from,"expandCitations":args["expandCitations"] != false,
            "pendingQueries":plan["queries"],"usedQueries":[],"expandedSeeds":[],
            "rounds":[],"items":[],"sources":[],"failures":[],
            "usage":{"rounds":0,"requests":0,"candidates":0},"completedSources":0,"totalSources":0,
            "zoteroImported":false
        });
        run["next"] = next_step(&run).json();
        self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("INSERT INTO discovery_runs(id,state,data,started_at,updated_at) VALUES(?1,'waiting',?2,?3,?3)", params![run_id, run.to_string(), now()]).map_err(|e| err("创建检索运行（运行ID不可重复）", e))?;
        Ok(run)
    }

    /// `{runId, queries?, seeds?}`: executes one round. Without `queries` or `seeds` the
    /// round is the one `next` announced. Returns the round, the candidates it added and
    /// what would come next; `stop` is set when no further round will run.
    pub(crate) fn discovery_iterative_round(&self, args: &Value) -> CoreResult<Value> {
        let run_id = safe_id(text(args, "runId"))?;
        let _lease = match Lease::claim(self, run_id)? {
            Ok(lease) => lease,
            Err(state) if state.is_empty() => return Err("文献发现：没有找到这次检索".into()),
            Err(state) if state == "running" => return Err("文献发现：这次检索的上一轮仍在执行，请等待它结束".into()),
            Err(state) => {
                let (run, _) = self.iterative_load(run_id)?;
                let (reason, detail) = if state == "cancelled" { ("cancelled", "用户取消；保留已取得的结果") } else { ("not-running", "这次检索已经结束") };
                return Ok(json!({"runId":run_id,"state":state,"round":null,"newItems":[],"usage":run["usage"],"candidates":items_of(&run).len(),"stop":{"kind":"stop","reason":reason,"detail":detail}}));
            }
        };
        let (mut run, _) = self.iterative_load(run_id)?;
        let limits = budget(&run["budget"]);
        let planned = next_step(&run);
        let explicit_queries: Vec<Value> = args["queries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let query: String = entry.as_str().unwrap_or_else(|| text(entry, "query")).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
                (!query.is_empty()).then(|| json!({"query":query,"origin":match text(entry,"origin"){""=>"user",other=>other},"basis":text(entry,"basis").chars().take(300).collect::<String>()}))
            })
            .take(limits.queries_per_round as usize)
            .collect();
        let explicit_seeds: Vec<String> = args["seeds"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|seed| items_of(&run).iter().any(|p| text(p, "id") == *seed)).take(limits.seeds_per_round as usize).map(str::to_string).collect();
        // The caller may choose what a round does, never whether the budget still allows one.
        let step = match planned {
            Step::Stop(reason, detail) if matches!(reason, "max-rounds" | "max-requests" | "max-candidates") => Step::Stop(reason, detail),
            _ if !explicit_queries.is_empty() => Step::Search(explicit_queries),
            _ if !explicit_seeds.is_empty() => Step::Citations(explicit_seeds),
            planned => planned,
        };
        let number = rounds_of(&run).len() + 1;
        let mut pool = Pool::of(&run, number);
        let record = match &step {
            Step::Stop(..) => {
                run["next"] = step.json();
                self.iterative_store(run_id, &run)?;
                return Ok(json!({"runId":run_id,"state":"waiting","round":null,"newItems":[],"usage":run["usage"],"candidates":items_of(&run).len(),"next":run["next"],"stop":run["next"]}));
            }
            Step::Search(queries) => self.search_round(&mut run, &mut pool, queries, &limits)?,
            Step::Citations(seeds) => self.citation_round(&mut run, &mut pool, seeds, &limits)?,
        };
        let added = std::mem::take(&mut pool.added);
        run["items"] = json!(pool.items);
        let mut rounds = rounds_of(&run).to_vec();
        rounds.push(record.clone());
        run["rounds"] = json!(rounds);
        run["usage"]["rounds"] = json!(number);
        run["usage"]["candidates"] = json!(items_of(&run).len());
        run["completedSources"] = json!(rounds_of(&run).iter().map(|r| r["attempted"].as_u64().unwrap_or(0)).sum::<u64>());
        run["totalSources"] = run["completedSources"].clone();
        run["candidateCount"] = json!(items_of(&run).len());
        let cancelled = self.run_cancelled(run_id)?;
        let next = if cancelled { Step::Stop("cancelled", "用户取消；保留已取得的结果".into()) } else { next_step(&run) };
        run["next"] = next.json();
        run["stage"] = json!(format!("第 {number} 轮已完成"));
        if let Some(object) = run.as_object_mut() {
            object.remove("activeQuery");
            object.remove("activeSource");
        }
        self.iterative_store(run_id, &run)?;
        Ok(json!({
            "runId":run_id,"state":if cancelled{"cancelled"}else{"waiting"},"round":record,"newItems":added,
            "usage":run["usage"],"candidates":items_of(&run).len(),"next":run["next"],
            "stop":if matches!(next, Step::Stop(..)){run["next"].clone()}else{Value::Null}
        }))
    }

    fn stage(&self, run: &mut Value, run_id: &str, pool: &Pool, stage: String) -> CoreResult<()> {
        run["stage"] = json!(stage);
        run["round"] = json!(pool.round);
        run["candidateCount"] = json!(pool.items.len());
        self.iterative_store(run_id, run)
    }
    fn spend(&self, run: &mut Value) {
        run["usage"]["requests"] = json!(requests_used(run) + 1);
    }

    /// Keyword search of both sources for each query, within the request budget.
    fn search_round(&self, run: &mut Value, pool: &mut Pool, queries: &[Value], limits: &Budget) -> CoreResult<Value> {
        let run_id = text(run, "runId").to_string();
        let from = run["fromDate"].as_str().map(str::to_string);
        let started = now();
        let mut attempts = Vec::new();
        let mut executed: Vec<Value> = Vec::new();
        let mut budget_exhausted = false;
        let mut cancelled = false;
        'queries: for entry in queries {
            let query = text(entry, "query").to_string();
            for source in SOURCES {
                if self.run_cancelled(&run_id)? {
                    cancelled = true;
                    break 'queries;
                }
                if requests_used(run) >= limits.requests {
                    budget_exhausted = true;
                    break 'queries;
                }
                run["activeQuery"] = json!(query);
                run["activeSource"] = json!(source);
                self.stage(run, &run_id, pool, format!("第 {} 轮：正在检索 {source}", pool.round))?;
                self.spend(run);
                if !executed.iter().any(|e| e["query"] == entry["query"]) {
                    executed.push(entry.clone());
                }
                let url = self.search_url(source, &query, from.as_deref(), limits.per_query as usize)?;
                let outcome = self.public_get(source, &url, &query, &run_id).and_then(|data| {
                    let list = if source == "OpenAlex" { data["results"].as_array().cloned() } else { data["message"]["items"].as_array().cloned() };
                    match list {
                        Some(list) => Ok((list, if source == "OpenAlex" { data["meta"]["count"].as_u64() } else { data["message"]["total-results"].as_u64() })),
                        None => {
                            let error = "学术API响应缺少结果数组，不能当作零结果";
                            self.attempt_malformed(&run_id, source, &query, error)?;
                            Err(format!("{source}：{error}"))
                        }
                    }
                });
                match outcome {
                    Ok((list, total)) => {
                        let (mut new, mut duplicates, mut unusable, mut capped) = (0, 0, 0, 0);
                        for value in &list {
                            let saved = if source == "OpenAlex" { self.adopt_work(value) } else { self.save_paper(crossref_paper(value)) };
                            let Ok(paper) = saved else {
                                unusable += 1;
                                continue;
                            };
                            match pool.admit(&paper, json!({"round":pool.round,"kind":"search","query":query,"source":source})) {
                                Admission::New => new += 1,
                                Admission::Duplicate => duplicates += 1,
                                Admission::Capped => capped += 1,
                            }
                        }
                        self.attempt_count(&run_id, source, &query, list.len())?;
                        attempts.push(json!({"source":source,"query":query,"status":if list.is_empty(){"empty"}else{"ok"},"hits":list.len(),"new":new,"duplicates":duplicates,"unusable":unusable,"omittedByCandidateCap":capped,"total":total,"truncated":total.is_some_and(|t| t > list.len() as u64),"retrievedAt":now()}));
                    }
                    Err(error) => attempts.push(json!({"source":source,"query":query,"status":"failed","hits":null,"new":null,"error":error,"retryable":true})),
                }
            }
        }
        // Planned queries that were sent leave the queue; unsent ones stay for a later round.
        let sent: HashSet<String> = executed.iter().map(|e| text(e, "query").to_lowercase()).collect();
        let pending: Vec<Value> = run["pendingQueries"].as_array().into_iter().flatten().filter(|q| !sent.contains(&text(q, "query").to_lowercase())).cloned().collect();
        run["pendingQueries"] = json!(pending);
        let mut used: Vec<Value> = run["usedQueries"].as_array().cloned().unwrap_or_default();
        used.extend(executed.iter().map(|e| e["query"].clone()));
        run["usedQueries"] = json!(used);
        Ok(self.close_round(run, pool, "search", started, json!({"queries":executed}), attempts, budget_exhausted, cancelled))
    }

    /// References and citing works of the chosen candidates, through OpenAlex.
    fn citation_round(&self, run: &mut Value, pool: &mut Pool, seeds: &[String], limits: &Budget) -> CoreResult<Value> {
        let run_id = text(run, "runId").to_string();
        let rows = limits.per_query as usize;
        let started = now();
        let mut attempts = Vec::new();
        let mut budget_exhausted = false;
        let mut cancelled = false;
        let mut edges = Vec::new();
        'seeds: for seed in seeds {
            let Some(candidate) = pool.index.get(seed).map(|i| pool.items[*i].clone()) else { continue };
            let title: String = text(&candidate, "title").chars().take(80).collect();
            let mut facts = self.work_of(seed);
            macro_rules! guard {
                () => {
                    if self.run_cancelled(&run_id)? {
                        cancelled = true;
                        break 'seeds;
                    }
                    if requests_used(run) >= limits.requests {
                        budget_exhausted = true;
                        break 'seeds;
                    }
                };
            }
            // A candidate known only through Crossref is first looked up in OpenAlex.
            if facts.as_ref().map_or(true, |f| f["referencesKnown"] != true) {
                let doi = text(&candidate, "doi");
                let openalex = short_id(text(&candidate, "openalexId"));
                if doi.is_empty() && openalex.is_empty() {
                    attempts.push(json!({"source":"OpenAlex","seed":seed,"seedTitle":title,"direction":"lookup","status":"empty","hits":0,"new":0,"duplicates":0,"note":"候选没有 DOI 或 OpenAlex 标识，无法做引用扩展；未发出请求"}));
                    continue;
                }
                guard!();
                self.stage(run, &run_id, pool, format!("第 {} 轮：正在查找引用扩展的起点", pool.round))?;
                self.spend(run);
                let (path, label) = if doi.is_empty() { (format!("works/{openalex}"), format!("seed:{openalex}")) } else { (doi_work_path(doi), format!("seed:{doi}")) };
                let looked_up = self.scholarly_url("OpenAlex", &path).and_then(|url| self.public_get("OpenAlex", url.as_str(), &label, &run_id)).and_then(|work| if work["id"].is_string() { Ok(work) } else { Err("OpenAlex：响应中没有这篇论文的标识".to_string()) });
                match looked_up {
                    Ok(work) => {
                        self.save_work(seed, &work_facts(&work))?;
                        facts = self.work_of(seed);
                        attempts.push(json!({"source":"OpenAlex","seed":seed,"seedTitle":title,"direction":"lookup","status":"ok","hits":1,"new":0,"duplicates":0,"retrievedAt":now()}));
                    }
                    Err(error) => {
                        attempts.push(json!({"source":"OpenAlex","seed":seed,"seedTitle":title,"direction":"lookup","status":"failed","hits":null,"new":null,"error":error,"retryable":true}));
                        continue;
                    }
                }
            }
            let Some(facts) = facts else { continue };
            let openalex = text(&facts, "openalexId").to_string();
            let references: Vec<String> = facts["referencedWorks"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            for direction in ["references", "citing"] {
                if direction == "references" && references.is_empty() {
                    attempts.push(json!({"source":"OpenAlex","seed":seed,"seedTitle":title,"direction":direction,"status":"empty","hits":0,"new":0,"duplicates":0,"note":"OpenAlex 没有这篇论文的参考文献列表；未发出请求"}));
                    continue;
                }
                guard!();
                self.stage(run, &run_id, pool, format!("第 {} 轮：正在取得{}", pool.round, if direction == "references" { "参考文献" } else { "施引文献" }))?;
                self.spend(run);
                // Abstracts are requested so that the new candidates can be screened like the others.
                let fetched = if direction == "references" {
                    self.openalex_by_ids(&references, rows, true, &format!("references-of:{openalex}"), &run_id).map(|works| (works, Some(references.len() as u64)))
                } else {
                    self.openalex_works(&format!("cites:{openalex}"), None, rows, true, &format!("cites:{openalex}"), &run_id)
                };
                match fetched {
                    Ok((works, total)) => {
                        let (mut new, mut duplicates, mut unusable, mut capped) = (0, 0, 0, 0);
                        for work in &works {
                            let Ok(paper) = self.adopt_work(work) else {
                                unusable += 1;
                                continue;
                            };
                            let other = text(&paper, "id").to_string();
                            if other == *seed {
                                continue;
                            }
                            let (source, target, kind) = if direction == "references" { (seed.as_str(), other.as_str(), "references") } else { (other.as_str(), seed.as_str(), "cites") };
                            edges.push(json!({"source":source,"target":target,"kind":kind,"classification":null,"contextAvailable":false,"sourceName":"OpenAlex","basis":if direction=="references"{"reference-list"}else{"citing-list"},"updatedAt":now()}));
                            match pool.admit(&paper, json!({"round":pool.round,"kind":"citation","seed":seed,"seedTitle":title,"direction":direction,"source":"OpenAlex"})) {
                                Admission::New => new += 1,
                                Admission::Duplicate => duplicates += 1,
                                Admission::Capped => capped += 1,
                            }
                        }
                        attempts.push(json!({"source":"OpenAlex","seed":seed,"seedTitle":title,"direction":direction,"status":if works.is_empty(){"empty"}else{"ok"},"hits":works.len(),"new":new,"duplicates":duplicates,"unusable":unusable,"omittedByCandidateCap":capped,"total":total,"truncated":total.is_some_and(|t| t > works.len() as u64),"retrievedAt":now()}));
                    }
                    Err(error) => attempts.push(json!({"source":"OpenAlex","seed":seed,"seedTitle":title,"direction":direction,"status":"failed","hits":null,"new":null,"error":error,"retryable":true})),
                }
            }
        }
        // Real citation edges are kept for the graph; existing edges are not overwritten.
        self.save_citation_edges(&edges, false)?;
        // A seed is tried once per run, whatever came of it.
        let mut expanded: Vec<Value> = run["expandedSeeds"].as_array().cloned().unwrap_or_default();
        for seed in seeds {
            if !expanded.iter().any(|e| e == seed) && attempts.iter().any(|a| a["seed"] == seed.as_str()) {
                expanded.push(json!(seed));
            }
        }
        run["expandedSeeds"] = json!(expanded);
        Ok(self.close_round(run, pool, "citations", started, json!({"seeds":seeds,"citationEdges":edges.len()}), attempts, budget_exhausted, cancelled))
    }

    #[allow(clippy::too_many_arguments)]
    fn close_round(&self, run: &mut Value, pool: &Pool, kind: &str, started: String, detail: Value, attempts: Vec<Value>, budget_exhausted: bool, cancelled: bool) -> Value {
        let sum = |key: &str| attempts.iter().map(|a| a[key].as_u64().unwrap_or(0)).sum::<u64>();
        let failed = attempts.iter().filter(|a| a["status"] == "failed").count();
        // An attempt that made no request (no reference list to fetch) is not a tried source.
        let attempted = attempts.iter().filter(|a| a["note"].is_null()).count();
        let mut record = json!({
            "round":pool.round,"kind":kind,"startedAt":started,"finishedAt":now(),"attempts":attempts,
            "attempted":attempted,"failed":failed,"hits":sum("hits"),"new":pool.added.len(),"duplicates":sum("duplicates"),
            "omittedByCandidateCap":sum("omittedByCandidateCap"),"budgetExhausted":budget_exhausted,"cancelled":cancelled,
            "requestsUsed":requests_used(run),"candidatesAfter":pool.items.len()
        });
        for (key, value) in detail.as_object().into_iter().flatten() {
            record[key] = value.clone();
        }
        // The flat lists older views read: one entry per request, failures with an unknown count.
        let mut sources: Vec<Value> = run["sources"].as_array().cloned().unwrap_or_default();
        let mut failures: Vec<Value> = run["failures"].as_array().cloned().unwrap_or_default();
        for attempt in record["attempts"].as_array().into_iter().flatten().filter(|a| a["note"].is_null()) {
            let label = if attempt["query"].is_string() {
                text(attempt, "query").to_string()
            } else {
                format!("引用扩展 · {} · {}", text(attempt, "seedTitle"), direction_label(text(attempt, "direction")))
            };
            let ok = attempt["status"] != "failed";
            sources.push(json!({"source":attempt["source"],"query":label,"round":pool.round,"status":attempt["status"],"count":if ok{attempt["hits"].clone()}else{Value::Null},"new":attempt["new"],"retrievedAt":attempt["retrievedAt"]}));
            if !ok {
                failures.push(json!({"source":attempt["source"],"query":label,"round":pool.round,"error":attempt["error"],"retryable":true}));
            }
        }
        run["sources"] = json!(sources);
        run["failures"] = json!(failures);
        record
    }

    /// `{runId}`: closes the run, writes its reports and returns the final record. A run
    /// that was cancelled, or interrupted by a crash, is closed with what it had collected.
    pub(crate) fn discovery_iterative_finish(&self, args: &Value) -> CoreResult<Value> {
        let run_id = safe_id(text(args, "runId"))?;
        // Holding the lease keeps a round from starting while the report is written.
        let lease = Lease::claim(self, run_id)?;
        let state = match &lease {
            Ok(_) => "waiting".to_string(),
            Err(state) if state.is_empty() => return Err("文献发现：没有找到这次检索".into()),
            Err(state) => state.clone(),
        };
        let (mut run, _) = self.iterative_load(run_id)?;
        if !run["finishedAt"].is_null() {
            run["state"] = json!(state);
            return Ok(run);
        }
        if state == "running" {
            return Err("文献发现：这次检索的上一轮仍在执行，请等待它结束后再结束检索".into());
        }
        let cancelled = state == "cancelled";
        let interrupted = state == "interrupted";
        let rounds = rounds_of(&run).to_vec();
        let attempted: u64 = rounds.iter().map(|r| r["attempted"].as_u64().unwrap_or(0)).sum();
        let failed: u64 = rounds.iter().map(|r| r["failed"].as_u64().unwrap_or(0)).sum();
        let planned = next_step(&run);
        let stop = if cancelled {
            json!({"kind":"stop","reason":"cancelled","detail":"用户取消；保留已取得的结果"})
        } else if interrupted {
            json!({"kind":"stop","reason":"interrupted","detail":"执行进程在一轮进行中退出；保留此前各轮的结果"})
        } else if let Step::Stop(..) = planned {
            planned.json()
        } else {
            json!({"kind":"stop","reason":"user-stopped","detail":format!("在第 {} 轮之后由用户结束；计划中还有未执行的步骤", rounds.len())})
        };
        let final_state = if cancelled || (rounds.is_empty() && stop["reason"] == "user-stopped") {
            "cancelled"
        } else if interrupted {
            "interrupted"
        } else if attempted > 0 && failed == attempted {
            "failed"
        } else if failed > 0 {
            "partial"
        } else {
            "completed"
        };
        let mut reasons: Vec<String> = Vec::new();
        if failed > 0 {
            reasons.push(format!("有 {failed} 次来源请求失败，返回数量未知，不能视为没有结果。"));
        }
        let truncated = rounds.iter().flat_map(|r| r["attempts"].as_array().into_iter().flatten()).filter(|a| a["truncated"] == true).count();
        if truncated > 0 {
            reasons.push(format!("有 {truncated} 次请求的匹配总数超过单次取回上限，只取回了排序靠前的部分。"));
        }
        let last_new = rounds.last().map(|r| r["new"].as_u64().unwrap_or(0)).unwrap_or(0);
        if matches!(text(&stop, "reason"), "max-rounds" | "max-requests" | "max-candidates" | "user-stopped") && last_new > 0 {
            reasons.push(format!("停止时上一轮仍有 {last_new} 篇新增候选，继续检索可能还会找到相关文献。"));
        }
        let capped: u64 = rounds.iter().map(|r| r["omittedByCandidateCap"].as_u64().unwrap_or(0)).sum();
        if capped > 0 {
            reasons.push(format!("候选达到上限后有 {capped} 条返回结果没有收入。"));
        }
        if rounds.iter().any(|r| r["budgetExhausted"] == true) {
            reasons.push("某一轮在执行中用尽了请求预算，该轮计划的部分查询没有发出。".into());
        }
        for note in run["plan"]["notes"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|n| n.contains("没有可用的英文检索词")) {
            reasons.push(note.to_string());
        }
        if cancelled {
            reasons.push("检索被取消，未执行的轮次没有结果。".into());
        }
        if interrupted {
            reasons.push("执行进程中途退出，正在进行的那一轮没有记录。".into());
        }
        let mut items = items_of(&run).to_vec();
        items.sort_by(|a, b| b["relevanceScore"].as_f64().unwrap_or(0.0).total_cmp(&a["relevanceScore"].as_f64().unwrap_or(0.0)));
        run["items"] = json!(items);
        run["state"] = json!(final_state);
        run["stage"] = json!("已结束");
        run["stop"] = stop.clone();
        run["stopCondition"] = json!(format!("{}（共执行 {} 轮，{} 次请求）", text(&stop, "detail"), rounds.len(), requests_used(&run)));
        run["coverage"] = json!({"partialCoverage":!reasons.is_empty(),"reasons":reasons,"failedRequests":failed,"requests":attempted});
        run["partialCoverage"] = run["coverage"]["partialCoverage"].clone();
        run["coverageLimit"] = json!("候选只依据题名与摘要的英文词面匹配排序，尚未做全文相关性核验；引用扩展每个起点只取一页参考文献和一页施引文献，且不受检索时间窗口限制。");
        run["retrievedAt"] = json!(now());
        run["finishedAt"] = json!(now());
        run["next"] = stop;
        if let Some(object) = run.as_object_mut() {
            object.remove("activeQuery");
            object.remove("activeSource");
        }
        let path = self.output_directory("research")?.join(format!("{run_id}.json"));
        fs::write(&path, serde_json::to_string_pretty(&run).map_err(|e| err("检索报告", e))?).map_err(|e| err("检索报告", e))?;
        fs::write(path.with_extension("md"), iterative_markdown(&run)).map_err(|e| err("检索报告", e))?;
        run["reportPath"] = json!(path.with_extension("md"));
        self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("UPDATE discovery_runs SET state=?1,data=?2,updated_at=?3 WHERE id=?4", params![final_state, run.to_string(), now(), run_id]).map_err(|e| err("检索历史保存", e))?;
        Ok(run)
    }

    /// Start, every round the plan and the budget allow, and finish, in one call. For the
    /// CLI and for callers that do not show progress between rounds.
    pub(crate) fn discovery_iterative_run(&self, args: &Value) -> CoreResult<Value> {
        let started = self.discovery_iterative_start(args)?;
        let run_id = text(&started, "runId").to_string();
        for _ in 0..8 {
            match self.discovery_iterative_round(&json!({"runId":run_id})) {
                Ok(step) if step["stop"].is_null() => {}
                Ok(_) => break,
                Err(error) => {
                    // The rounds already recorded are kept; the run is closed as it stands.
                    self.discovery_iterative_finish(&json!({"runId":run_id}))?;
                    return Err(error);
                }
            }
        }
        self.discovery_iterative_finish(&json!({"runId":run_id}))
    }
}

fn direction_label(direction: &str) -> &'static str {
    match direction {
        "references" => "参考文献",
        "citing" => "施引文献",
        _ => "查找起点",
    }
}
fn iterative_markdown(run: &Value) -> String {
    let mut out = format!("# 多轮文献发现报告\n\n研究问题：{}\n\n生成时间：{}\n\n状态：{}。{}\n\n", text(run, "question"), text(run, "retrievedAt"), text(run, "state"), text(run, "stopCondition"));
    out.push_str(&format!("检索计划（{}）：\n\n", match text(&run["plan"], "method") { "model" => "模型拆解，执行前经用户确认", "user" => "用户填写", _ => "规则生成" }));
    for sub in run["plan"]["subQuestions"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        out.push_str(&format!("- 子问题：{sub}\n"));
    }
    for query in run["plan"]["queries"].as_array().into_iter().flatten() {
        out.push_str(&format!("- 查询：{}（{}）\n", text(query, "query"), text(query, "basis")));
    }
    out.push_str("\n## 各轮记录\n\n| 轮次 | 方式 | 查询或起点 | 来源 | 状态 | 命中 | 新增 | 说明 |\n|---|---|---|---|---|---|---|---|\n");
    for round in rounds_of(run) {
        for attempt in round["attempts"].as_array().into_iter().flatten() {
            let subject = if attempt["query"].is_string() { text(attempt, "query").to_string() } else { format!("{} · {}", text(attempt, "seedTitle"), direction_label(text(attempt, "direction"))) };
            let number = |v: &Value| v.as_u64().map(|n| n.to_string()).unwrap_or_else(|| "未知".into());
            let note = if attempt["status"] == "failed" { text(attempt, "error") } else { text(attempt, "note") };
            out.push_str(&format!("| {} | {} | {} | {} | {} | {} | {} | {} |\n", round["round"], if round["kind"] == "search" { "关键词检索" } else { "引用扩展" }, subject.replace('|', "\\|"), text(attempt, "source"), text(attempt, "status"), number(&attempt["hits"]), number(&attempt["new"]), note.replace('|', "\\|")));
        }
    }
    out.push_str("\n## 覆盖情况\n\n");
    let reasons: Vec<&str> = run["coverage"]["reasons"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if reasons.is_empty() {
        out.push_str("- 计划内的请求全部成功，未发现覆盖不足的迹象。\n");
    }
    for reason in reasons {
        out.push_str(&format!("- {reason}\n"));
    }
    out.push_str(&format!("- {}\n\n## 待人工核验的候选（{} 篇）\n\n", text(run, "coverageLimit"), items_of(run).len()));
    for paper in items_of(run) {
        let origin = paper["origins"][0].clone();
        let via = if origin["kind"] == "citation" { format!("引用扩展（{}）", text(&origin, "seedTitle")) } else { format!("查询“{}”", text(&origin, "query")) };
        out.push_str(&format!("- **{}**（{}），DOI {}，词面相关度 {:.2}，第 {} 轮经{}取得，依据 {}。\n", text(paper, "title"), paper["year"], text(paper, "doi"), paper["relevanceScore"].as_f64().unwrap_or(0.0), paper["firstRound"], via, text(paper, "evidenceLevel")));
    }
    out.push_str("\n未自动导入 Zotero。\n");
    out
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn iterative_lease_refuses_other_or_missing_mode_before_any_row_mutation() {
        let (_temp, core) = crate::test_support::core();
        let fixtures = [
            ("synthetic-role-row", json!({"runId":"synthetic-role-row","mode":"role","ownerPid":12345})),
            ("synthetic-missing-mode-row", json!({"runId":"synthetic-missing-mode-row","ownerPid":12345})),
            ("synthetic-iterative-row", json!({"runId":"synthetic-iterative-row","mode":"iterative","ownerPid":12345})),
        ];
        for (id, data) in fixtures {
            core.db.lock().unwrap().execute(
                "INSERT INTO discovery_runs(id,state,data,started_at,updated_at) VALUES(?1,'waiting',?2,'fixture-time','fixture-time')",
                params![id, data.to_string()]
            ).unwrap();
        }
        let read_row = |id: &str| core.db.lock().unwrap().query_row(
            "SELECT data,state,started_at,updated_at FROM discovery_runs WHERE id=?1",
            [id],
            |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?, r.get::<_,String>(3)?))
        ).unwrap();
        for id in ["synthetic-role-row", "synthetic-missing-mode-row"] {
            let before = read_row(id);
            for op in ["discovery.iterative.round", "discovery.iterative.finish"] {
                let result = core.call(op, json!({"runId":id}));
                assert!(result.unwrap_err().contains("not an iterative discovery run"));
                assert_eq!(read_row(id), before, "{op}");
            }
        }
        let valid = "synthetic-iterative-row";
        let lease = Lease::claim(&core, valid).unwrap().ok().expect("valid iterative mode claims normally");
        let running = read_row(valid);
        assert_eq!(running.1, "running");
        assert_eq!(serde_json::from_str::<Value>(&running.0).unwrap()["ownerPid"], std::process::id());
        drop(lease);
        assert_eq!(read_row(valid).1, "waiting");
    }


    #[test]
    fn rule_plans_translate_split_and_vary_without_inventing_rounds() {
        let plan = rule_plan("复合材料强度的贝叶斯标定如何量化不确定性？代理模型的误差有多大？");
        assert_eq!(plan["method"], "rule-based");
        assert_eq!(plan["subQuestions"].as_array().unwrap().len(), 2);
        let first = text(&plan["queries"][0], "query");
        assert!(first.contains("composite") && first.contains("bayesian") && first.contains("calibration") && first.contains("uncertainty"), "{first}");
        // "材料" inside "复合材料" does not add a second word.
        assert!(!first.contains("material"), "{first}");
        assert!(plan["queries"].as_array().unwrap().iter().any(|q| q["origin"] == "sub-question" && text(q, "query").contains("surrogate")));
        let english = rule_plan("How does uncertainty quantification affect the surrogate model of composite failure?");
        let queries: Vec<&str> = english["queries"].as_array().unwrap().iter().map(|q| text(q, "query")).collect();
        assert_eq!(queries[0], "uncertainty quantification affect surrogate model composite failure");
        assert!(queries.iter().any(|q| q.contains("uncertainty analysis")) && queries.iter().any(|q| q.contains("metamodel")), "{queries:?}");
        // Generic research words stay in the query but do not count towards relevance.
        assert_eq!(words(queries[0]), ["uncertainty", "quantification", "surrogate", "composite", "failure"]);
        assert!(english["notes"].as_array().unwrap().iter().any(|n| n.as_str().unwrap().contains("未做拆解")));
        // A caller's plan is kept, cleaned and labelled; an empty one falls back to rules.
        let given = normalized_plan("q", Some(&json!({"method":"model","model":"m","queries":["  a   b ", {"query":"a b"}, {"query":"c d","origin":"synonym","basis":"x"}],"subQuestions":["s1", ""]})));
        assert_eq!(given["method"], "model");
        assert_eq!(given["queries"].as_array().unwrap().len(), 2);
        assert_eq!(given["queries"][0]["query"], "a b");
        assert_eq!(given["subQuestions"], json!(["s1"]));
        assert_eq!(normalized_plan("uncertainty propagation", Some(&json!({"queries":[]})))["method"], "rule-based");
    }

    #[test]
    fn the_next_step_follows_budget_saturation_and_available_material() {
        let base = |extra: Value| {
            let mut run = json!({"budget":{"maxRounds":4,"maxRequests":20,"maxCandidates":50},"plan":{"queries":[{"query":"bayesian calibration composite"}]},"pendingQueries":[],"usedQueries":["bayesian calibration composite"],"expandedSeeds":[],"rounds":[],"items":[],"usage":{"requests":0}});
            for (key, value) in extra.as_object().unwrap() {
                run[key] = value.clone();
            }
            run
        };
        let reason = |run: &Value| match next_step(run) {
            Step::Stop(reason, _) => reason,
            Step::Search(_) => "search",
            Step::Citations(_) => "citations",
        };
        assert_eq!(reason(&base(json!({"pendingQueries":[{"query":"x y"}]}))), "search");
        assert_eq!(reason(&base(json!({}))), "no-further-queries");
        assert_eq!(reason(&base(json!({"rounds":[{"new":3},{"new":1},{"new":2},{"new":4}]}))), "max-rounds");
        assert_eq!(reason(&base(json!({"usage":{"requests":19}}))), "max-requests");
        assert_eq!(reason(&base(json!({"rounds":[{"attempted":2,"failed":2,"new":0}],"pendingQueries":[{"query":"x y"}]}))), "sources-failed");
        assert_eq!(reason(&base(json!({"rounds":[{"attempted":2,"failed":0,"new":0},{"attempted":2,"failed":1,"new":0}],"pendingQueries":[{"query":"x y"}]}))), "saturated");
        let candidates: Vec<Value> = (0..5).map(|i| json!({"id":format!("p{i}"),"title":format!("Hierarchical Bayesian calibration of composite strength {i}"),"relevanceScore":0.9,"openalexId":format!("https://openalex.org/W{i}"),"citationCount":i})).collect();
        let with_candidates = base(json!({"items":candidates,"rounds":[{"kind":"search","attempted":2,"failed":0,"new":5}]}));
        // Seeds come first after a search round; the most cited of equally relevant ones lead.
        match next_step(&with_candidates) {
            Step::Citations(seeds) => assert_eq!(seeds, vec!["p4", "p3"]),
            _ => panic!("expected citation expansion"),
        }
        let mut after_citations = with_candidates.clone();
        after_citations["rounds"] = json!([{"kind":"search","attempted":2,"failed":0,"new":5},{"kind":"citations","attempted":4,"failed":0,"new":2}]);
        match next_step(&after_citations) {
            Step::Search(queries) => {
                assert_eq!(queries[0]["origin"], "feedback");
                assert_eq!(queries[0]["query"], "bayesian calibration composite hierarchical");
            }
            _ => panic!("expected a feedback query"),
        }
        let mut no_expansion = with_candidates.clone();
        no_expansion["expandCitations"] = json!(false);
        assert_eq!(reason(&no_expansion), "search");
        let full = base(json!({"items":(0..50).map(|i| json!({"id":format!("p{i}")})).collect::<Vec<_>>()}));
        assert_eq!(reason(&full), "max-candidates");
    }
}
