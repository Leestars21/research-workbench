//! Research capabilities beyond a single paper: literature discovery, citation contexts,
//! the research graph and the evidence matrix.
//!
//! The implementations live in `discovery.rs`, `knowledge.rs`, `research_state.rs` and
//! `evidence.rs`, and in the submodules of this file: `iterate` (multi-round discovery),
//! `extract` (AI field extraction into the evidence matrix), `citing` (citation contexts
//! found in full text) and `graph` (citation edges and per-work facts). This file owns
//! their operations and the tables they add.
//!
//! Nothing in this module calls a model. Operations that need one prepare the material and
//! verify and store what the caller brings back; the model call itself is made by the UI
//! through the route the user chose.

use crate::{text, Core, CoreResult};
use serde_json::{json, Value};
use std::collections::HashMap;

mod citing;
mod extract;
pub(crate) mod graph;
mod iterate;
#[cfg(test)]
mod tests;

/// Tables owned by this module. Additive and idempotent; see `MODULE_SCHEMAS` in lib.rs.
pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS research_works(paper_id TEXT PRIMARY KEY,openalex_id TEXT NOT NULL DEFAULT '',data TEXT NOT NULL,fetched_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS research_works_openalex ON research_works(openalex_id);
CREATE TABLE IF NOT EXISTS research_extraction_runs(id TEXT PRIMARY KEY,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS research_extraction_tasks(run_id TEXT NOT NULL,paper_id TEXT NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(run_id,paper_id));
";

/// Page trust per `(paper, attachment)`, shared while several passages are read.
pub(crate) type PageTrust = HashMap<(String, String), Value>;

/// Lower-cased letters and digits of a text, with the byte offset in the original of the
/// character each one came from. Spacing, punctuation, hyphenation and ligatures do not
/// matter when two texts are compared this way.
pub(crate) fn folded(value: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(value.len());
    let mut map = Vec::with_capacity(value.len());
    for (offset, c) in value.char_indices() {
        let expanded: &str = match c {
            'ﬀ' => "ff",
            'ﬁ' => "fi",
            'ﬂ' => "fl",
            'ﬃ' => "ffi",
            'ﬄ' => "ffl",
            'ﬅ' | 'ﬆ' => "st",
            _ => "",
        };
        if !expanded.is_empty() {
            for e in expanded.chars() {
                out.push(e);
                map.push(offset);
            }
        } else if c.is_alphanumeric() {
            for lower in c.to_lowercase() {
                out.push(lower);
                map.push(offset);
            }
        }
    }
    (out, map)
}
/// Byte range in `haystack` of the first place where `needle` occurs, comparing letters
/// and digits only. The range covers the original wording, punctuation included.
pub(crate) fn find_span(haystack: &str, needle: &str) -> Option<(usize, usize)> {
    let (hay, map) = folded(haystack);
    let (wanted, _) = folded(needle);
    if wanted.is_empty() {
        return None;
    }
    let at = hay.find(&wanted)?;
    let first = hay[..at].chars().count();
    let last = map[first + wanted.chars().count() - 1];
    let end = last + haystack[last..].chars().next().map_or(0, char::len_utf8);
    Some((map[first], end))
}

impl Core {
    /// Operations of this module. Returns `None` for anything it does not own.
    pub(crate) fn research_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "citations.context.save" => self.citation_context_save(args),
            "citations.context.list" => self.citation_context_list(args),
            "citations.context.classify" => self.citation_context_classify(args),
            "citations.context.candidates" => self.citation_context_candidates(args),
            "citations.context.suggest" => self.citation_context_suggest(args),
            "citations.context.delete" => self.citation_context_delete(args),
            "citations.classification" => self.citation_classification(args),
            "citations.overview" => self.citation_overview(args),
            "evidence.save" => self.evidence_save(args),
            "evidence.list" => self.evidence_list(args),
            "evidence.extract" => self.evidence_extract(args),
            "evidence.export" => self.evidence_export(args),
            "evidence.review" => self.evidence_review(args),
            "evidence.delete" => self.evidence_delete(args),
            "evidence.fields.get" => self.evidence_fields_get(),
            "evidence.fields.set" => self.evidence_fields_set(args),
            "evidence.ai.prepare" => self.evidence_ai_prepare(args),
            "evidence.ai.apply" => self.evidence_ai_apply(args),
            "evidence.ai.status" => self.evidence_ai_status(args),
            "discovery.search" => self.discovery_search(args),
            "discovery.history" => self.discovery_history(args),
            "discovery.status" => self.discovery_status(args),
            "discovery.cancel" => self.discovery_cancel(args),
            "discovery.plan" => self.discovery_plan(args),
            "discovery.iterative.start" => self.discovery_iterative_start(args),
            "discovery.iterative.round" => self.discovery_iterative_round(args),
            "discovery.iterative.finish" => self.discovery_iterative_finish(args),
            "discovery.iterative.run" => self.discovery_iterative_run(args),
            "graph.expand" => self.graph_expand(args),
            "graph.similar" => self.graph_similar(args),
            "graph.author" => self.graph_author(args),
            "graph.facts" => self.graph_facts(args),
            "graph.save" => self.graph_save(args),
            "graph.list" => self.graph_list(),
            "graph.get" => self.graph_get(args),
            "graph.delete" => self.graph_delete(args),
            _ => return None,
        })
    }

    /// An indexed passage as it is now, with its current page status, or `None` when the
    /// passage no longer exists (the attachment was re-indexed).
    pub(crate) fn passage_by_id(&self, passage_id: &str) -> Option<Value> {
        self.passage_with(passage_id, &mut HashMap::new())
    }
    /// `passage_by_id` with a cache of per-attachment page trust, for reading many passages.
    pub(crate) fn passage_with(&self, passage_id: &str, trust: &mut PageTrust) -> Option<Value> {
        if passage_id.is_empty() {
            return None;
        }
        let row = {
            let db = self.db.lock().ok()?;
            db.query_row("SELECT id,paper_id,text,page,source,section,parser_version,attachment_key,kind,section_id,block_index,raw,fingerprint,quote_source FROM chunks WHERE id=?1", [passage_id], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"paperId":r.get::<_,String>(1)?,"text":r.get::<_,String>(2)?,"page":r.get::<_,Option<i64>>(3)?,"source":r.get::<_,String>(4)?,"section":r.get::<_,String>(5)?,"parserVersion":r.get::<_,String>(6)?,"attachmentKey":r.get::<_,String>(7)?,"kind":r.get::<_,String>(8)?,"sectionId":r.get::<_,String>(9)?,"blockIndex":r.get::<_,Option<i64>>(10)?,"raw":r.get::<_,Option<String>>(11)?,"fingerprint":r.get::<_,String>(12)?,"quoteSource":r.get::<_,String>(13)?}))
            })
            .ok()?
        };
        Some(self.passage(row, trust))
    }
    /// Where a quote stands now: the passage it was taken from, if that passage still
    /// contains it. Returns `(pageStatus, pageLinkable, page)`; a quote whose passage changed
    /// or disappeared is `source-changed` and no link target.
    pub(crate) fn quote_location(&self, passage_id: &str, quote: &str, trust: &mut PageTrust) -> (String, bool, Value) {
        let current = self.passage_with(passage_id, trust).filter(|passage| {
            find_span(text(passage, "quote"), quote).is_some() || passage["parserText"].as_str().is_some_and(|raw| find_span(raw, quote).is_some())
        });
        match current {
            Some(passage) => (text(&passage, "pageStatus").to_string(), passage["pageLinkable"] == true, passage["page"].clone()),
            None => ("source-changed".to_string(), false, Value::Null),
        }
    }
}
