//! The research graph: citation edges, per-work facts and neighbours fetched from OpenAlex.
//!
//! Every relation the graph shows is backed by data that was actually fetched. Citation
//! edges come from a work's reference list or from the list of works citing it. Co-citation,
//! bibliographic coupling, shared authors, similar works and topics are derived by the UI
//! from the facts stored here (`research_works`). Nothing is inferred from titles or from
//! citation counts, and a relation whose data was not obtained is reported as missing.

use crate::{
    discovery::{doi_work_path, openalex_paper},
    err, id, normalized_doi, normalized_title, now, text, Core, CoreResult,
};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Fields requested for list responses: enough for a node and its graph facts, no abstract.
const LIST_FIELDS: &str = "id,doi,display_name,publication_year,cited_by_count,authorships,primary_location,referenced_works,related_works,primary_topic,topics";
/// Identifiers sent in one `ids.openalex` filter. Long lists are slow on the service side.
const ID_BATCH: usize = 50;
const MAX_IDS_KEPT: usize = 600;
const MAX_FACT_PAPERS: usize = 400;

/// `https://openalex.org/W123` → `W123`.
pub(crate) fn short_id(openalex: &str) -> &str {
    openalex.rsplit('/').next().unwrap_or(openalex)
}
fn valid_openalex_id(value: &str, kind: char) -> bool {
    value.len() > 1 && value.len() <= 20 && value.starts_with(kind) && value[1..].chars().all(|c| c.is_ascii_digit())
}
fn id_list(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).map(|s| short_id(s).to_string()).take(MAX_IDS_KEPT).collect()
}

/// What the graph needs to know about one OpenAlex work. `referencesKnown` / `relatedKnown`
/// tell an empty list apart from a list that was never requested.
pub(crate) fn work_facts(v: &Value) -> Value {
    let topic = |t: &Value| json!({"id":short_id(text(t,"id")),"name":t["display_name"],"score":t["score"],"subfield":t["subfield"]["display_name"],"field":t["field"]["display_name"],"domain":t["domain"]["display_name"]});
    let authors: Vec<Value> = v["authorships"]
        .as_array()
        .into_iter()
        .flatten()
        .take(40)
        .map(|a| json!({"id":short_id(text(&a["author"],"id")),"name":a["author"]["display_name"],"position":a["author_position"]}))
        .collect();
    json!({
        "openalexId":short_id(text(v,"id")),
        "doi":normalized_doi(text(v,"doi")),
        "referencedWorks":id_list(&v["referenced_works"]),
        "referencesKnown":v["referenced_works"].is_array(),
        "referencedCount":v["referenced_works"].as_array().map(Vec::len),
        "relatedWorks":id_list(&v["related_works"]),
        "relatedKnown":v["related_works"].is_array(),
        "primaryTopic":if v["primary_topic"].is_object(){topic(&v["primary_topic"])}else{Value::Null},
        "topics":v["topics"].as_array().into_iter().flatten().take(5).map(topic).collect::<Vec<_>>(),
        "authors":authors,
        "authorsKnown":v["authorships"].is_array(),
        "year":v["publication_year"],
        "citedByCount":v["cited_by_count"],
        "source":"OpenAlex",
    })
}
fn edge(source: &str, target: &str, kind: &str, basis: &str) -> Value {
    json!({"source":source,"target":target,"kind":kind,"classification":null,"contextAvailable":false,"sourceName":"OpenAlex","basis":basis,"updatedAt":now()})
}
fn push_node(nodes: &mut Vec<Value>, node: Value) {
    if !nodes.iter().any(|n| text(n, "id") == text(&node, "id")) {
        nodes.push(node);
    }
}

