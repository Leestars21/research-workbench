//! Read-only source collection for staged analysis. Never calls source_check or indexing.
use crate::{err, hash, text, Core, CoreResult};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs, io::Read, path::Path};

fn file_hash(path: &Path) -> CoreResult<String> {
    let mut file = fs::File::open(path).map_err(|e| err("分段来源只读核对", e))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let length = file
            .read(&mut buffer)
            .map_err(|e| err("分段来源只读核对", e))?;
        if length == 0 {
            break;
        }
        hasher.update(&buffer[..length]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn stable(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| {
                    ![
                        "checkedAt",
                        "verifiedAt",
                        "cachedAt",
                        "lastReadAt",
                        "updated_at",
                    ]
                    .contains(&key.as_str())
                })
                .map(|(key, value)| (key.clone(), stable(value)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(stable).collect()),
        _ => value.clone(),
    }
}

fn same_file_locator(original: &Value, current: &Value) -> bool {
    let (Some(original), Some(current)) = (original.as_str(), current.as_str()) else {
        return false;
    };
    let (original, current) = (Path::new(original), Path::new(current));
    if !original.is_absolute() || !current.is_absolute() {
        return false;
    }
    match (fs::canonicalize(original), fs::canonicalize(current)) {
        (Ok(original), Ok(current)) => {
            original == current && original.metadata().is_ok_and(|metadata| metadata.is_file())
        }
        _ => false,
    }
}

fn snapshot_unchanged(original: &Value, current: &Value) -> bool {
    let (Some(original), Some(current)) = (original.as_object(), current.as_object()) else {
        return original == current;
    };
    original.keys().chain(current.keys()).all(|field| {
        let before = original.get(field);
        let after = current.get(field);
        match field.as_str() {
            "metadataSource" if before.is_none_or(Value::is_null) => {
                after.is_none_or(Value::is_null)
                    || after.and_then(Value::as_str).is_some_and(|source| {
                        matches!(source, "cache" | "local" | "zotero-local-api")
                    })
            }
            "metadataComplete" if before.is_none_or(Value::is_null) => {
                after.is_none_or(Value::is_null) || after.is_some_and(Value::is_boolean)
            }
            "path" if before != after => before
                .zip(after)
                .is_some_and(|(before, after)| same_file_locator(before, after)),
            _ => before == after,
        }
    })
}

/// Compares live read inputs against the immutable plan without rewriting either.
/// Audit values unknown in the frozen plan may match legal current observations;
/// changed locators must resolve to the same actual file.
pub(super) fn unchanged_for_reading(original: &Value, current: &Value) -> bool {
    match (original, current) {
        (Value::Object(original), Value::Object(current)) => {
            original.len() == current.len()
                && original.iter().all(|(field, before)| {
                    current.get(field).is_some_and(|after| {
                        if matches!(field.as_str(), "nativeSourceSnapshot" | "sourceSnapshot") {
                            snapshot_unchanged(before, after)
                        } else {
                            unchanged_for_reading(before, after)
                        }
                    })
                })
        }
        (Value::Array(original), Value::Array(current)) => {
            original.len() == current.len()
                && original
                    .iter()
                    .zip(current)
                    .all(|(before, after)| unchanged_for_reading(before, after))
        }
        _ => original == current,
    }
}

fn document(source: Value, body: String) -> Value {
    json!({"source":source,"body":body})
}
fn required_id(value: &Value, field: &str) -> CoreResult<String> {
    let id = text(value, field);
    if !crate::reading::valid_id(id) {
        return Err(format!("资料 {field} 标识无效。"));
    }
    Ok(id.to_string())
}
fn excluded(request: &Value, paper: &str, key: &str) -> bool {
    request["excluded"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|value| {
            value
                .as_str()
                .is_some_and(|id| id == paper || id == key || id == format!("{paper}::{key}"))
                || value["paperId"] == paper
                    && (value["attachmentKey"].is_null() || value["attachmentKey"] == key)
        })
}

impl Core {
    fn analysis_selection_guard(&self, selection: &Value) -> CoreResult<Value> {
        if text(selection, "paperId").is_empty() || text(selection, "attachmentKey").is_empty() {
            return Ok(Value::Null);
        }
        let paper = self.paper(required_id(selection, "paperId")?.as_str())?;
        let key = required_id(selection, "attachmentKey")?;
        let attachment = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let raw: Option<String> = db
                .query_row(
                    "SELECT data FROM attachments WHERE paper_id=?1 AND key=?2",
                    params![text(&paper, "id"), key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| err("选区原来源", e))?;
            raw.map(|raw| serde_json::from_str::<Value>(&raw).map_err(|e| err("选区原来源", e)))
                .transpose()?
                .ok_or("选区原附件已不存在。")?
        };
        let sha = file_hash(Path::new(text(&attachment, "path")))?;
        let state = self.attachment_state(text(&paper, "id"), &key)?;
        let snapshot = selection
            .get("sourceSnapshot")
            .filter(|value| value.is_object())
            .or_else(|| selection.get("snapshot").filter(|value| value.is_object()));
        if let Some(snapshot) = snapshot {
            if !text(snapshot, "contentSha256").is_empty() && snapshot["contentSha256"] != sha {
                return Err("原选区附件内容已变化，请重新选择当前原文。".into());
            }
            for (field, value) in [
                ("paperId", paper["id"].clone()),
                ("attachmentKey", json!(key)),
            ] {
                if !snapshot[field].is_null() && snapshot[field] != value {
                    return Err("选区原来源身份不一致。".into());
                }
            }
        }
        if matches!(
            text(&state, "sourceStatus"),
            "deleted" | "unavailable" | "replaced"
        ) || state["associationStatus"] == "mapping-changed"
        {
            return Err("选区原附件来源已不可用。".into());
        }
        let library = self.analysis_library(&paper)?;
        if let Some(snapshot) = snapshot {
            if !text(snapshot, "libraryIdentity").is_empty()
                && snapshot["libraryIdentity"] != library
            {
                return Err("选区属于另一个资料库。".into());
            }
        }
        Ok(
            json!({"paperFingerprint":super::fingerprint(&stable(&paper)),"attachmentFingerprint":super::fingerprint(&stable(&attachment)),"libraryIdentity":library,"pdfSha256":sha,"stateSha256":state["sha256"]}),
        )
    }
    fn analysis_library(&self, paper: &Value) -> CoreResult<String> {
        if text(paper, "key").is_empty() {
            return Ok(format!("local:{}", crate::workspace_id(&self.root)));
        }
        let binding = self
            .get_setting("zoteroLibraryBinding")?
            .ok_or("尚未绑定文献库，请先连接并读取文献；分段预览没有改写绑定。")?;
        let library = text(&binding, "identity").to_string();
        if library.is_empty() || library.len() > 512 || library.chars().any(char::is_control) {
            return Err("已绑定文献库身份无效。".into());
        }
        let current = self.zotero_library_identity();
        for field in ["serverId", "dataDirIdentity"] {
            if !text(&binding, field).is_empty()
                && !text(&current, field).is_empty()
                && binding[field] != current[field]
            {
                return Err("当前文献库与已绑定资料不同，请回到原库。".into());
            }
        }
        if !text(paper, "libraryIdentity").is_empty() && paper["libraryIdentity"] != library {
            return Err("文献属于另一个资料库，未纳入分段计划。".into());
        }
        Ok(library)
    }
    fn analysis_paper(
        &self,
        requested: &Value,
        request: &Value,
        project_id: &str,
    ) -> CoreResult<(Vec<Value>, Vec<Value>)> {
        let id = required_id(requested, "paperId")?;
        let paper = self.paper(&id)?;
        let id = text(&paper, "id");
        {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            if crate::local_lifecycle::deleted(&db, "paper", id)?
                || paper["deleted"] == true
                || paper["trashed"] == true
                || paper["zoteroStatus"] == "deleted"
            {
                return Err("文献已经删除或在回收站。".into());
            }
        }
        let library = self.analysis_library(&paper)?;
        let requested_key = text(requested, "attachmentKey");
        let mut attachments = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
            let mut query = db
                .prepare("SELECT data FROM attachments WHERE paper_id=?1 ORDER BY key")
                .map_err(|e| err("分段附件列表", e))?;
            let rows = query
                .query_map([id], |row| row.get::<_, String>(0))
                .map_err(|e| err("分段附件列表", e))?;
            rows.map(|row| {
                serde_json::from_str::<Value>(&row.map_err(|e| err("分段附件列表", e))?)
                    .map_err(|e| err("分段附件数据", e))
            })
            .collect::<CoreResult<Vec<_>>>()?
        };
        if !requested_key.is_empty() {
            attachments.retain(|value| value["key"] == requested_key);
        } else {
            let preferred = attachments
                .iter()
                .find(|value| value["preferred"] == true || value["role"] == "main")
                .cloned();
            if let Some(preferred) = preferred {
                attachments = vec![preferred];
            }
        }
        attachments.retain(|value| {
            text(value, "path").to_lowercase().ends_with(".pdf")
                || value["contentType"] == "application/pdf"
        });
        let mut issues = Vec::new();
        let chosen = if attachments.len() == 1 {
            attachments.pop()
        } else {
            None
        };
        let mut documents = Vec::new();
        if let Some(attachment) = chosen {
            let key = text(&attachment, "key");
            let state = self.attachment_state(id, key)?;
            if excluded(request, id, key) || state["contextExcluded"] == true {
                return Ok((
                    Vec::new(),
                    vec![
                        json!({"code":"excluded","paperId":id,"attachmentKey":key,"message":"所选附件已排除在本次上下文之外。"}),
                    ],
                ));
            }
            let read = (|| -> CoreResult<Vec<Value>> {
                if !text(&attachment, "parentKey").is_empty()
                    && attachment["parentKey"] != paper["key"]
                {
                    return Err("附件父条目已变化。".into());
                }
                for stored in [&attachment, &state] {
                    if !text(stored, "libraryIdentity").is_empty()
                        && stored["libraryIdentity"] != library
                    {
                        return Err("附件属于另一个资料库。".into());
                    }
                }
                if matches!(
                    text(&state, "sourceStatus"),
                    "deleted" | "unavailable" | "replaced"
                ) || state["associationStatus"] == "mapping-changed"
                {
                    return Err("附件来源不可用或关联已变化。".into());
                }
                let sha = file_hash(Path::new(text(&attachment, "path")))?;
                if text(&state, "sha256").is_empty() || state["sha256"] != sha {
                    return Err("附件字节与已读取来源不同，请重新打开附件建立当前索引。".into());
                }
                let indexes = {
                    let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
                    let mut query=db.prepare("SELECT parser,fingerprint,data,indexed_at FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 ORDER BY parser").map_err(|e|err("分段提取版本",e))?;
                    let rows = query
                        .query_map(params![id, key], |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                                row.get::<_, String>(3)?,
                            ))
                        })
                        .map_err(|e| err("分段提取版本", e))?;
                    rows.collect::<Result<Vec<_>, _>>()
                        .map_err(|e| err("分段提取版本", e))?
                };
                let mineru = self.page_trust(id, key);
                let pdf = self.text_index_state(id, key);
                let parser = if mineru["contentVerified"] == true
                    && self.mineru_index_state(id, key)["current"] == true
                {
                    "mineru"
                } else if pdf["current"] == true && pdf["indexed"] == true {
                    "pdfjs-text"
                } else {
                    return Err("没有与当前附件核验一致的正文索引。".into());
                };
                let pattern = if parser == "mineru" {
                    "mineru%"
                } else {
                    "pdfjs-text"
                };
                let rows = {
                    let db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
                    let mut query=db.prepare("SELECT id,text,page,section,section_id,kind,block_index,parser_version,fingerprint,quote_source,raw FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version LIKE ?3 ORDER BY block_index,id").map_err(|e|err("完整分段正文",e))?;
                    let rows=query.query_map(params![id,key,pattern],|row|Ok(json!({"id":row.get::<_,String>(0)?,"body":row.get::<_,String>(1)?,"page":row.get::<_,Option<i64>>(2)?,"section":row.get::<_,String>(3)?,"sectionId":row.get::<_,String>(4)?,"kind":row.get::<_,String>(5)?,"blockIndex":row.get::<_,Option<i64>>(6)?,"parserVersion":row.get::<_,String>(7)?,"fingerprint":row.get::<_,String>(8)?,"quoteSource":row.get::<_,String>(9)?,"raw":row.get::<_,Option<String>>(10)?}))).map_err(|e|err("完整分段正文",e))?;
                    rows.collect::<Result<Vec<_>, _>>()
                        .map_err(|e| err("完整分段正文", e))?
                };
                if rows.is_empty() {
                    return Err("索引尚无可读正文。".into());
                }
                let mut found = Vec::new();
                for row in rows {
                    if matches!(text(&row, "kind"), "reference" | "footnote")
                        || text(&row, "section").to_lowercase() == "references"
                    {
                        continue;
                    }
                    let body = text(&row, "body").to_string();
                    if body.trim().is_empty() {
                        continue;
                    }
                    let linkable = parser == "pdfjs-text"
                        || row["quoteSource"] == "pdf-text-layer"
                            && mineru["comparedWithCurrentFile"] == true;
                    let page = if linkable {
                        row["page"].clone()
                    } else {
                        Value::Null
                    };
                    let mut snapshot = stable(&state["sourceSnapshot"]);
                    if !snapshot.is_object() {
                        snapshot = json!({});
                    }
                    for (field, value) in [
                        ("workspaceId", json!(crate::workspace_id(&self.root))),
                        ("libraryIdentity", json!(library)),
                        ("paperId", json!(id)),
                        ("itemKey", paper["key"].clone()),
                        ("attachmentKey", json!(key)),
                        ("contentSha256", json!(sha)),
                        ("contentStatus", json!("current")),
                        ("extractionMethod", json!(parser)),
                        ("extractionVersion", row["parserVersion"].clone()),
                        ("extractionFingerprint", row["fingerprint"].clone()),
                    ] {
                        snapshot[field] = value;
                    }
                    let source_id = format!("{id}:{key}:{}", text(&row, "id"));
                    let source = json!({"sourceKind":"paper","sourceKey":format!("{project_id}:paper:{source_id}"),"sourceId":source_id,"projectId":if project_id.is_empty(){Value::Null}else{json!(project_id)},"paperId":id,"attachmentKey":key,"title":paper["title"],"version":{"paperFingerprint":super::fingerprint(&stable(&paper)),"attachmentFingerprint":super::fingerprint(&stable(&attachment)),"indexFingerprint":super::fingerprint(&json!(indexes)),"pdfSha256":sha,"chunkFingerprint":super::fingerprint(&row)},"contentFingerprint":hash(body.as_bytes()),"locator":{"passageId":row["id"],"section":row["section"],"sectionId":row["sectionId"],"page":page,"blockIndex":row["blockIndex"]},"section":row["section"],"level":if parser == "mineru"{"fulltext-mineru"}else{"fulltext-pdf-text"},"verification":if linkable{"pdf-text-layer-extraction"}else{"parser-output-unverified"},"page":page,"pageLinkable":linkable && row["page"].as_i64().is_some_and(|page|page>0),"nativeSourceSnapshot":snapshot});
                    found.push(document(source, body));
                }
                Ok(found)
            })();
            match read {Ok(found)=>documents=found,Err(message)=>issues.push(json!({"code":"body-unavailable","paperId":id,"attachmentKey":key,"message":message}))}
        } else if !excluded(request, id, requested_key) {
            issues.push(json!({"code":"attachment-unresolved","paperId":id,"message":"缺少明确可用附件；请先选择并读取 PDF。"}));
        }
        if documents.is_empty()
            && !excluded(request, id, requested_key)
            && !text(&paper, "abstract").trim().is_empty()
        {
            let body = text(&paper, "abstract").to_string();
            documents.push(document(json!({"sourceKind":"paper","sourceKey":format!("{project_id}:paper:{id}:abstract"),"sourceId":format!("{id}:abstract"),"projectId":if project_id.is_empty(){Value::Null}else{json!(project_id)},"paperId":id,"attachmentKey":null,"title":paper["title"],"version":{"paperFingerprint":super::fingerprint(&stable(&paper)),"libraryIdentity":library},"contentFingerprint":hash(body.as_bytes()),"locator":{"section":"摘要","page":null},"section":"摘要","level":"metadata-abstract","verification":"metadata-only","page":null,"pageLinkable":false}),body));
        }
        Ok((documents, issues))
    }
    pub(super) fn analysis_documents(&self, request: &Value) -> CoreResult<Value> {
        let scope = &request["scope"];
        let mut documents = Vec::new();
        let mut issues = Vec::new();
        let mut scope_state = Value::Null;
        let mut papers = Vec::new();
        match text(scope, "kind") {
            "selection" => {
                let selection = &request["selection"];
                let segments = selection["segments"]
                    .as_array()
                    .cloned()
                    .filter(|segments| !segments.is_empty())
                    .unwrap_or_else(|| vec![selection.clone()]);
                if segments.is_empty() || segments.len() > 32 {
                    return Err("请提供 1–32 个原选区片段。".into());
                }
                for (index, segment) in segments.iter().enumerate() {
                    let body = text(segment, "quote").to_string();
                    if body.trim().is_empty() {
                        continue;
                    }
                    let source_id = format!("selection-{}", index + 1);
                    documents.push(document(json!({"sourceKind":"selection","sourceKey":source_id,"sourceId":source_id,"title":selection["paperTitle"].as_str().unwrap_or("当前选区"),"paperId":selection["paperId"],"attachmentKey":selection["attachmentKey"],"version":{"selectionFingerprint":super::fingerprint(&stable(selection))},"contentFingerprint":hash(body.as_bytes()),"locator":{"segmentIndex":index,"page":segment["page"]},"level":"user-selection","verification":"user-provided-source-unverified","page":segment["page"],"pageLinkable":false,"nativeSourceSnapshot":selection["sourceSnapshot"]}),body));
                }
                if documents.is_empty() {
                    return Err("当前选区为空。".into());
                }
                // The user's selected text is the entire scope; never expand it to a PDF.
                scope_state = json!({"selectionFingerprint":super::fingerprint(selection),"sourceGuard":self.analysis_selection_guard(selection)?});
            }
            "project" => {
                required_id(scope, "projectId")?;
                let project = self.analysis_project_documents(scope)?;
                documents.extend(
                    project["documents"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .cloned(),
                );
                issues.extend(project["issues"].as_array().into_iter().flatten().cloned());
                scope_state = project["scopeState"].clone();
                for id in project["papers"].as_array().into_iter().flatten() {
                    papers.push(json!({"paperId":id}));
                }
            }
            "attachment" => {
                required_id(scope, "attachmentKey")?;
                papers.push(scope.clone());
            }
            "papers" => {
                let entries = scope["items"]
                    .as_array()
                    .filter(|items| !items.is_empty())
                    .ok_or("请选择资料。")?;
                for entry in entries {
                    papers.push(if entry.is_string() {
                        json!({"paperId":entry})
                    } else {
                        entry.clone()
                    });
                }
            }
            "library" | "collection" => {
                if scope["kind"] == "collection"
                    && !crate::zotero::valid_key(text(scope, "collectionKey"))
                {
                    return Err("分类标识无效。".into());
                }
                let mut cached=self.cached_papers(&json!({"collectionKey":scope["collectionKey"],"includeSubcollections":scope["includeSubcollections"],"limit":100}))?;
                if cached["total"].as_u64().unwrap_or(0) > 300 {
                    return Err(
                        "当前范围超过 300 篇，请缩小范围后重新预览；没有截头生成计划。".into(),
                    );
                }
                let total = cached["total"].as_u64().unwrap_or(0) as usize;
                let mut cached_items = cached["items"].as_array().cloned().unwrap_or_default();
                while cached_items.len() < total {
                    let page=self.cached_papers(&json!({"collectionKey":scope["collectionKey"],"includeSubcollections":scope["includeSubcollections"],"limit":100,"offset":cached_items.len()}))?;
                    let items = page["items"].as_array().cloned().unwrap_or_default();
                    if page["total"] != cached["total"] || items.is_empty() {
                        return Err("分类范围在预览时变化，请重新查看资料。".into());
                    }
                    cached_items.extend(items);
                }
                cached["items"] = json!(cached_items);
                let ids = cached["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|paper| paper["id"].clone())
                    .collect::<Vec<_>>();
                scope_state =
                    json!({"cachedPaperIds":ids,"source":"cached-membership; not live-Zotero"});
                issues.push(json!({"code":"cached-membership","message":"分类或全库范围来自工作站缓存；Zotero 新增、移动或删除尚未同步的资料未计入。"}));
                for id in ids {
                    papers.push(json!({"paperId":id}));
                }
            }
            _ => return Err("分段分析范围无效，未扩大到全库。".into()),
        }
        if papers.len() > 300 {
            return Err("分段计划最多 300 篇，请缩小本次范围。".into());
        }
        let mut seen = HashSet::new();
        for mut paper in papers {
            let id = required_id(&paper, "paperId")?;
            if text(&paper, "attachmentKey").is_empty() {
                if let Some(choice) = request["attachmentChoices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|choice| choice["paperId"] == id)
                {
                    paper["attachmentKey"] = choice["attachmentKey"].clone();
                }
            }
            if !seen.insert((id.clone(), text(&paper, "attachmentKey").to_string())) {
                continue;
            }
            match self.analysis_paper(&paper, request, text(scope, "projectId")) {
                Ok((found, warnings)) => {
                    documents.extend(found);
                    issues.extend(warnings);
                }
                Err(message) => {
                    issues.push(json!({"code":"source-unavailable","paperId":id,"message":message}))
                }
            }
        }
        Ok(json!({"documents":documents,"issues":issues,"scopeState":scope_state}))
    }
}
