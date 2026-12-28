use crate::{err, id, limit, now, text, Core, CoreResult};
use rusqlite::params;
use serde_json::{json, Value};

impl Core {
    pub(crate) fn citation_context_save(&self, args: &Value) -> CoreResult<Value> {
        let source_paper = self.paper(text(args, "sourcePaperId"))?;
        let target_paper = self.paper(text(args, "targetPaperId"))?;
        let source_id = text(&source_paper, "id");
        let target_id = text(&target_paper, "id");
        if source_id == target_id {
            return Err("引用上下文必须关联不同的源论文和被引用论文".into());
        }
        let quote = text(args, "quote").trim();
        let page = args["page"]
            .as_u64()
            .filter(|p| *p > 0)
            .ok_or("引用上下文需要实际PDF页码（从1开始）")?;
        let parser = if text(args, "sourceParser").is_empty() {
            text(args, "parserVersion")
        } else {
            text(args, "sourceParser")
        };
        if quote.is_empty()
            || quote.len() > 200_000
            || text(args, "source").trim().is_empty()
            || parser.trim().is_empty()
        {
            return Err(
                "引用上下文需要原文quote、实际来源和sourceParser，不能以被引次数代替".into(),
            );
        }
        let verification = if text(args, "verification").is_empty() {
            "pending"
        } else {
            text(args, "verification")
        };
        if !["pending", "verified", "rejected"].contains(&verification) {
            return Err("上下文核验状态只能为pending、verified或rejected".into());
        }
        if verification == "verified" && args["confirmed"] != true {
            return Err("标记已核验需要人工对照原文并明确确认 confirmed:true".into());
        }
        let context_id = if text(args, "id").is_empty() {
            id("citation-context")
        } else {
            text(args, "id").to_string()
        };
        if !context_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err("引用上下文ID无效".into());
        }
        let mut item = json!({"id":context_id,"sourcePaperId":source_id,"targetPaperId":target_id,"sourceTitle":source_paper["title"],"targetTitle":target_paper["title"],"quote":quote,"page":page,"source":text(args,"source"),"sourceParser":parser,"verification":verification,"classification":"unknown","classificationMethod":null,"createdAt":now(),"updatedAt":now()});
        // Where the passage is: which attachment and section, and how it was found. Optional,
        // and never a substitute for the human review.
        for key in ["attachmentKey", "section", "marker", "markerStyle", "origin", "locator"] {
            let value: String = text(args, key).trim().chars().take(300).collect();
            if !value.is_empty() {
                item[key] = json!(value);
            }
        }
        // A context taken from an indexed passage keeps the link to it only while the quote
        // really is in that passage of the citing paper; the page status is derived from the
        // passage whenever the context is read, never taken from the caller.
        if let Some(passage) = self.passage_by_id(text(args, "passageId")) {
            if text(&passage, "paperId") == source_id && crate::research::find_span(text(&passage, "quote"), quote).is_some() {
                item["passageId"] = passage["id"].clone();
                item["attachmentKey"] = passage["attachmentKey"].clone();
                if text(&item, "section").is_empty() && !text(&passage, "section").is_empty() {
                    item["section"] = passage["section"].clone();
                }
            }
        }
        if verification == "verified" {
            item["verifiedAt"] = json!(now());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("引用上下文", e))?;
        if let Ok(stored) = tx.query_row(
            "SELECT data FROM citation_contexts WHERE id=?1",
            [&context_id],
            |r| r.get::<_, String>(0),
        ) {
            let old: Value = serde_json::from_str(&stored).map_err(|e| err("上下文JSON", e))?;
            if source_id != text(&old, "sourcePaperId") || target_id != text(&old, "targetPaperId")
            {
                return Err("已有上下文不能更换关联论文，请另建上下文记录".into());
            }
            if !text(args, "expectedUpdatedAt").is_empty()
                && text(args, "expectedUpdatedAt") != text(&old, "updatedAt")
            {
                return Err("引用上下文已修改，请重新读取后核验".into());
            }
            item["createdAt"] = old["createdAt"].clone();
            // A model's suggestion belongs to the exact wording it was made for.
            if text(&old, "quote") == quote && old["suggestion"].is_object() {
                item["suggestion"] = old["suggestion"].clone();
            }
        }
        tx.execute("INSERT INTO citation_contexts(id,source_paper_id,target_paper_id,data) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET source_paper_id=excluded.source_paper_id,target_paper_id=excluded.target_paper_id,data=excluded.data",params![context_id,source_id,target_id,item.to_string()]).map_err(|e|err("引用上下文保存",e))?;
        // Editing a quote invalidates its previous semantic decision.
        refresh_context_edge(&tx, source_id, target_id)?;
        tx.commit().map_err(|e| err("引用上下文事务", e))?;
        Ok(json!({"context":item}))
    }
    pub(crate) fn citation_context_list(&self, args: &Value) -> CoreResult<Value> {
        let mut items = Vec::new();
        {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let mut stmt=db.prepare("SELECT data FROM citation_contexts WHERE (?1='' OR source_paper_id=?1) AND (?2='' OR target_paper_id=?2) ORDER BY rowid DESC").map_err(|e|err("引用上下文",e))?;
            let rows = stmt
                .query_map(
                    params![text(args, "sourcePaperId"), text(args, "targetPaperId")],
                    |r| r.get::<_, String>(0),
                )
                .map_err(|e| err("引用上下文", e))?;
            for row in rows {
                items.push(
                    serde_json::from_str::<Value>(&row.map_err(|e| err("引用上下文", e))?)
                        .map_err(|e| err("引用上下文JSON", e))?,
                );
            }
        }
        // Whether the page may be opened: a person confirmed it, or the passage the quote
        // was taken from has a page that was checked against the current PDF.
        let mut trust = crate::research::PageTrust::new();
        for item in &mut items {
            let (status, linkable) = if text(item, "verification") == "verified" {
                ("human-verified".to_string(), true)
            } else if !text(item, "passageId").is_empty() {
                let (status, linkable, page) = self.quote_location(text(item, "passageId"), text(item, "quote"), &mut trust);
                let same_page = page == item["page"];
                (status, linkable && same_page)
            } else {
                ("unverified".to_string(), false)
            };
            item["pageStatus"] = json!(status);
            item["pageLinkable"] = json!(linkable);
        }
        Ok(
            json!({"items":items,"classification":if items.is_empty(){Some("unknown")}else{None},"source":"fulltext-context-records"}),
        )
    }
    pub(crate) fn citation_context_classify(&self, args: &Value) -> CoreResult<Value> {
        let class = text(args, "classification");
        if !["supporting", "contrasting", "mentioning", "unknown"].contains(&class) {
            return Err("引用分类只能为supporting、contrasting、mentioning或unknown".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("引用人工分类", e))?;
        let stored: String = tx
            .query_row(
                "SELECT data FROM citation_contexts WHERE id=?1",
                [text(args, "id")],
                |r| r.get(0),
            )
            .map_err(|_| "引用人工分类：上下文不存在，只能保持unknown".to_string())?;
        let mut item: Value =
            serde_json::from_str(&stored).map_err(|e| err("引用上下文JSON", e))?;
        if class != "unknown"
            && (text(&item, "verification") != "verified"
                || text(&item, "quote").trim().is_empty()
                || item["page"].as_u64().unwrap_or(0) == 0
                || text(&item, "sourceParser").is_empty()
                || text(&item, "source").is_empty()
                || args["confirmed"] != true)
        {
            return Err(
                "需先核验真实引用原文、页码和解析来源，再由人工确认分类；被引次数不能用于分类"
                    .into(),
            );
        }
        item["classification"] = json!(class);
        item["classificationMethod"] = if class == "unknown" {
            Value::Null
        } else {
            json!("human-context-review")
        };
        // Why the person decided so; a model's suggestion may be adopted but never decides.
        let basis: String = text(args, "basis").trim().chars().take(1000).collect();
        let adopted = args["adoptSuggestion"] == true && item["suggestion"].is_object() && text(&item["suggestion"], "classification") == class;
        item["classificationBasis"] = if class == "unknown" {
            Value::Null
        } else if !basis.is_empty() {
            json!(basis)
        } else if adopted {
            json!(format!("采纳模型建议：{}", text(&item["suggestion"], "rationale")))
        } else {
            Value::Null
        };
        if item["suggestion"].is_object() {
            item["suggestion"]["status"] = json!(if class == "unknown" { "pending-human-review" } else if adopted { "adopted-by-human" } else { "not-adopted" });
        }
        item["classifiedAt"] = json!(now());
        item["updatedAt"] = json!(now());
        tx.execute(
            "UPDATE citation_contexts SET data=?1 WHERE id=?2",
            params![item.to_string(), text(&item, "id")],
        )
        .map_err(|e| err("引用人工分类", e))?;
        refresh_context_edge(
            &tx,
            text(&item, "sourcePaperId"),
            text(&item, "targetPaperId"),
        )?;
        tx.commit().map_err(|e| err("引用分类事务", e))?;
        Ok(json!({"context":item}))
    }
    /// Deletes one context and recomputes what the remaining ones say about the edge.
    pub(crate) fn citation_context_remove(&self, context_id: &str, source_id: &str, target_id: &str) -> CoreResult<()> {
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("引用上下文删除", e))?;
        tx.execute("DELETE FROM citation_contexts WHERE id=?1", [context_id]).map_err(|e| err("引用上下文删除", e))?;
        refresh_context_edge(&tx, source_id, target_id)?;
        tx.commit().map_err(|e| err("引用上下文删除", e))
    }
    pub(crate) fn citation_classification(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let summary = context_summary(
            &db,
            text(args, "sourcePaperId"),
            text(args, "targetPaperId"),
        )?;
        Ok(summary)
    }
    pub(crate) fn notes_search(&self, args: &Value) -> CoreResult<Value> {
        let query = text(args, "query").trim();
        if query.is_empty() {
            return Ok(json!({"items":[],"source":"notes-fts5"}));
        }
        let fts = query
            .split_whitespace()
            .map(|s| format!("\"{}\"", s.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" OR ");
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut stmt=db.prepare("SELECT notes.id,notes.paper_id,notes.title,notes.content,notes.updated_at,snippet(notes_fts,1,'[',']',' … ',36) FROM notes_fts JOIN notes ON notes_fts.rowid=notes.rowid WHERE notes_fts MATCH ?1 AND NOT EXISTS(SELECT 1 FROM local_trash WHERE kind='note' AND object_id=notes.id AND restored_at IS NULL) ORDER BY bm25(notes_fts) LIMIT ?2").map_err(|e|err("笔记全文检索",e))?;
        let rows=stmt.query_map(params![fts,limit(args)*4],|r|Ok(json!({"id":r.get::<_,String>(0)?,"paperId":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"content":r.get::<_,String>(3)?,"updatedAt":r.get::<_,String>(4)?,"snippet":r.get::<_,String>(5)?,"source":"personal-note","verification":"user-note"}))).map_err(|e|err("笔记全文检索",e))?;
        let mut items = Vec::new();
        for row in rows {
            let note = row.map_err(|e| err("笔记全文检索", e))?;
            if args["paperIds"]
                .as_array()
                .map(|ids| {
                    ids.iter()
                        .any(|p| p.as_str() == Some(text(&note, "paperId")))
                })
                .unwrap_or(true)
            {
                items.push(note);
                if items.len() >= limit(args) {
                    break;
                }
            }
        }
        Ok(json!({"items":items,"source":"notes-fts5","query":query}))
    }
    pub(crate) fn note_backlinks(&self, args: &Value) -> CoreResult<Value> {
        let notes = self.notes("")?;
        let notes = notes["items"].as_array().cloned().unwrap_or_default();
        let note_id = if text(args, "noteId").is_empty() {
            text(args, "id")
        } else {
            text(args, "noteId")
        };
        let paper_id = text(args, "paperId");
        let selected = if note_id.is_empty() {
            None
        } else {
            Some(
                notes
                    .iter()
                    .find(|n| text(n, "id") == note_id)
                    .ok_or("目标笔记不存在")?,
            )
        };
        if selected.is_none() && paper_id.is_empty() {
            return Err("反向链接需要noteId或paperId".into());
        }
        let title = selected.map(|n| text(n, "title")).unwrap_or("");
        let same_titles = notes.iter().filter(|n| text(n, "title") == title).count();
        let mut items = Vec::new();
        for note in &notes {
            if !note_id.is_empty() && text(note, "id") == note_id {
                continue;
            }
            let mut types = Vec::new();
            for target in link_targets(text(note, "content")) {
                if !note_id.is_empty() && (target == note_id || target == format!("note:{note_id}"))
                {
                    types.push("note-id");
                }
                if !title.is_empty() && target == title {
                    types.push(if same_titles > 1 {
                        "ambiguous-note-title"
                    } else {
                        "note-title"
                    });
                }
                if !paper_id.is_empty() && target == format!("paper:{paper_id}") {
                    types.push("paper-link");
                }
            }
            if !paper_id.is_empty() && text(note, "paperId") == paper_id {
                types.push("paper-association");
            }
            types.sort();
            types.dedup();
            if !types.is_empty() {
                let mut n = note.clone();
                n["matchTypes"] = json!(types);
                items.push(n);
            }
        }
        let outgoing=selected.map(|note|link_targets(text(note,"content")).into_iter().map(|target|{let key=target.strip_prefix("note:").unwrap_or(&target);let matches=notes.iter().filter(|n|text(n,"id")==key||text(n,"title")==key).collect::<Vec<_>>();json!({"target":target,"kind":if target.starts_with("paper:"){"paper"}else{"note"},"resolvedNoteIds":matches.iter().map(|n|n["id"].clone()).collect::<Vec<_>>(),"ambiguous":matches.len()>1})}).collect::<Vec<_>>()).unwrap_or_default();
        Ok(
            json!({"target":{"noteId":note_id,"title":title,"paperId":paper_id},"items":items,"outgoing":outgoing,"source":"explicit-wiki-and-rwb-links","notice":"同名标题链接标为ambiguous；稳定note ID可消除歧义"}),
        )
    }
}