/// OpenAlex sometimes holds several records of one paper (the journal article and a
/// repository copy, say), and they merge into one paper here. The paper is known by one of
/// them: the record that carries the paper's DOI, otherwise the more cited one. The other
/// records are usually empty shells without references or citations.
fn stored_record_stays(stored: &Value, incoming: &Value, paper_doi: &str) -> bool {
    let owns_doi = |facts: &Value| !paper_doi.is_empty() && text(facts, "doi") == paper_doi;
    match (owns_doi(stored), owns_doi(incoming)) {
        (true, false) => true,
        (false, true) => false,
        _ => stored["citedByCount"].as_u64().unwrap_or(0) >= incoming["citedByCount"].as_u64().unwrap_or(0),
    }
}
/// Adds OpenAlex ids under which the same paper was also seen.
fn note_other_records(record: &mut Value, ids: &[&str]) {
    let mut known: Vec<String> = record["otherRecords"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    for id in ids {
        if !id.is_empty() && *id != text(record, "openalexId") && !known.iter().any(|k| k == id) && known.len() < 8 {
            known.push(id.to_string());
        }
    }
    record["otherRecords"] = json!(known);
}

impl Core {
    /// Stores the graph facts of a work. A partial record (a response that did not carry a
    /// list) never erases a fuller one fetched earlier, and another OpenAlex record of the
    /// same paper only replaces the stored one when it is the better record of that paper.
    pub(crate) fn save_work(&self, paper_id: &str, facts: &Value) -> CoreResult<()> {
        let openalex = text(facts, "openalexId");
        if paper_id.is_empty() || openalex.is_empty() {
            return Ok(());
        }
        let mut record = facts.clone();
        if let Some(old) = self.work_of(paper_id) {
            let previous = text(&old, "openalexId");
            if previous == openalex {
                for (known, lists) in [("referencesKnown", vec!["referencedWorks", "referencedCount"]), ("relatedKnown", vec!["relatedWorks"]), ("authorsKnown", vec!["authors"])] {
                    if record[known] != true && old[known] == true {
                        record[known] = json!(true);
                        for key in lists {
                            record[key] = old[key].clone();
                        }
                    }
                }
                if record["primaryTopic"].is_null() && !old["primaryTopic"].is_null() {
                    record["primaryTopic"] = old["primaryTopic"].clone();
                    record["topics"] = old["topics"].clone();
                }
                record["otherRecords"] = old["otherRecords"].clone();
            } else if stored_record_stays(&old, facts, &self.paper_doi(paper_id)) {
                // Only remember that this record exists; its lists belong to another record.
                record = old.clone();
                note_other_records(&mut record, &[openalex]);
                if record == old {
                    return Ok(());
                }
            } else {
                record["otherRecords"] = old["otherRecords"].clone();
                note_other_records(&mut record, &[previous]);
            }
        }
        let openalex = text(&record, "openalexId").to_string();
        record["fetchedAt"] = json!(now());
        self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("INSERT INTO research_works(paper_id,openalex_id,data,fetched_at) VALUES(?1,?2,?3,?4) ON CONFLICT(paper_id) DO UPDATE SET openalex_id=excluded.openalex_id,data=excluded.data,fetched_at=excluded.fetched_at", params![paper_id, openalex, record.to_string(), now()]).map_err(|e| err("图谱数据保存", e))?;
        Ok(())
    }
    pub(crate) fn work_of(&self, paper_id: &str) -> Option<Value> {
        let db = self.db.lock().ok()?;
        let stored: String = db.query_row("SELECT data FROM research_works WHERE paper_id=?1", [paper_id], |r| r.get(0)).ok()?;
        serde_json::from_str(&stored).ok()
    }
    fn paper_doi(&self, paper_id: &str) -> String {
        self.db.lock().ok().and_then(|db| db.query_row("SELECT doi FROM papers WHERE id=?1", [paper_id], |r| r.get::<_, String>(0)).ok()).unwrap_or_default()
    }
    /// The paper an OpenAlex record would merge into, when that paper is already known by a
    /// better record of OpenAlex. Uses the identity rules of `save_paper` (DOI, then title).
    fn known_by_better_record(&self, parsed: &Value, facts: &Value) -> Option<String> {
        let doi = normalized_doi(text(parsed, "doi"));
        let title = normalized_title(text(parsed, "title"));
        let found: Option<(String, String)> = {
            let db = self.db.lock().ok()?;
            db.query_row(
                "SELECT id,doi FROM papers WHERE (doi!='' AND doi=?1) OR (normalized_title!='' AND normalized_title=?2 AND (doi='' OR ?1='') AND id NOT LIKE 'local-pdf-%') ORDER BY CASE WHEN doi!='' AND doi=?1 THEN 0 ELSE 1 END LIMIT 1",
                params![doi, title],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
        };
        let (paper_id, paper_doi) = found?;
        let stored = self.work_of(&paper_id)?;
        (text(&stored, "openalexId") != text(facts, "openalexId") && stored_record_stays(&stored, facts, &paper_doi)).then_some(paper_id)
    }
    /// One page of OpenAlex works for a filter: the raw works and the total the index reports.
    /// `abstracts` also requests the abstract, which relevance screening needs and a graph
    /// node does not.
    pub(crate) fn openalex_works(&self, filter: &str, sort: Option<&str>, rows: usize, abstracts: bool, label: &str, run_id: &str) -> CoreResult<(Vec<Value>, Option<u64>)> {
        let mut url = self.scholarly_url("OpenAlex", "works")?;
        let fields = if abstracts { format!("{LIST_FIELDS},abstract_inverted_index") } else { LIST_FIELDS.to_string() };
        url.query_pairs_mut().append_pair("filter", filter).append_pair("per-page", &rows.clamp(1, 200).to_string()).append_pair("select", &fields);
        if let Some(sort) = sort {
            url.query_pairs_mut().append_pair("sort", sort);
        }
        let data = self.public_get("OpenAlex", url.as_str(), label, run_id)?;
        let Some(results) = data["results"].as_array() else {
            let error = "学术API响应缺少结果数组，不能当作零结果";
            self.attempt_malformed(run_id, "OpenAlex", label, error)?;
            return Err(format!("OpenAlex：{error}"));
        };
        self.attempt_count(run_id, "OpenAlex", label, results.len())?;
        Ok((results.clone(), data["meta"]["count"].as_u64()))
    }
    /// Works with the given OpenAlex ids, most cited first.
    pub(crate) fn openalex_by_ids(&self, ids: &[String], rows: usize, abstracts: bool, label: &str, run_id: &str) -> CoreResult<Vec<Value>> {
        let batch: Vec<&str> = ids.iter().map(String::as_str).filter(|id| valid_openalex_id(id, 'W')).take(ID_BATCH).collect();
        if batch.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self.openalex_works(&format!("ids.openalex:{}", batch.join("|")), Some("cited_by_count:desc"), rows, abstracts, label, run_id)?.0)
    }
    /// Stores a fetched work as a paper and keeps its graph facts. Returns the paper.
    /// A lesser duplicate record of a paper that is already known does not touch that
    /// paper's metadata (its year and citation count are typically wrong or empty).
    pub(crate) fn adopt_work(&self, raw: &Value) -> CoreResult<Value> {
        let parsed = openalex_paper(raw);
        let facts = work_facts(raw);
        if let Some(paper_id) = self.known_by_better_record(&parsed, &facts) {
            self.save_work(&paper_id, &facts)?;
            return self.paper(&paper_id);
        }
        let paper = self.save_paper(parsed)?;
        self.save_work(text(&paper, "id"), &facts)?;
        Ok(paper)
    }
    /// Writes citation edges. `overwrite` replaces the stored data of an existing edge;
    /// otherwise an existing edge (and any human classification on it) is left alone.
    pub(crate) fn save_citation_edges(&self, edges: &[Value], overwrite: bool) -> CoreResult<()> {
        if edges.is_empty() {
            return Ok(());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("引用保存", e))?;
        let sql = if overwrite {
            "INSERT INTO citations(source_id,target_id,data) VALUES(?1,?2,?3) ON CONFLICT(source_id,target_id) DO UPDATE SET data=excluded.data"
        } else {
            "INSERT OR IGNORE INTO citations(source_id,target_id,data) VALUES(?1,?2,?3)"
        };
        for edge in edges {
            tx.execute(sql, params![text(edge, "source"), text(edge, "target"), edge.to_string()]).map_err(|e| err("引用保存", e))?;
        }
        tx.commit().map_err(|e| err("引用保存", e))
    }
    /// Citation edges between the given papers that follow from their stored reference
    /// lists: X cites Y when Y's OpenAlex id is in the reference list of X.
    fn reference_edges(&self, paper_ids: &[String]) -> Vec<Value> {
        let facts: Vec<(String, Value)> = paper_ids.iter().filter_map(|id| self.work_of(id).map(|f| (id.clone(), f))).collect();
        // A reference may point at any of the records OpenAlex holds for a paper.
        let mut by_openalex: HashMap<&str, &str> = HashMap::new();
        for (id, fact) in &facts {
            for other in fact["otherRecords"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                by_openalex.entry(other).or_insert(id.as_str());
            }
        }
        for (id, fact) in &facts {
            if !text(fact, "openalexId").is_empty() {
                by_openalex.insert(text(fact, "openalexId"), id.as_str());
            }
        }
        let mut edges: Vec<Value> = Vec::new();
        for (source, fact) in &facts {
            for reference in fact["referencedWorks"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if let Some(target) = by_openalex.get(reference).filter(|target| **target != source.as_str()) {
                    if !edges.iter().any(|e| e["source"] == source.as_str() && e["target"] == **target) {
                        edges.push(edge(source, target, "references", "reference-list"));
                    }
                }
            }
        }
        edges
    }
    /// Adds what a human already decided about an edge; edges without contexts stay unclassified.
    fn classified(&self, mut edges: Vec<Value>) -> CoreResult<Vec<Value>> {
        for edge in &mut edges {
            let summary = self.citation_classification(&json!({"sourcePaperId":edge["source"],"targetPaperId":edge["target"]}))?;
            if summary["contextCount"].as_u64().unwrap_or(0) > 0 {
                edge["contextAvailable"] = json!(true);
                edge["classification"] = summary["classification"].clone();
                edge["classificationMethod"] = summary["classificationMethod"].clone();
                edge["contextIds"] = summary["contextIds"].clone();
            }
        }
        Ok(edges)
    }
    fn facts_map(&self, nodes: &[Value]) -> Value {
        let mut works = serde_json::Map::new();
        for node in nodes {
            if let Some(facts) = self.work_of(text(node, "id")) {
                works.insert(text(node, "id").to_string(), facts);
            }
        }
        Value::Object(works)
    }
    /// The OpenAlex record of a paper. A stored paper is looked up by the record it is
    /// known by, then by its DOI; a request that names an OpenAlex id or DOI uses that.
    fn openalex_work(&self, paper: &Value, run_id: &str, module: &str) -> CoreResult<Value> {
        let doi = normalized_doi(text(paper, "doi"));
        let given = short_id(text(paper, "openalexId")).to_string();
        let stored = text(paper, "id");
        let known = if stored.is_empty() { None } else { self.work_of(stored).map(|facts| text(&facts, "openalexId").to_string()) };
        let by_id = |id: &str| (format!("works/{id}"), if doi.is_empty() { id.to_string() } else { doi.clone() });
        let (path, label) = match known.filter(|id| valid_openalex_id(id, 'W')) {
            Some(id) => by_id(&id),
            // An id the caller typed is what they mean; an id in stored metadata may belong
            // to a duplicate record, so the DOI goes first there.
            None if stored.is_empty() && valid_openalex_id(&given, 'W') => by_id(&given),
            None if !doi.is_empty() => (doi_work_path(&doi), doi.clone()),
            None if valid_openalex_id(&given, 'W') => by_id(&given),
            None => return Err(format!("{module}：论文尚无DOI或OpenAlex标识")),
        };
        let url = self.scholarly_url("OpenAlex", &path)?;
        let result = self.public_get("OpenAlex", url.as_str(), &label, run_id)?;
        if result["id"].as_str().map_or(true, str::is_empty) {
            let error = "OpenAlex 的响应中没有这篇论文的标识，不能当作没有引用关系";
            self.attempt_malformed(run_id, "OpenAlex", &label, error)?;
            return Err(format!("{module}：{error}"));
        }
        Ok(result)
    }

    /// `{paperId?, doi?, openalexId?, limit?, direction?}`: the paper, the works it cites
    /// and the works citing it. `direction` is `both` (default), `references` or `citing`.
    /// At most three requests: the work, one page of its references, one page of citing works.
    pub(crate) fn graph_expand(&self, args: &Value) -> CoreResult<Value> {
        let paper = if !text(args, "doi").is_empty() || !text(args, "openalexId").is_empty() { args.clone() } else { self.paper(text(args, "paperId"))? };
        let rows = args["limit"].as_u64().unwrap_or(12).clamp(1, 50) as usize;
        let direction = match text(args, "direction") {
            "references" => "references",
            "citing" => "citing",
            _ => "both",
        };
        let run_id = id("graph");
        let result = self.openalex_work(&paper, &run_id, "引用网络")?;
        let central = self.adopt_work(&result)?;
        let center_id = text(&central, "id").to_string();
        let center_openalex = short_id(text(&result, "id")).to_string();
        let referenced = id_list(&result["referenced_works"]);
        let mut nodes = vec![central.clone()];
        let mut edges: Vec<Value> = Vec::new();
        let mut failures = Vec::new();
        let mut requests = 1;
        let mut considered = 0;
        let mut shown_references = 0;
        if direction != "citing" && !referenced.is_empty() {
            considered = referenced.len().min(ID_BATCH);
            requests += 1;
            match self.openalex_by_ids(&referenced, rows, false, &format!("references-of:{center_openalex}"), &run_id) {
                Ok(works) => {
                    for work in &works {
                        match self.adopt_work(work) {
                            Ok(node) => {
                                shown_references += 1;
                                edges.push(edge(&center_id, text(&node, "id"), "references", "reference-list"));
                                push_node(&mut nodes, node);
                            }
                            Err(error) => failures.push(json!({"id":work["id"],"error":error})),
                        }
                    }
                }
                Err(error) => failures.push(json!({"direction":"references","error":error})),
            }
        }
        let mut total_citing = Value::Null;
        let mut shown_citing = 0;
        if direction != "references" {
            requests += 1;
            match self.openalex_works(&format!("cites:{center_openalex}"), None, rows, false, &format!("cites:{center_openalex}"), &run_id) {
                Ok((works, total)) => {
                    total_citing = json!(total);
                    for work in &works {
                        match self.adopt_work(work) {
                            Ok(node) => {
                                shown_citing += 1;
                                edges.push(edge(text(&node, "id"), &center_id, "cites", "citing-list"));
                                push_node(&mut nodes, node);
                            }
                            Err(error) => failures.push(json!({"id":work["id"],"error":error})),
                        }
                    }
                }
                Err(error) => failures.push(json!({"direction":"citing","error":error})),
            }
        }
        // Reference lists of the fetched works reveal citations between the neighbours.
        let node_ids: Vec<String> = nodes.iter().map(|n| text(n, "id").to_string()).collect();
        for derived in self.reference_edges(&node_ids) {
            if !edges.iter().any(|e| e["source"] == derived["source"] && e["target"] == derived["target"]) {
                edges.push(derived);
            }
        }
        edges.retain(|e| e["source"] != e["target"]);
        let edges = self.classified(edges)?;
        self.save_citation_edges(&edges, true)?;
        let citing_truncated = total_citing.as_u64().is_some_and(|total| total > shown_citing as u64);
        Ok(json!({
            "nodes":nodes,"edges":edges,"works":self.facts_map(&nodes),"center":center_id,
            "citationCount":result["cited_by_count"],"citationStatus":"fetched","source":"OpenAlex","updatedAt":now(),
            "failures":failures,"partialCoverage":!failures.is_empty(),
            "totalReferences":referenced.len(),"referencesConsidered":considered,"referencesShown":shown_references,
            "totalCiting":total_citing,"citingShown":shown_citing,
            "truncated":{"references":referenced.len() > shown_references,"citing":citing_truncated},
            "direction":direction,"limit":rows,"requests":requests,"classification":null,
            "notice":"引用关系来源OpenAlex；语义分类只使用已有人工核验的原文上下文，无上下文的边不分类。参考文献只在列表的前 50 篇中按被引次数取一页，施引文献按 OpenAlex 的默认排序取一页；truncated 为 true 表示还有未取回的部分。"
        }))
    }

    /// `{paperId, limit?}`: works OpenAlex lists as related to this one (`related_works`).
    pub(crate) fn graph_similar(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        let mut paper_id = text(&paper, "id").to_string();
        let rows = args["limit"].as_u64().unwrap_or(10).clamp(1, 25) as usize;
        let run_id = id("graph");
        let mut requests = 0;
        let mut center = paper.clone();
        let mut facts = self.work_of(&paper_id);
        if facts.as_ref().map_or(true, |f| f["relatedKnown"] != true) {
            requests += 1;
            let result = self.openalex_work(&paper, &run_id, "相似论文")?;
            center = self.adopt_work(&result)?;
            paper_id = text(&center, "id").to_string();
            facts = self.work_of(&paper_id);
        }
        let related = id_list(&facts.as_ref().map(|f| f["relatedWorks"].clone()).unwrap_or(Value::Null));
        if related.is_empty() {
            return Ok(json!({"nodes":[center],"relations":[],"works":self.facts_map(std::slice::from_ref(&paper)),"center":paper_id,"status":"insufficient-data","reason":"OpenAlex 没有为这篇论文提供相关作品列表。","requests":requests,"failures":[],"partialCoverage":false,"source":"OpenAlex"}));
        }
        requests += 1;
        let label = format!("related-to:{}", text(facts.as_ref().unwrap_or(&Value::Null), "openalexId"));
        let works = self.openalex_by_ids(&related, rows, false, &label, &run_id)?;
        let mut nodes = vec![center];
        let mut relations = Vec::new();
        let mut failures = Vec::new();
        for work in &works {
            match self.adopt_work(work) {
                Ok(node) => {
                    if text(&node, "id") != paper_id {
                        relations.push(json!({"source":paper_id,"target":text(&node,"id"),"kind":"similar","sourceName":"OpenAlex related_works","updatedAt":now()}));
                    }
                    push_node(&mut nodes, node);
                }
                Err(error) => failures.push(json!({"id":work["id"],"error":error})),
            }
        }
        // Newly fetched neighbours may cite, or be cited by, papers already stored.
        let node_ids: Vec<String> = nodes.iter().map(|n| text(n, "id").to_string()).collect();
        let edges = self.classified(self.reference_edges(&node_ids))?;
        self.save_citation_edges(&edges, false)?;
        Ok(json!({"nodes":nodes,"relations":relations,"edges":edges,"works":self.facts_map(&nodes),"center":paper_id,"status":"fetched","totalRelated":related.len(),"requests":requests,"failures":failures,"partialCoverage":!failures.is_empty(),"source":"OpenAlex","updatedAt":now(),"notice":"相似关系取自 OpenAlex 的 related_works 列表（按主题概念相近计算），不是引用关系，也不代表结论相似。"}))
    }

    /// `{authorId, limit?}`: the most recent works of an author already seen in the graph.
    pub(crate) fn graph_author(&self, args: &Value) -> CoreResult<Value> {
        let author = short_id(text(args, "authorId")).to_string();
        if !valid_openalex_id(&author, 'A') {
            return Err("关联作者：需要图谱数据中的 OpenAlex 作者标识".into());
        }
        let rows = args["limit"].as_u64().unwrap_or(10).clamp(1, 25) as usize;
        let run_id = id("graph");
        let (works, total) = self.openalex_works(&format!("author.id:{author}"), Some("publication_date:desc"), rows, false, &format!("author:{author}"), &run_id)?;
        let mut nodes = Vec::new();
        let mut failures = Vec::new();
        let mut name = Value::Null;
        for work in &works {
            if name.is_null() {
                name = work["authorships"].as_array().into_iter().flatten().find(|a| short_id(text(&a["author"], "id")) == author).map(|a| a["author"]["display_name"].clone()).unwrap_or(Value::Null);
            }
            match self.adopt_work(work) {
                Ok(node) => push_node(&mut nodes, node),
                Err(error) => failures.push(json!({"id":work["id"],"error":error})),
            }
        }
        let node_ids: Vec<String> = nodes.iter().map(|n| text(n, "id").to_string()).collect();
        let edges = self.classified(self.reference_edges(&node_ids))?;
        self.save_citation_edges(&edges, false)?;
        Ok(json!({"nodes":nodes,"edges":edges,"works":self.facts_map(&nodes),"author":{"id":author,"name":name},"total":total,"shown":nodes.len(),"requests":1,"failures":failures,"partialCoverage":!failures.is_empty(),"source":"OpenAlex","updatedAt":now(),"notice":"按 OpenAlex 作者标识列出其最近发表的作品；同名不同人的作者不会合并。"}))
    }

    /// `{paperIds}`: stored graph facts of these papers and the citation edges between them.
    /// No request is made; papers whose facts were never fetched are listed in `missing`.
    pub(crate) fn graph_facts(&self, args: &Value) -> CoreResult<Value> {
        let mut seen = HashSet::new();
        let ids: Vec<String> = args["paperIds"].as_array().ok_or("图谱数据需要paperIds数组")?.iter().filter_map(Value::as_str).filter(|id| !id.is_empty() && seen.insert(id.to_string())).map(str::to_string).collect();
        if ids.is_empty() || ids.len() > MAX_FACT_PAPERS {
            return Err(format!("图谱数据一次需要1至{MAX_FACT_PAPERS}篇论文"));
        }
        let mut works = serde_json::Map::new();
        let mut missing = Vec::new();
        for id in &ids {
            match self.work_of(id) {
                Some(facts) => {
                    works.insert(id.clone(), facts);
                }
                None => missing.push(json!(id)),
            }
        }
        self.save_citation_edges(&self.reference_edges(&ids), false)?;
        let stored: Vec<Value> = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let marks = (1..=ids.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(",");
            let mut stmt = db.prepare(&format!("SELECT data FROM citations WHERE source_id IN ({marks}) AND target_id IN ({marks})")).map_err(|e| err("图谱数据", e))?;
            let rows = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |r| r.get::<_, String>(0)).map_err(|e| err("图谱数据", e))?;
            rows.flatten().filter_map(|data| serde_json::from_str::<Value>(&data).ok()).collect()
        };
        let edges = self.classified(stored)?;
        Ok(json!({"works":works,"missing":missing,"edges":edges,"source":"workbench-graph-facts","notice":"works 是已从 OpenAlex 取得的参考文献列表、相关作品、作者与主题；missing 中的论文尚未取得这些数据，涉及它们的共被引、耦合、相似与主题关系无法计算。"}))
    }

    pub(crate) fn graph_delete(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("删除已保存的图谱需要明确确认 confirmed:true".into());
        }
        let removed = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("DELETE FROM research_graphs WHERE id=?1", [text(args, "id")]).map_err(|e| err("图谱删除", e))?;
        if removed == 0 {
            return Err("没有找到保存的图谱".into());
        }
        Ok(json!({"id":text(args,"id"),"deleted":true,"note":"只删除保存的视图；论文、引用关系与引用语境保留。"}))
    }
}
