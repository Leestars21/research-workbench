//! Current attachment checks and immutable versions used by reading requests.
//! SQLite is authoritative; source files and Zotero remain read-only.

use crate::{err, hash, now, text, zotero, Core, CoreResult};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{fs, path::Path};

#[path = "source_sync.rs"]
mod sync;

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;

impl Core {
    pub(crate) fn source_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "sources.check" => self.source_check(args),
            "sources.status" => self.source_status(args),
            "sources.snapshot" => self.source_history(args),
            "zotero.capabilities" => self.zotero_capabilities(),
            "zotero.sync" => self.zotero_sync(args),
            "zotero.sync.status" => self.zotero_sync_status(),
            "zotero.sync.pause" => self.zotero_sync_pause(true),
            "zotero.sync.resume" => self.zotero_sync_pause(false),
            _ => return None,
        })
    }

    /// No file path is used as a library or attachment identity.
    pub(crate) fn source_library(&self, paper: &Value) -> CoreResult<String> {
        if text(paper, "key").is_empty() {
            return Ok(format!(
                "local:{}",
                crate::workspaces::workspace_id(&self.paths.root)
            ));
        }
        let bound = self.ensure_library_binding()?;
        let recorded = text(paper, "libraryIdentity");
        if !recorded.is_empty() && recorded != bound {
            return Err("来源库身份：文献属于此前绑定的 Zotero 库，不能在当前库中重新使用其附件。请回到原库或为新库打开独立工作区。".into());
        }
        Ok(bound)
    }

    /// Reuses bytes already read by the reader; never calls load_pdf or resolves another PDF.
    pub(crate) fn record_source_read(
        &self,
        paper_id: &str,
        key: &str,
        path: &Path,
        sha256: &str,
        facts: &Value,
    ) -> CoreResult<Value> {
        let paper = self.paper(paper_id)?;
        let paper_id = text(&paper, "id");
        let library = self.source_library(&paper)?;
        if key.is_empty() || !valid_sha256(sha256) {
            return Err("来源记录：需要具体附件 key 和有效的 PDF SHA-256".into());
        }
        let mut previous = self.attachment_state(paper_id, key)?;
        let previous_library = text(&previous, "libraryIdentity");
        if !previous_library.is_empty() && previous_library != library {
            return Err("来源记录：附件状态属于另一个 Zotero 库，未覆盖历史记录".into());
        }
        let attachment: Value = self
            .db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .query_row(
                "SELECT data FROM attachments WHERE key=?1 AND paper_id=?2",
                params![key, paper_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| err("来源附件", e))?
            .and_then(|data| serde_json::from_str(&data).ok())
            .unwrap_or(Value::Null);
        if !text(&attachment, "libraryIdentity").is_empty()
            && attachment["libraryIdentity"] != library
        {
            return Err("来源记录：附件列表属于另一个文献库，未将文件改绑".into());
        }
        let moved = previous["associationStatus"] == "mapping-changed"
            && attachment["parentKey"] != paper["key"];
        let source_status = if paper["zoteroStatus"] == "deleted" {
            "deleted"
        } else if moved {
            "unavailable"
        } else {
            "current"
        };
        let version_status = if moved {
            "mapping-changed"
        } else {
            source_status
        };
        let snapshot = json!({
            "workspaceId":crate::workspaces::workspace_id(&self.paths.root),
            "libraryIdentity":library,
            "libraryScope":if text(&paper,"key").is_empty(){"local"}else{"personal-users-0"},
            "paperId":paper_id,"itemKey":text(&paper,"key"),"attachmentKey":key,
            "path":path,"contentSha256":sha256,"attachmentSha256":sha256,
            "contentVersionId":hash(format!("{library}\n{key}\n{sha256}").as_bytes()),
            "attachmentVersion":attachment["version"],"contentStatus":source_status,
            "extractionMethod":"pdf","extractionVersion":"pdf-byte-sha256-1",
            "extractionFingerprint":sha256,"checkedAt":now(),
            "bytes":facts["bytes"],"fileModifiedAt":facts["fileModifiedAt"],
            "metadataSource":facts["metadataSource"],"metadataComplete":facts["metadataComplete"]
        });
        let old_sha = text(&previous, "sha256").to_string();
        if !old_sha.is_empty() && old_sha != sha256 {
            let parser = self.mineru_index_state(paper_id, key);
            let mut invalidated = previous["invalidatedMineruFingerprints"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let fingerprint = text(&parser, "fingerprint");
            if !fingerprint.is_empty() && !invalidated.iter().any(|v| v == fingerprint) {
                invalidated.push(json!(fingerprint));
            }
            previous["invalidatedMineruFingerprints"] = json!(invalidated);
            previous["contentChangedAt"] = json!(now());
            previous.as_object_mut().unwrap().remove("pageCount");
            previous.as_object_mut().unwrap().remove("pageCountSource");
        }
        previous["sha256"] = json!(sha256);
        previous["sourceStatus"] = json!(source_status);
        previous["libraryIdentity"] = json!(library);
        previous["sourceSnapshot"] = snapshot.clone();
        if !moved && previous["associationStatus"] == "mapping-changed" {
            for field in ["associationStatus", "movedToParentKey", "movedToPaperId"] {
                previous.as_object_mut().unwrap().remove(field);
            }
        }
        for field in ["bytes", "fileModifiedAt"] {
            if !facts[field].is_null() {
                previous[field] = facts[field].clone();
            }
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| err("来源版本事务", e))?;
        tx.execute("UPDATE source_versions SET status='replaced' WHERE library_identity=?1 AND paper_id=?2 AND attachment_key=?3 AND content_sha256<>?4 AND status IN ('current','unavailable','unverified')",params![library,paper_id,key,sha256]).map_err(|e|err("旧来源状态",e))?;
        // The original snapshot is immutable. A move changes the current locator only.
        tx.execute("INSERT INTO source_versions(library_identity,paper_id,attachment_key,content_sha256,status,data,checked_at) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(library_identity,paper_id,attachment_key,content_sha256) DO UPDATE SET status=excluded.status,checked_at=excluded.checked_at",params![library,paper_id,key,sha256,version_status,snapshot.to_string(),now()]).map_err(|e|err("来源版本保存",e))?;
        tx.execute("INSERT INTO attachment_state(paper_id,attachment_key,data,updated_at) VALUES(?1,?2,?3,?4) ON CONFLICT(paper_id,attachment_key) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",params![paper_id,key,previous.to_string(),now()]).map_err(|e|err("当前来源保存",e))?;
        tx.commit().map_err(|e| err("来源版本提交", e))?;
        Ok(snapshot)
    }

    pub(crate) fn source_check(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        let paper_id = text(&paper, "id");
        let key = text(args, "attachmentKey");
        if key.is_empty() {
            return Err("来源核验：请明确选择要使用的附件".into());
        }
        let expected = text(args, "expectedSha256");
        if !expected.is_empty() && !valid_sha256(expected) {
            return Err("来源核验：expectedSha256 格式无效".into());
        }
        self.source_library(&paper)?;
        let previous = self.attachment_state(paper_id, key)?;
        if paper["zoteroStatus"] == "deleted" {
            self.source_mark(paper_id, key, "deleted")?;
            return Ok(
                json!({"snapshot":self.source_status(args)?["snapshot"],"changed":true,"usable":false,"message":"文献已在完整 Zotero 核对中标记删除，历史阅读仍保留；新请求停止使用原附件。"}),
            );
        }
        let force = args["forceHash"] != false;
        let age = if args["refresh"] == false {
            std::time::Duration::from_secs(u32::MAX as u64)
        } else if force {
            std::time::Duration::ZERO
        } else {
            zotero::LISTING_REUSE
        };
        let choice = self.resolve_attachment_within(paper_id, key, age)?;
        if choice["status"] != "resolved" {
            let mut current = self.attachment_state(paper_id, key)?;
            if choice["status"] == "not-found"
                && choice["listingSource"] == "zotero-local-api"
                && choice["listingComplete"] == true
                && current["associationStatus"] != "mapping-changed"
                && current["sourceStatus"] != "deleted"
            {
                let (presence, parent) = self.zotero_attachment_presence(paper_id, key, None)?;
                if presence == "mapping-changed" {
                    let library = self.source_library(&paper)?;
                    let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
                    let tx = db
                        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                        .map_err(|e| err("附件父关联事务", e))?;
                    mark_source_moved_in(
                        &tx,
                        &library,
                        paper_id,
                        key,
                        parent.as_deref().unwrap_or(""),
                    )?;
                    tx.commit().map_err(|e| err("附件父关联提交", e))?;
                } else if presence == "present" {
                    self.source_mark(paper_id, key, "unverified")?;
                    return Ok(
                        json!({"snapshot":self.source_status(args)?["snapshot"],"changed":false,"usable":false,"message":"完整附件列表与单条目读取不一致，请重新同步后再发起请求；未将附件标记删除。"}),
                    );
                }
                current = self.attachment_state(paper_id, key)?;
            }
            if current["associationStatus"] == "mapping-changed"
                && current["sourceStatus"] != "deleted"
            {
                let mut snapshot = previous["sourceSnapshot"].clone();
                if !snapshot.is_object() {
                    snapshot = self.source_status(args)?["snapshot"].clone();
                }
                snapshot["contentStatus"] = json!("unavailable");
                snapshot["associationStatus"] = json!("mapping-changed");
                snapshot["movedToParentKey"] = current["movedToParentKey"].clone();
                snapshot["movedToPaperId"] = current["movedToPaperId"].clone();
                return Ok(
                    json!({"snapshot":snapshot,"changed":true,"usable":false,"associationStatus":"mapping-changed","movedToParentKey":current["movedToParentKey"],"message":"此附件已移到其他条目，PDF 内容版本保留，旧会话仍关联原文献。请明确选择当前父条目中的附件后再发起新请求。"}),
                );
            }
            // Only a complete live listing proves that a previously known key was removed.
            let status = if choice["status"] == "not-found"
                && choice["listingSource"] == "zotero-local-api"
                && choice["listingComplete"] == true
            {
                "deleted"
            } else {
                "unavailable"
            };
            self.source_mark(paper_id, key, status)?;
            let mut snapshot = previous["sourceSnapshot"].clone();
            if !snapshot.is_object() {
                snapshot = json!({"workspaceId":crate::workspaces::workspace_id(&self.paths.root),"libraryIdentity":self.source_library(&paper)?,"libraryScope":if text(&paper,"key").is_empty(){"local"}else{"personal-users-0"},"paperId":paper_id,"itemKey":paper["key"],"attachmentKey":key,"contentSha256":previous["sha256"]});
            }
            snapshot["contentStatus"] = json!(status);
            return Ok(
                json!({"snapshot":snapshot,"changed":status=="deleted","usable":false,"message":choice["message"]}),
            );
        }
        let attachment = &choice["attachment"];
        let path = Path::new(text(attachment, "path"));
        let before = match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() && metadata.len() <= 100 * 1024 * 1024 => metadata,
            _ => {
                self.source_mark(paper_id, key, "unavailable")?;
                return Ok(
                    json!({"snapshot":self.source_status(args)?["snapshot"],"changed":false,"usable":false,"message":"来源核验：PDF 当前不可读取或超过 100MB，未使用旧索引替代"}),
                );
            }
        };
        let mut facts = json!({});
        zotero::file_facts(path, &mut facts);
        let same_facts = previous["bytes"] == facts["bytes"]
            && previous["fileModifiedAt"] == facts["fileModifiedAt"];
        // A managed copy must match its bound digest even when file metadata is unchanged.
        let managed = key.starts_with("rwb-local-");
        let sha256 = if !managed
            && !force
            && same_facts
            && valid_sha256(text(&previous, "sha256"))
            && previous["sourceStatus"] == "current"
        {
            text(&previous, "sha256").to_string()
        } else {
            let bytes = match fs::read(path) {
                Ok(bytes) if bytes.starts_with(b"%PDF-") && bytes.len() <= 100 * 1024 * 1024 => {
                    bytes
                }
                _ => {
                    self.source_mark(paper_id, key, "unavailable")?;
                    return Ok(
                        json!({"snapshot":self.source_status(args)?["snapshot"],"changed":false,"usable":false,"message":"来源核验：文件不是可读取的 PDF，未继续使用旧全文"}),
                    );
                }
            };
            let after = fs::metadata(path).map_err(|e| err("来源读取后检查", e))?;
            if before.len() != after.len()
                || before.modified().ok() != after.modified().ok()
                || bytes.len() as u64 != after.len()
            {
                self.source_mark(paper_id, key, "unverified")?;
                return Ok(
                    json!({"snapshot":self.source_status(args)?["snapshot"],"changed":true,"usable":false,"message":"来源核验：读取期间文件发生变化，请重新打开附件再继续"}),
                );
            }
            hash(&bytes)
        };
        if managed && text(attachment, "sha256") != sha256 {
            self.source_mark(paper_id, key, "unavailable")?;
            return Err("受管附件内容已变化，旧版本不会重绑".into());
        }
        let old_sha = text(&previous, "sha256");
        let changed = (!old_sha.is_empty() && old_sha != sha256)
            || (!expected.is_empty() && expected != sha256);
        facts["metadataSource"] = choice["listingSource"].clone();
        facts["metadataComplete"] = choice["listingComplete"].clone();
        let mut snapshot = self.record_source_read(paper_id, key, path, &sha256, &facts)?;
        let usable = expected.is_empty() || expected == sha256;
        if !usable {
            snapshot["contentStatus"] = json!("replaced");
        }
        Ok(
            json!({"snapshot":snapshot,"changed":changed,"usable":usable,"previousSha256":if old_sha.is_empty(){Value::Null}else{json!(old_sha)},"message":if !usable { json!("来源核验：选区或历史请求对应旧 PDF，当前附件内容已替换。已保留旧来源，请重新选择当前原文。") } else if changed { json!("附件内容已变化，当前版本已核验；旧会话、批注和引用仍保留原版本。") } else { Value::Null }}),
        )
    }

    pub(crate) fn source_mark(&self, paper_id: &str, key: &str, status: &str) -> CoreResult<()> {
        let paper = self.paper(paper_id)?;
        let library = self.source_library(&paper)?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| err("来源状态事务", e))?;
        mark_source_in(&tx, &library, text(&paper, "id"), key, status)?;
        tx.commit().map_err(|e| err("来源状态提交", e))
    }

    pub(crate) fn evidence_source_snapshot(
        &self,
        paper_id: &str,
        key: &str,
        sha: &str,
        method: &str,
        revision: &str,
        fingerprint: &str,
        verified: bool,
    ) -> Value {
        let state = self.attachment_state(paper_id, key).unwrap_or(json!({}));
        let mut snapshot = state["sourceSnapshot"].clone();
        let library = text(&snapshot, "libraryIdentity").to_string();
        if !sha.is_empty() && text(&state, "sha256") != sha {
            let stored=self.db.lock().ok().and_then(|db|db.query_row("SELECT data FROM source_versions WHERE library_identity=?1 AND paper_id=?2 AND attachment_key=?3 AND content_sha256=?4",params![library,paper_id,key,sha],|r|r.get::<_,String>(0)).ok());
            if let Some(previous) =
                stored.and_then(|data| serde_json::from_str::<Value>(&data).ok())
            {
                snapshot = previous;
            }
        }
        if !snapshot.is_object() {
            let paper = self.paper(paper_id).unwrap_or(Value::Null);
            snapshot = json!({"workspaceId":crate::workspaces::workspace_id(&self.paths.root),"libraryIdentity":self.source_library(&paper).ok(),"libraryScope":if text(&paper,"key").is_empty(){"local"}else{"personal-users-0"},"paperId":paper_id,"itemKey":paper["key"],"attachmentKey":key,"checkedAt":now()});
        }
        snapshot["currentPdfSha256"] = state["sha256"].clone();
        snapshot["contentSha256"] = json!(sha);
        snapshot["attachmentSha256"] = json!(sha);
        snapshot["contentStatus"] = json!(if state["sourceStatus"] == "deleted" {
            "deleted"
        } else if !sha.is_empty() && text(&state, "sha256") != sha {
            "replaced"
        } else if !verified {
            "unverified"
        } else {
            "current"
        });
        snapshot["extractionMethod"] = json!(method);
        snapshot["extractionVersion"] = json!(revision);
        snapshot["extractionFingerprint"] = json!(fingerprint);
        snapshot
    }

    fn source_status(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        let library = self.source_library(&paper)?;
        let state = self.attachment_state(text(&paper, "id"), text(args, "attachmentKey"))?;
        let mut snapshot = state["sourceSnapshot"].clone();
        if !snapshot.is_object() {
            snapshot = json!({"workspaceId":crate::workspaces::workspace_id(&self.paths.root),"libraryIdentity":library,"libraryScope":if text(&paper,"key").is_empty(){"local"}else{"personal-users-0"},"paperId":paper["id"],"itemKey":paper["key"],"attachmentKey":args["attachmentKey"],"contentSha256":state["sha256"].as_str().unwrap_or(""),"contentStatus":"unverified","checkedAt":now()});
        }
        if snapshot.is_object() && !state["sourceStatus"].is_null() {
            snapshot["contentStatus"] = state["sourceStatus"].clone();
        }
        for field in ["associationStatus", "movedToParentKey", "movedToPaperId"] {
            if !state[field].is_null() {
                snapshot[field] = state[field].clone();
            }
        }
        Ok(
            json!({"snapshot":snapshot,"libraryIdentity":library,"usable":state["sourceStatus"]=="current","changed":false,"verification":"stored-state; use sources.check before a request"}),
        )
    }

    fn source_history(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        let library = if !text(args, "libraryIdentity").is_empty() {
            text(args, "libraryIdentity").to_string()
        } else {
            self.source_library(&paper)?
        };
        let sha = text(args, "contentSha256");
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut stmt = db.prepare("SELECT data,status,checked_at FROM source_versions WHERE library_identity=?1 AND paper_id=?2 AND attachment_key=?3 AND (?4='' OR content_sha256=?4) ORDER BY checked_at DESC").map_err(|e|err("来源历史",e))?;
        let rows = stmt
            .query_map(
                params![
                    library,
                    text(&paper, "id"),
                    text(args, "attachmentKey"),
                    sha
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .map_err(|e| err("来源历史", e))?;
        let mut items = Vec::new();
        for row in rows {
            let (data, status, checked_at) = row.map_err(|e| err("来源历史", e))?;
            items.push(json!({"snapshot":serde_json::from_str::<Value>(&data).map_err(|e|err("来源历史JSON",e))?,"status":status,"lastCheckedAt":checked_at}));
        }
        Ok(
            json!({"items":items,"snapshot":if !sha.is_empty(){items.first().map(|v|v["snapshot"].clone()).unwrap_or(Value::Null)}else{Value::Null},"libraryIdentity":library}),
        )
    }
}

pub(crate) fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn mark_source_in(
    db: &rusqlite::Connection,
    library: &str,
    paper_id: &str,
    key: &str,
    status: &str,
) -> CoreResult<()> {
    let stored: Option<String> = db
        .query_row(
            "SELECT data FROM attachment_state WHERE paper_id=?1 AND attachment_key=?2",
            params![paper_id, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| err("来源生命周期", e))?;
    {
        let mut state: Value = match stored {
            Some(stored) => {
                serde_json::from_str(&stored).map_err(|e| err("来源生命周期JSON", e))?
            }
            None => json!({}),
        };
        if !text(&state, "libraryIdentity").is_empty() && state["libraryIdentity"] != library {
            return Ok(());
        }
        state["sourceStatus"] = json!(if status == "mapping-changed" {
            "unavailable"
        } else {
            status
        });
        if status == "mapping-changed" {
            state["associationStatus"] = json!(status);
        }
        state["libraryIdentity"] = json!(library);
        state["sourceStatusAt"] = json!(now());
        db.execute("INSERT INTO attachment_state(paper_id,attachment_key,data,updated_at) VALUES(?1,?2,?3,?4) ON CONFLICT(paper_id,attachment_key) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",params![paper_id,key,state.to_string(),now()]).map_err(|e|err("来源生命周期保存",e))?;
    }
    db.execute("UPDATE source_versions SET status=?1,checked_at=?2 WHERE library_identity=?3 AND paper_id=?4 AND attachment_key=?5 AND (status IN ('current','unavailable','unverified') OR (?1='deleted' AND status='mapping-changed'))",params![status,now(),library,paper_id,key]).map_err(|e|err("来源版本状态",e))?;
    Ok(())
}

pub(crate) fn mark_source_moved_in(
    db: &rusqlite::Connection,
    library: &str,
    paper_id: &str,
    key: &str,
    target_parent: &str,
) -> CoreResult<()> {
    mark_source_in(db, library, paper_id, key, "mapping-changed")?;
    let stored: Option<String> = db
        .query_row(
            "SELECT data FROM attachment_state WHERE paper_id=?1 AND attachment_key=?2",
            params![paper_id, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| err("附件父关联状态", e))?;
    if let Some(stored) = stored {
        let mut state: Value =
            serde_json::from_str(&stored).map_err(|e| err("附件父关联状态JSON", e))?;
        if !text(&state, "libraryIdentity").is_empty() && state["libraryIdentity"] != library {
            return Ok(());
        }
        state["movedToParentKey"] = json!(target_parent);
        state["movedToPaperId"] = db
            .query_row(
                "SELECT id FROM papers WHERE zotero_key=?1",
                [target_parent],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| err("附件新父条目", e))?
            .map(Value::String)
            .unwrap_or(Value::Null);
        db.execute("UPDATE attachment_state SET data=?1,updated_at=?2 WHERE paper_id=?3 AND attachment_key=?4",params![state.to_string(),now(),paper_id,key]).map_err(|e|err("附件父关联保存",e))?;
    }
    Ok(())
}
