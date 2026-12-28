//! Core owns all live reads and fresh PDF checks. Request JSON only expresses user intent.
//! Annotation queue operations have no production write or authorization transport.
use crate::{annotation_sync, err, id, now, text, Core, CoreResult};
use annotation_sync::AnnotationScope;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

#[cfg(test)]
#[path = "annotation_api_tests.rs"]
mod tests;

fn reject_trusted_input(args: &Value) -> CoreResult<()> {
    if args
        .get("groupId")
        .is_some_and(|value| !value.is_null() && value != "")
        || (!text(args, "libraryScope").is_empty()
            && !matches!(text(args, "libraryScope"), "personal" | "personal-users-0"))
        || args.get("libraryId").is_some_and(|value| {
            !value.is_null()
                && value != 0
                && value != 1
                && value != "0"
                && value != "1"
                && value != ""
        })
    {
        return Err("当前批注接口不支持群组库，未将群组请求替换为个人库结果".into());
    }
    for key in [
        "listing",
        "freshSource",
        "trustedSource",
        "observedSource",
        "deletionEvidence",
        "libraryIdentity",
    ] {
        if args.get(key).is_some() {
            return Err(format!(
                "批注接口：{key} 必须由 Core 自行核验，不能从请求注入"
            ));
        }
    }
    Ok(())
}
fn sha(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
fn same_selection(expected: &Value, fresh: &Value) -> CoreResult<()> {
    if expected["libraryIdentity"] != fresh["libraryIdentity"] {
        return Err("批注保存：选区文献库身份不匹配，未绑定到其他来源".into());
    }
    for field in [
        "workspaceId",
        "libraryScope",
        "paperId",
        "itemKey",
        "attachmentKey",
    ] {
        if expected[field] != fresh[field] {
            return Err(format!("批注选区来源身份 {field} 不一致，未重新绑定"));
        }
    }
    if text(expected, "workspaceId").is_empty()
        || text(expected, "libraryIdentity").is_empty()
        || text(expected, "libraryScope").is_empty()
        || expected["contentStatus"] != "current"
        || fresh["contentStatus"] != "current"
        || !sha(text(expected, "contentSha256"))
        || !text(expected, "contentSha256").eq_ignore_ascii_case(text(fresh, "contentSha256"))
    {
        return Err("批注选区所属 PDF 已变化或未核验，原选区保留".into());
    }
    Ok(())
}
fn normalized_rects(value: &Value) -> CoreResult<()> {
    let rects = value.as_array().ok_or("批注选区矩形必须是列表")?;
    if rects.len() > 10_000 {
        return Err("批注选区矩形数量过多".into());
    }
    for rect in rects {
        let values: Vec<f64> = ["x", "y", "w", "h"]
            .iter()
            .map(|key| rect[*key].as_f64().ok_or("批注选区矩形缺少归一化坐标"))
            .collect::<Result<_, _>>()?;
        if values.iter().any(|value| !value.is_finite())
            || values[0] < 0.0
            || values[1] < 0.0
            || values[2] <= 0.0
            || values[3] <= 0.0
            || values[0] + values[2] > 1.0 + 1e-9
            || values[1] + values[3] > 1.0 + 1e-9
        {
            return Err("批注选区矩形超出当前页的归一化范围".into());
        }
    }
    Ok(())
}
fn native_position(position: &Value, page: u64) -> CoreResult<()> {
    if position["pageIndex"].as_u64() != Some(page - 1) {
        return Err("批注原生PDF坐标页序号不一致".into());
    }
    let rects = position["rects"]
        .as_array()
        .ok_or("批注原生PDF位置缺少矩形")?;
    if rects.is_empty() || rects.len() > 10_000 {
        return Err("批注原生PDF矩形数量无效".into());
    }
    for rect in rects {
        let values = rect.as_array().ok_or("批注原生PDF矩形需要四个坐标")?;
        if values.len() != 4 {
            return Err("批注原生PDF矩形需要四个坐标".into());
        }
        let values: Vec<f64> = values
            .iter()
            .map(|value| value.as_f64().ok_or("批注原生PDF坐标不是数字"))
            .collect::<Result<_, _>>()?;
        if values.iter().any(|value| !value.is_finite())
            || values[0] >= values[2]
            || values[1] >= values[3]
        {
            return Err("批注原生PDF矩形范围无效".into());
        }
    }
    Ok(())
}

pub(crate) fn safe_list(mut listing: Value) -> Value {
    for field in ["items", "unassigned"] {
        for annotation in listing[field].as_array_mut().into_iter().flatten() {
            if !annotation.is_object() {
                continue;
            }
            if text(annotation, "origin").is_empty() {
                annotation["origin"] = json!("legacy");
            }
            if annotation["revision"].is_null() {
                annotation["revision"] = json!(0);
            }
            let snapshot = &annotation["anchorSnapshot"];
            let anchored = sha(text(annotation, "attachmentSha256"))
                && snapshot.is_object()
                && snapshot["paperId"] == annotation["paperId"]
                && snapshot["attachmentKey"] == annotation["attachmentKey"]
                && snapshot["libraryIdentity"] == annotation["libraryIdentity"]
                && text(snapshot, "contentSha256")
                    .eq_ignore_ascii_case(text(annotation, "attachmentSha256"));
            let remote = annotation["origin"] == "zotero";
            let verified = if remote {
                matches!(
                    text(annotation, "anchorVerification"),
                    "user-reanchored" | "pdf-anchor-verified"
                ) && annotation["associationVerification"] == "verified"
                    && !matches!(
                        text(annotation, "remoteState"),
                        "missing-from-attachment" | "deleted"
                    )
            } else {
                annotation["origin"] == "workbench"
                    && matches!(
                        text(annotation, "anchorVerification"),
                        "user-selected" | "user-reanchored" | "pdf-anchor-verified"
                    )
            };
            if !anchored || !verified {
                annotation["anchorVerification"] = json!(if remote {
                    "pending"
                } else {
                    "legacy-unverified"
                });
                annotation["pageLinkable"] = json!(false);
            }
        }
    }
    listing
}

impl Core {
    pub(crate) fn annotation_sync_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "annotations.sync.import" => self.annotation_import(args),
            "annotations.sync.status" => self.annotation_status(args),
            "annotations.sync.preview" => self.annotation_preview(args),
            "annotations.sync.pause" => self.annotation_pause(args, true),
            "annotations.sync.resume" => self.annotation_pause(args, false),
            "annotations.sync.run" => self.annotation_queue(args),
            "reader.annotation.update" => self.annotation_update_current(args),
            "reader.annotation.reanchor" => self.annotation_reanchor_current(args),
            _ => return None,
        })
    }

    fn annotation_api_record(&self, args: &Value) -> CoreResult<Value> {
        reject_trusted_input(args)?;
        let annotation_id = text(args, "annotationId");
        if annotation_id.is_empty() {
            return Err("批注接口需要已保存的 annotationId".into());
        }
        let row: Option<(String, String)> = self
            .db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .query_row(
                "SELECT paper_id,data FROM annotations WHERE id=?1",
                [annotation_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| err("批注接口读取", e))?;
        let (paper_id, data) = row.ok_or("批注不存在，未从请求生成替代记录")?;
        let annotation: Value = serde_json::from_str(&data).map_err(|e| err("批注接口JSON", e))?;
        if annotation["id"] != annotation_id || annotation["paperId"] != paper_id {
            return Err("批注接口记录身份不一致，原记录保留".into());
        }
        for field in ["paperId", "attachmentKey"] {
            if !text(args, field).is_empty() && args[field] != annotation[field] {
                return Err("批注接口的文献或附件与已保存记录不一致".into());
            }
        }
        Ok(annotation)
    }

    fn known_annotation_scope(&self, args: &Value) -> CoreResult<AnnotationScope> {
        reject_trusted_input(args)?;
        let paper = self.paper(text(args, "paperId"))?;
        let library = if text(&paper, "key").is_empty() {
            format!("local:{}", crate::workspace_id(&self.paths.root))
        } else {
            let bound = self
                .get_setting("zoteroLibraryBinding")?
                .unwrap_or(Value::Null);
            let recorded = text(&paper, "libraryIdentity");
            let known = text(&bound, "identity");
            if !recorded.is_empty() && !known.is_empty() && recorded != known {
                return Err("批注文献库身份与工作区绑定不同，未混合历史".into());
            }
            let identity = if !recorded.is_empty() {
                recorded
            } else {
                known
            };
            if identity.is_empty() || identity == "zotero:unknown-instance:user" {
                return Err("批注文献库身份尚未核验，请先读取当前文献".into());
            }
            identity.to_string()
        };
        AnnotationScope::new(text(&paper, "id"), &library, text(args, "attachmentKey"))
    }

    fn annotation_import(&self, args: &Value) -> CoreResult<Value> {
        reject_trusted_input(args)?;
        if args.get("snapshot").is_some() || args.get("sourceSnapshot").is_some() {
            return Err("批注导入来源快照由Core读取，不能从请求注入".into());
        }
        let paper_id = text(args, "paperId");
        let key = text(args, "attachmentKey");
        let checked =
            self.source_check(&json!({"paperId":paper_id,"attachmentKey":key,"forceHash":true}))?;
        if checked["associationStatus"] == "mapping-changed"
            || checked["snapshot"]["associationStatus"] == "mapping-changed"
        {
            return Err("批注导入：附件父关联已变化，原批注保留".into());
        }
        let scope =
            AnnotationScope::new(paper_id, text(&checked["snapshot"], "libraryIdentity"), key)?;
        let listing = self.zotero_annotations(&json!({"paperId":paper_id,"attachmentKey":key}))?;
        let observed = checked["snapshot"]
            .is_object()
            .then_some(&checked["snapshot"]);
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut result = annotation_sync::import_annotations(&mut db, &scope, &listing, observed)?;
        result["source"] = listing["source"].clone();
        result["warning"] = listing["warning"].clone();
        let current_hash_verified = checked["usable"] == true
            && checked["snapshot"]["contentStatus"] == "current"
            && sha(text(&checked["snapshot"], "contentSha256"));
        result["sourceCheck"] = json!({"usable":checked["usable"],"message":checked["message"],"currentHashVerified":current_hash_verified});
        result["observedSourceSnapshot"] = checked["snapshot"].clone();
        result["observedSourceSnapshotMeaning"] = json!(if current_hash_verified {
            "observed-at-pull"
        } else {
            "last-known-source-state"
        });
        result["parentAssociationVerified"] = listing["parentAssociationVerified"].clone();
        Ok(result)
    }

    fn annotation_status(&self, args: &Value) -> CoreResult<Value> {
        reject_trusted_input(args)?;
        let scope = if text(args, "attachmentKey").is_empty() {
            None
        } else {
            Some(self.known_annotation_scope(args)?)
        };
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        annotation_sync::status(&db, text(args, "paperId"), scope.as_ref())
    }

    fn annotation_pause(&self, args: &Value, paused: bool) -> CoreResult<Value> {
        let scope = self.known_annotation_scope(args)?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        annotation_sync::set_paused(&mut db, &scope, paused)
    }

    fn annotation_queue(&self, args: &Value) -> CoreResult<Value> {
        let scope = self.known_annotation_scope(args)?;
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        // Queueing is a local operation. It does not acquire live read/write capability.
        annotation_sync::run(&mut db, &scope, None)
    }

    fn annotation_fresh_source(
        &self,
        annotation: &Value,
        expected: &Value,
        allow_unassigned: bool,
    ) -> CoreResult<Value> {
        let owner = text(annotation, "attachmentKey");
        let key = if owner.is_empty() && allow_unassigned {
            text(expected, "attachmentKey")
        } else {
            owner
        };
        if key.is_empty()
            || text(expected, "paperId") != text(annotation, "paperId")
            || text(expected, "attachmentKey") != key
        {
            return Err("批注当前选区与已保存文献或附件不一致，未绑定其他来源".into());
        }
        if !text(annotation, "libraryIdentity").is_empty()
            && annotation["libraryIdentity"] != expected["libraryIdentity"]
        {
            return Err("批注选区文献库身份与已保存记录不同".into());
        }
        let expected_sha = text(expected, "contentSha256");
        if !sha(expected_sha) {
            return Err("批注选区需要原始PDF的完整SHA-256".into());
        }
        let checked=self.source_check(&json!({"paperId":text(annotation,"paperId"),"attachmentKey":key,"expectedSha256":expected_sha.to_lowercase(),"forceHash":true}))?;
        if checked["usable"] != true {
            return Err("批注当前PDF已变化或不可用，原选区和批注保留".into());
        }
        same_selection(expected, &checked["snapshot"])?;
        Ok(checked["snapshot"].clone())
    }

    fn annotation_update_current(&self, args: &Value) -> CoreResult<Value> {
        let annotation = self.annotation_api_record(args)?;
        let fresh = if text(&annotation, "attachmentKey").is_empty() {
            None
        } else {
            Some(self.annotation_fresh_source(
                &annotation,
                &args["expectedSourceSnapshot"],
                false,
            )?)
        };
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        annotation_sync::update(&mut db, args, fresh.as_ref())
    }

    fn annotation_reanchor_current(&self, args: &Value) -> CoreResult<Value> {
        let annotation = self.annotation_api_record(args)?;
        let expected = &args["selection"]["snapshot"];
        let fresh = self.annotation_fresh_source(&annotation, expected, true)?;
        if annotation["origin"] == "zotero" {
            let response = self.zotero_api_response(
                &format!("items/{}", text(&annotation, "remoteKey")),
                reqwest::Method::GET,
            )?;
            if response.status != 200
                || response.value["key"] != annotation["remoteKey"]
                || response.value["data"]["itemType"] != "annotation"
                || response.value["data"]["parentItem"] != annotation["attachmentKey"]
            {
                return Err("批注重新锚定：真实远端父关联未核验或已变化，未将404当删除".into());
            }
            let current = response.value["version"]
                .as_u64()
                .ok_or("批注重新锚定：远端修订未核验")?;
            let saved = annotation["remoteVersion"]
                .as_u64()
                .ok_or("批注重新锚定：已保存远端修订无效")?;
            if current < saved {
                return Err("批注重新锚定：远端修订早于已保存记录，未使用乱序响应".into());
            }
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        annotation_sync::reanchor(&mut db, args, &fresh)
    }

    fn annotation_preview(&self, args: &Value) -> CoreResult<Value> {
        let annotation = self.annotation_api_record(args)?;
        let expected = &annotation["anchorSnapshot"];
        let (fresh, warning) = if expected.is_object() {
            match self.annotation_fresh_source(&annotation, expected, false) {
                Ok(snapshot) => (Some(snapshot), Value::Null),
                Err(error) => (None, json!(error)),
            }
        } else {
            (None, Value::Null)
        };
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut result = annotation_sync::preview(&db, args, fresh.as_ref())?;
        result["sourceWarning"] = warning;
        Ok(result)
    }

    pub(crate) fn annotation_save_current(&self, args: &Value) -> CoreResult<Value> {
        reject_trusted_input(args)?;
        let paper_id = text(args, "paperId");
        let paper = self.paper(paper_id)?;
        let page = args["page"]
            .as_u64()
            .filter(|page| *page > 0)
            .ok_or("批注页码必须从1开始")?;
        let rects = args.get("rects").cloned().unwrap_or(json!([]));
        normalized_rects(&rects)?;
        if !args["pdfPosition"].is_null() {
            native_position(&args["pdfPosition"], page)?;
        }
        let color = if text(args, "color").is_empty() {
            "#ffd400"
        } else {
            text(args, "color")
        };
        if color.len() != 7
            || !color.starts_with('#')
            || !color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("批注颜色需要#RRGGBB格式".into());
        }
        let key = text(args, "attachmentKey");
        if !key.is_empty()
            && !(key == "local"
                || (key.len() == 8
                    && key
                        .bytes()
                        .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())))
        {
            return Err("批注保存需要有效附件身份".into());
        }
        let selection = &args["sourceSnapshot"];
        let expected = text(selection, "contentSha256");
        if !text(args, "expectedSha256").is_empty()
            && !expected.is_empty()
            && !text(args, "expectedSha256").eq_ignore_ascii_case(expected)
        {
            return Err("批注保存：选区快照与声明SHA不一致，未改绑当前文件".into());
        }
        let mut item = json!({"id":id("annotation"),"paperId":paper_id,"origin":"workbench","revision":1,"type":"highlight","page":page,
            "text":text(args,"text"),"comment":text(args,"comment"),"color":color,"rects":rects,"createdAt":now(),"updatedAt":now(),
            "source":"workbench-pdf-selection","verification":"user-selected","attachmentKey":if key.is_empty(){Value::Null}else{json!(key)},
            "attachmentSha256":null,"sourceSnapshot":null,"anchorSnapshot":null,"selectionSnapshot":selection,"anchorVerification":"legacy-unverified",
            "pageLinkable":false,"anchorHistory":[],"pdfPosition":args["pdfPosition"],"pendingChanges":null,
            "sync":{"writeEnabled":false,"capabilityStatus":"capability-unverified","networkAttempts":0}});
        if selection.is_object() && sha(expected) && !key.is_empty() {
            let owner = json!({"paperId":paper_id,"attachmentKey":key});
            let fresh = self.annotation_fresh_source(&owner, selection, false)?;
            item["libraryIdentity"] = fresh["libraryIdentity"].clone();
            item["attachmentSha256"] = json!(expected.to_lowercase());
            item["sourceSnapshot"] = selection.clone();
            item["anchorSnapshot"] = selection.clone();
            item["checkedSourceSnapshot"] = fresh;
            item["anchorVerification"] = json!("user-selected");
            item["pageLinkable"] = json!(true);
            item["sourceSnapshotMeaning"] = json!("user-selection");
            if item["anchorSnapshot"]["libraryScope"] != "local" {
                item["pendingChanges"] = json!({"base":null,"baseRemoteVersion":null,"fields":["create"],"createdAt":now(),
                "local":{"type":item["type"],"text":item["text"],"comment":item["comment"],"color":item["color"],"page":item["page"],
                    "rects":item["rects"],"attachmentKey":item["attachmentKey"],"attachmentSha256":item["attachmentSha256"],
                    "anchorSnapshot":item["anchorSnapshot"],"pdfPosition":item["pdfPosition"]}});
                item["syncStatus"] = json!("local-pending");
            } else {
                item["syncStatus"] = json!("local-only");
            }
        } else {
            let bound = self
                .get_setting("zoteroLibraryBinding")?
                .unwrap_or(Value::Null);
            item["libraryIdentity"] = if text(&paper, "key").is_empty() {
                json!(format!("local:{}", crate::workspace_id(&self.paths.root)))
            } else {
                bound["identity"].clone()
            };
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| err("批注保存事务", e))?;
        tx.execute(
            "INSERT INTO annotations(id,paper_id,data) VALUES(?1,?2,?3)",
            params![text(&item, "id"), paper_id, item.to_string()],
        )
        .map_err(|e| err("批注保存", e))?;
        tx.commit().map_err(|e| err("批注保存提交", e))?;
        Ok(item)
    }
}