fn context_summary(
    db: &rusqlite::Connection,
    source_id: &str,
    target_id: &str,
) -> CoreResult<Value> {
    let mut stmt = db
        .prepare(
            "SELECT data FROM citation_contexts WHERE source_paper_id=?1 AND target_paper_id=?2",
        )
        .map_err(|e| err("引用分类摘要", e))?;
    let rows = stmt
        .query_map(params![source_id, target_id], |r| r.get::<_, String>(0))
        .map_err(|e| err("引用分类摘要", e))?;
    let mut decisions = Vec::new();
    let mut ids = Vec::new();
    let mut count = 0;
    for row in rows {
        count += 1;
        let item: Value = serde_json::from_str(&row.map_err(|e| err("引用分类摘要", e))?)
            .map_err(|e| err("引用上下文JSON", e))?;
        let class = text(&item, "classification");
        if text(&item, "verification") == "verified"
            && text(&item, "classificationMethod") == "human-context-review"
            && text(&item, "sourcePaperId") == source_id
            && text(&item, "targetPaperId") == target_id
            && !text(&item, "source").trim().is_empty()
            && !text(&item, "sourceParser").trim().is_empty()
            && ["supporting", "contrasting", "mentioning"].contains(&class)
            && !text(&item, "quote").is_empty()
            && item["page"].as_u64().unwrap_or(0) > 0
        {
            if !decisions.iter().any(|s| s == class) {
                decisions.push(class.to_string());
            }
            ids.push(item["id"].clone());
        }
    }
    let class = if decisions.is_empty() {
        "unknown"
    } else if decisions.len() > 1 {
        "mixed"
    } else {
        decisions[0].as_str()
    };
    Ok(
        json!({"sourcePaperId":source_id,"targetPaperId":target_id,"classification":class,"contextIds":ids,"contextCount":count,"classifiedContexts":ids.len(),"classificationMethod":if ids.is_empty(){None}else{Some("human-context-review")},"reason":if count==0{"未取得引用上下文"}else if ids.is_empty(){"上下文尚未人工核验和分类"}else{"仅汇总人工核验过的引用上下文"}}),
    )
}
fn refresh_context_edge(
    tx: &rusqlite::Transaction,
    source_id: &str,
    target_id: &str,
) -> CoreResult<()> {
    let summary = context_summary(tx, source_id, target_id)?;
    let stored: Option<String> = tx
        .query_row(
            "SELECT data FROM citations WHERE source_id=?1 AND target_id=?2",
            params![source_id, target_id],
            |r| r.get(0),
        )
        .ok();
    // Pending user-supplied text does not create a confirmed citation edge.
    if stored.is_none() && summary["classifiedContexts"].as_u64().unwrap_or(0) == 0 {
        return Ok(());
    }
    let mut edge=stored.and_then(|v|serde_json::from_str::<Value>(&v).ok()).unwrap_or(json!({"source":source_id,"target":target_id,"kind":"cites","sourceName":"human-reviewed-fulltext"}));
    edge["classification"] = summary["classification"].clone();
    edge["contextAvailable"] = json!(summary["contextCount"].as_u64().unwrap_or(0) > 0);
    edge["contextIds"] = summary["contextIds"].clone();
    edge["classificationMethod"] = summary["classificationMethod"].clone();
    edge["updatedAt"] = json!(now());
    tx.execute("INSERT INTO citations(source_id,target_id,data) VALUES(?1,?2,?3) ON CONFLICT(source_id,target_id) DO UPDATE SET data=excluded.data",params![source_id,target_id,edge.to_string()]).map_err(|e|err("引用分类边保存",e))?;
    Ok(())
}
fn link_targets(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find("[[") {
        rest = &rest[start + 2..];
        let Some(end) = rest.find("]]") else { break };
        let target = rest[..end].split('|').next().unwrap_or("").trim();
        if !target.is_empty() {
            out.push(target.to_string());
        }
        rest = &rest[end + 2..];
    }
    for (kind, prefix) in [("paper", "rwb://paper/"), ("note", "rwb://note/")] {
        let mut rest = content;
        while let Some(start) = rest.find(prefix) {
            rest = &rest[start + prefix.len()..];
            let end = rest
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '?' | '#' | ')' | '>' | '"' | '\'' | '`')
                })
                .unwrap_or(rest.len());
            if end > 0 {
                out.push(format!("{kind}:{}", &rest[..end]));
            }
            rest = &rest[end..];
        }
    }
    out.sort();
    out.dedup();
    out
}
