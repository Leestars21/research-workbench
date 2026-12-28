//! Read-only Zotero annotation imports and local edits in existing Workbench tables.
//! The Core adapter supplies trusted read results and fresh source checks before locking
//! SQLite. This module has no network, credential, file or production write transport.

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};

pub type AnnotationResult<T> = Result<T, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotationScope {
    pub paper_id: String,
    pub library_identity: String,
    pub attachment_key: String,
}

impl AnnotationScope {
    pub fn new(
        paper_id: &str,
        library_identity: &str,
        attachment_key: &str,
    ) -> AnnotationResult<Self> {
        if paper_id.trim().is_empty()
            || library_identity.trim().is_empty()
            || !valid_attachment_key(attachment_key)
        {
            return Err("批注同步需要明确文献、文献库与附件身份".into());
        }
        Ok(Self {
            paper_id: paper_id.into(),
            library_identity: library_identity.into(),
            attachment_key: attachment_key.into(),
        })
    }

    fn value(&self) -> Value {
        json!({"paperId":self.paper_id,"libraryIdentity":self.library_identity,"attachmentKey":self.attachment_key})
    }

    fn state_key(&self) -> String {
        format!("annotation-sync:{}", fingerprint(&self.value()))
    }

    fn matches(&self, annotation: &Value) -> bool {
        text(annotation, "paperId") == self.paper_id
            && text(annotation, "libraryIdentity") == self.library_identity
            && text(annotation, "attachmentKey") == self.attachment_key
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}
fn now() -> String {
    Utc::now().to_rfc3339()
}
fn db_error(label: &str, error: impl std::fmt::Display) -> String {
    format!("{label}：{error}")
}
fn fingerprint(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}
fn valid_key(value: &str) -> bool {
    value.len() == 8
        && value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}
fn valid_attachment_key(value: &str) -> bool {
    valid_key(value) || value == "local"
}
fn valid_sha(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
fn revision(annotation: &Value) -> u64 {
    annotation["revision"].as_u64().unwrap_or(0)
}
fn expected_revision(args: &Value, annotation: &Value) -> AnnotationResult<()> {
    let expected = args["expectedRevision"]
        .as_u64()
        .ok_or("批注修改需要 expectedRevision")?;
    if expected != revision(annotation) {
        return Err("批注已由其他窗口或同步更新，请重新读取；本地输入仍可保留".into());
    }
    Ok(())
}
fn required_id(args: &Value) -> AnnotationResult<&str> {
    let id = text(args, "annotationId");
    if id.is_empty() {
        Err("需要已保存的 annotationId".into())
    } else {
        Ok(id)
    }
}
fn bump(annotation: &mut Value) {
    annotation["revision"] = json!(revision(annotation) + 1);
    annotation["updatedAt"] = json!(now());
}

fn read_row(id: String, paper_id: String, data: String) -> AnnotationResult<Value> {
    let mut annotation: Value =
        serde_json::from_str(&data).map_err(|e| db_error("批注记录JSON", e))?;
    if !annotation.is_object()
        || text(&annotation, "id") != id
        || (!text(&annotation, "paperId").is_empty() && text(&annotation, "paperId") != paper_id)
        || (!annotation["revision"].is_null() && !annotation["revision"].is_u64())
    {
        return Err("批注记录的标识或修订不一致，原记录已保留".into());
    }
    annotation["paperId"] = json!(paper_id);
    Ok(annotation)
}

fn load(db: &Connection, id: &str) -> AnnotationResult<Value> {
    let row: Option<(String, String, String)> = db
        .query_row(
            "SELECT id,paper_id,data FROM annotations WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| db_error("读取批注", e))?;
    let (id, paper, data) = row.ok_or("批注不存在，未从调用参数创建临时批注")?;
    read_row(id, paper, data)
}

fn records(db: &Connection, paper_id: &str) -> AnnotationResult<Vec<Value>> {
    let mut statement = db
        .prepare("SELECT id,paper_id,data FROM annotations WHERE paper_id=?1 ORDER BY id")
        .map_err(|e| db_error("批注列表", e))?;
    let rows = statement
        .query_map([paper_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| db_error("批注列表", e))?;
    rows.map(|row| {
        let (id, paper, data) = row.map_err(|e| db_error("批注列表", e))?;
        read_row(id, paper, data)
    })
    .collect()
}

fn local_policy(annotation: &mut Value) -> AnnotationResult<()> {
    if annotation["sync"].is_null() {
        annotation["sync"] = json!({});
    }
    if !annotation["sync"].is_object() {
        return Err("批注同步状态格式错误，未覆盖原记录".into());
    }
    if !annotation["sync"]["queue"].is_null() {
        let queue = annotation["sync"]["queue"]
            .as_array()
            .ok_or("批注本地队列格式错误，原队列已保留")?;
        if queue.iter().any(|operation| {
            !operation.is_object()
                || text(operation, "id").is_empty()
                || text(operation, "blockedReason").is_empty()
        }) {
            return Err("批注本地队列项格式错误，原队列已保留".into());
        }
    }
    annotation["sync"]["writeEnabled"] = json!(false);
    annotation["sync"]["capabilityStatus"] = json!("capability-unverified");
    annotation["sync"]["networkAttempts"] = json!(0);
    Ok(())
}

fn store(db: &Connection, annotation: &mut Value) -> AnnotationResult<()> {
    if !annotation["sync"].is_null() && !annotation["sync"].is_object() {
        return Err("批注同步状态格式错误，未覆盖原记录".into());
    }
    local_policy(annotation)?;
    db.execute("INSERT INTO annotations(id,paper_id,data) VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET data=excluded.data",
        params![text(annotation,"id"), text(annotation,"paperId"), annotation.to_string()]).map_err(|e| db_error("保存本地批注", e))?;
    Ok(())
}

fn safe_view(mut annotation: Value) -> AnnotationResult<Value> {
    if annotation["revision"].is_null() {
        annotation["revision"] = json!(0);
    }
    if text(&annotation, "origin").is_empty() {
        annotation["origin"] = json!("legacy");
        annotation["anchorVerification"] = json!("legacy-unverified");
        annotation["pageLinkable"] = json!(false);
    }
    if matches!(text(&annotation, "origin"), "legacy" | "workbench")
        && !matches!(
            text(&annotation, "anchorVerification"),
            "user-selected" | "user-reanchored" | "pdf-anchor-verified"
        )
    {
        annotation["anchorVerification"] = json!("legacy-unverified");
        annotation["pageLinkable"] = json!(false);
    }
    local_policy(&mut annotation)?;
    Ok(annotation)
}

fn read_state(db: &Connection, scope: &AnnotationScope) -> AnnotationResult<Value> {
    let data: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [scope.state_key()],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| db_error("读取批注同步状态", e))?;
    let mut value = if let Some(data) = data {
        serde_json::from_str::<Value>(&data).map_err(|e| db_error("批注同步状态JSON", e))?
    } else {
        json!({"scope":scope.value(),"paused":false,"lastCompleteLibraryVersion":null,"lastObservedLibraryVersion":null})
    };
    if !value.is_object() || value["scope"] != scope.value() || !value["paused"].is_boolean() {
        return Err("批注同步状态与当前作用域不一致，未重置原状态".into());
    }
    value["writeEnabled"] = json!(false);
    value["capabilityStatus"] = json!("capability-unverified");
    value["networkAttempts"] = json!(0);
    Ok(value)
}

fn put_state(db: &Connection, scope: &AnnotationScope, value: &Value) -> AnnotationResult<()> {
    db.execute("INSERT INTO settings(key,value,updated_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
        params![scope.state_key(), value.to_string(), now()]).map_err(|e| db_error("保存批注同步状态", e))?;
    Ok(())
}

fn push(annotation: &mut Value, key: &str, value: Value) -> AnnotationResult<()> {
    if annotation[key].is_null() {
        annotation[key] = json!([]);
    }
    annotation[key]
        .as_array_mut()
        .ok_or("批注历史格式错误，未覆盖原历史")?
        .push(value);
    Ok(())
}

fn source_hash(snapshot: &Value) -> AnnotationResult<&str> {
    let sha = text(snapshot, "contentSha256");
    if !valid_sha(sha)
        || (!text(snapshot, "attachmentSha256").is_empty()
            && !sha.eq_ignore_ascii_case(text(snapshot, "attachmentSha256")))
    {
        return Err("批注来源快照缺少有效或一致的 PDF SHA-256".into());
    }
    Ok(sha)
}

fn scope_snapshot(scope: &AnnotationScope, snapshot: &Value) -> AnnotationResult<()> {
    if !snapshot.is_object()
        || text(snapshot, "paperId") != scope.paper_id
        || text(snapshot, "libraryIdentity") != scope.library_identity
        || text(snapshot, "attachmentKey") != scope.attachment_key
    {
        return Err("批注来源快照的文献库、文献或附件与当前作用域不一致".into());
    }
    Ok(())
}

fn same_current_snapshot(expected: &Value, fresh: &Value) -> AnnotationResult<()> {
    for field in [
        "workspaceId",
        "libraryIdentity",
        "libraryScope",
        "paperId",
        "itemKey",
        "attachmentKey",
    ] {
        if expected[field] != fresh[field] {
            return Err("批注选区与当前 PDF 的稳定来源身份不一致，未重新绑定".into());
        }
    }
    if text(expected, "workspaceId").is_empty()
        || text(expected, "libraryIdentity").is_empty()
        || text(expected, "libraryScope").is_empty()
        || text(expected, "paperId").is_empty()
        || (expected["libraryScope"] != "local" && !valid_key(text(expected, "itemKey")))
        || !valid_attachment_key(text(expected, "attachmentKey"))
        || expected["contentStatus"] != "current"
        || fresh["contentStatus"] != "current"
        || !source_hash(expected)?.eq_ignore_ascii_case(source_hash(fresh)?)
    {
        return Err("批注选区属于旧版或未核验的 PDF，请明确重新选择当前原文".into());
    }
    Ok(())
}

fn validate_owner(annotation: &Value, fresh: &Value) -> AnnotationResult<()> {
    if text(annotation, "paperId") != text(fresh, "paperId")
        || (!text(annotation, "attachmentKey").is_empty()
            && text(annotation, "attachmentKey") != text(fresh, "attachmentKey"))
        || (!text(annotation, "libraryIdentity").is_empty()
            && text(annotation, "libraryIdentity") != text(fresh, "libraryIdentity"))
    {
        return Err("批注所属文献库、文献或附件不同，未覆盖历史关联".into());
    }
    if matches!(
        text(annotation, "remoteState"),
        "deleted" | "missing-from-attachment"
    ) || annotation["attachmentStatus"] == "mapping-changed"
    {
        return Err("远端批注已离开本附件、已删除或父关联已变化，先保留历史并核对来源".into());
    }
    if annotation["origin"] == "zotero" && annotation["associationVerification"] != "verified" {
        return Err("远端批注的真实父附件尚未核验，未重新绑定坐标".into());
    }
    Ok(())
}

fn document(remote: &Value) -> Value {
    json!({"parentAttachmentKey":remote["parentAttachmentKey"],"type":remote["type"],"text":remote["text"],"comment":remote["comment"],
        "color":remote["color"],"position":remote["position"],"pageLabel":remote["pageLabel"],"sortIndex":remote["sortIndex"]})
}
fn local_document(annotation: &Value) -> Value {
    json!({"type":annotation["type"],"text":annotation["text"],"comment":annotation["comment"],"color":annotation["color"],"page":annotation["page"],
        "rects":annotation["rects"],"attachmentKey":annotation["attachmentKey"],"attachmentSha256":annotation["attachmentSha256"],
        "anchorSnapshot":annotation["anchorSnapshot"],"pdfPosition":annotation["pdfPosition"]})
}

fn remote_record(scope: &AnnotationScope, raw: &Value) -> AnnotationResult<Value> {
    if !raw.is_object() {
        return Err("远端批注记录必须是对象".into());
    }
    let data = if raw["data"].is_object() {
        &raw["data"]
    } else {
        raw
    };
    let key = text(raw, "key");
    if !valid_key(key) || (!text(data, "key").is_empty() && text(data, "key") != key) {
        return Err("远端批注 key 无效或不一致".into());
    }
    let version = raw["version"]
        .as_u64()
        .ok_or("远端批注缺少有效版本，未猜测当前版本")?;
    if !data["version"].is_null() && data["version"].as_u64() != Some(version) {
        return Err("远端批注对象的内外版本不一致".into());
    }
    for value in [text(raw, "libraryIdentity"), text(data, "libraryIdentity")] {
        if !value.is_empty() && value != scope.library_identity {
            return Err("远端批注来自另一文献库，未混合导入".into());
        }
    }
    if !text(raw, "attachmentKey").is_empty() && text(raw, "attachmentKey") != scope.attachment_key
    {
        return Err("远端读取结果对应另一附件，未混合导入".into());
    }
    let parents: Vec<&str> = [
        text(data, "parentItem"),
        text(raw, "parentAttachmentKey"),
        text(raw, "parentItem"),
    ]
    .into_iter()
    .filter(|value| !value.is_empty())
    .collect();
    if parents.iter().any(|value| *value != scope.attachment_key) {
        return Err("远端批注的真实父附件与读取作用域不一致".into());
    }
    let parent = parents.first().copied();
    let original_position = data
        .get("annotationPosition")
        .or_else(|| raw.get("position"))
        .cloned()
        .unwrap_or(Value::Null);
    let position = if let Some(encoded) = original_position.as_str() {
        serde_json::from_str::<Value>(encoded).unwrap_or(Value::Null)
    } else {
        original_position.clone()
    };
    let field = |original: &str, normalized: &str| {
        data.get(original)
            .or_else(|| raw.get(normalized))
            .cloned()
            .unwrap_or(Value::Null)
    };
    Ok(
        json!({"key":key,"version":version,"libraryIdentity":scope.library_identity,"parentAttachmentKey":parent,
        "observedAttachmentKey":scope.attachment_key,"type":field("annotationType","type"),"text":field("annotationText","text"),
        "comment":field("annotationComment","comment"),"color":field("annotationColor","color"),"position":position,"positionOriginal":original_position,
        "pageLabel":field("annotationPageLabel","pageLabel"),"sortIndex":field("annotationSortIndex","sortIndex"),
        "dateModified":data.get("dateModified").cloned().unwrap_or(Value::Null),"raw":raw}),
    )
}

fn conflict(
    annotation: &mut Value,
    kind: &str,
    base: Value,
    local: Value,
    remote: Value,
) -> AnnotationResult<bool> {
    let identity = fingerprint(&json!([text(annotation, "id"), kind, base, local, remote]));
    if annotation["conflicts"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item["id"] == identity))
    {
        return Ok(false);
    }
    push(
        annotation,
        "conflicts",
        json!({"id":identity,"kind":kind,"base":base,"local":local,"remote":remote,"createdAt":now(),"resolved":false}),
    )?;
    annotation["syncStatus"] = json!("conflict");
    Ok(true)
}
fn has_conflict(annotation: &Value) -> bool {
    annotation["conflicts"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item["resolved"] != true))
}
fn anchor_record(annotation: &Value) -> Value {
    json!({"attachmentKey":annotation["attachmentKey"],"attachmentSha256":annotation["attachmentSha256"],"anchorSnapshot":annotation["anchorSnapshot"],
        "anchorVerification":annotation["anchorVerification"],"page":annotation["page"],"rects":annotation["rects"],"pdfPosition":annotation["pdfPosition"],
        "remotePosition":annotation["remote"]["position"],"sourceSnapshot":annotation["sourceSnapshot"]})
}
fn invalidate_anchor(annotation: &mut Value, reason: &str) -> AnnotationResult<bool> {
    if matches!(
        text(annotation, "anchorVerification"),
        "user-reanchored" | "pdf-anchor-verified" | "user-selected"
    ) {
        push(
            annotation,
            "anchorHistory",
            json!({"reason":reason,"anchor":anchor_record(annotation),"savedAt":now()}),
        )?;
        annotation["anchorVerification"] = json!("pending");
        annotation["pageLinkable"] = json!(false);
        return Ok(true);
    }
    Ok(false)
}

fn observe_source(annotation: &mut Value, snapshot: Option<&Value>) -> AnnotationResult<bool> {
    let Some(snapshot) = snapshot else {
        return Ok(false);
    };
    let observation = json!({"workspaceId":snapshot["workspaceId"],"libraryIdentity":snapshot["libraryIdentity"],"paperId":snapshot["paperId"],
        "attachmentKey":snapshot["attachmentKey"],"contentSha256":snapshot["contentSha256"],"contentStatus":snapshot["contentStatus"]});
    let latest = &annotation["latestObservedSourceSnapshot"];
    let previous = json!({"workspaceId":latest["workspaceId"],"libraryIdentity":latest["libraryIdentity"],"paperId":latest["paperId"],
        "attachmentKey":latest["attachmentKey"],"contentSha256":latest["contentSha256"],"contentStatus":latest["contentStatus"]});
    if observation == previous {
        return Ok(false);
    }
    push(
        annotation,
        "sourceObservations",
        json!({"snapshot":snapshot,"meaning":"observed-at-import","observedAt":now()}),
    )?;
    annotation["latestObservedSourceSnapshot"] = snapshot.clone();
    let anchored_sha = text(annotation, "attachmentSha256");
    if !anchored_sha.is_empty()
        && !anchored_sha.eq_ignore_ascii_case(text(snapshot, "contentSha256"))
    {
        invalidate_anchor(annotation, "pdf-content-changed")?;
        annotation["attachmentStatus"] = json!("attachment-content-changed");
    } else if snapshot["contentStatus"] != "current" {
        invalidate_anchor(annotation, "source-unavailable")?;
        annotation["attachmentStatus"] = json!("source-unavailable");
    }
    Ok(true)
}

fn authoritative_deletion(
    scope: &AnnotationScope,
    listing: &Value,
    key: &str,
    version: Option<u64>,
) -> Option<Value> {
    let proof = &listing["deletionEvidence"][key];
    if proof["source"] != "zotero-local-api"
        || proof["libraryIdentity"] != scope.library_identity
        || proof["remoteKey"] != key
        || proof["verified"] != true
        || proof["libraryVersion"].as_u64() != version
        || version.is_none()
    {
        return None;
    }
    let verified = match text(proof, "proofType") {
        "authoritative-library-deleted" => proof["complete"] == true,
        "verified-item-not-found" => {
            proof["httpStatus"] == 404
                && proof["readAccessVerified"] == true
                && proof["serverIdentityVerified"] == true
        }
        _ => false,
    };
    verified.then(|| proof.clone())
}

/// Core must obtain listing/source itself; public request JSON is not a trusted read proof.
/// Missing completeness, library version or actual parent proof keeps deletion disabled.
pub fn import_annotations(
    db: &mut Connection,
    scope: &AnnotationScope,
    listing: &Value,
    observed_source: Option<&Value>,
) -> AnnotationResult<Value> {
    if text(listing, "attachmentKey") != scope.attachment_key
        || (!text(listing, "libraryIdentity").is_empty()
            && text(listing, "libraryIdentity") != scope.library_identity)
    {
        return Err("远端列表的文献库或附件与当前作用域不一致".into());
    }
    if let Some(snapshot) = observed_source {
        scope_snapshot(scope, snapshot)?;
    }
    let raw_items = listing["items"]
        .as_array()
        .ok_or("远端批注列表缺少 items")?;
    let mut seen = HashSet::new();
    let mut incoming = Vec::new();
    for raw in raw_items {
        let remote = remote_record(scope, raw)?;
        if !seen.insert(text(&remote, "key").to_string()) {
            return Err("远端批注列表含重复 key，未把它当完整读取".into());
        }
        incoming.push(remote);
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_error("批注导入锁", e))?;
    let mut state = read_state(&tx, scope)?;
    let library_version = listing["libraryVersion"].as_u64();
    let mut complete = listing["source"] == "zotero-local-api"
        && listing["complete"] == true
        && listing["truncated"] == false
        && listing["parentAssociationVerified"] == true
        && listing["libraryIdentity"] == scope.library_identity
        && library_version.is_some()
        && incoming.iter().all(|remote| {
            remote["parentAttachmentKey"] == scope.attachment_key
                && remote["version"].as_u64() <= library_version
        });
    let highest_stored = records(&tx, &scope.paper_id)?
        .iter()
        .filter(|item| scope.matches(item))
        .filter_map(|item| item["remoteVersion"].as_u64())
        .max()
        .unwrap_or(0);
    let observed_checkpoint = state["lastObservedLibraryVersion"]
        .as_u64()
        .unwrap_or(0)
        .max(highest_stored);
    if library_version.is_some_and(|version| version < observed_checkpoint) {
        complete = false;
    }
    let mut imported = 0;
    let mut updated = 0;
    let mut reused = 0;
    let mut stale = 0;
    let mut conflicts = 0;
    let read_evidence = json!({"source":listing["source"],"cacheStatus":if listing["source"] == "zotero-local-api"{"live"}else{"cached-or-unavailable"},
        "reportedComplete":listing["complete"],"truncated":listing["truncated"],"libraryVersion":library_version,"parentAssociationVerified":listing["parentAssociationVerified"]});
    for mut remote in incoming {
        let id = format!(
            "zotero-annotation-{}",
            &fingerprint(&json!([scope.library_identity, text(&remote, "key")]))[..24]
        );
        let existing: Option<String> = tx
            .query_row("SELECT data FROM annotations WHERE id=?1", [&id], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|e| db_error("导入批注映射", e))?;
        let mut annotation;
        if existing.is_none() {
            annotation = json!({"id":id,"paperId":scope.paper_id,"libraryIdentity":scope.library_identity,"attachmentKey":scope.attachment_key,
                "origin":"zotero","source":listing["source"],"remoteRead":read_evidence,"importRead":read_evidence,"remoteKey":remote["key"],"remoteVersion":remote["version"],
                "parentAttachmentKey":remote["parentAttachmentKey"],"associationVerification":if remote["parentAttachmentKey"].is_null(){"pending"}else{"verified"},
                "remote":remote,"remoteOriginal":remote,"remoteHistory":[],"remoteState":"present","presenceHistory":[],"revision":0,"createdAt":now(),
                "type":remote["type"],"text":remote["text"],"comment":remote["comment"],"color":remote["color"],
                "position":remote["position"],"pageLabel":remote["pageLabel"],"sortIndex":remote["sortIndex"],"page":null,"rects":[],
                "attachmentSha256":null,"anchorSnapshot":null,"anchorVerification":"pending","pageLinkable":false,"anchorHistory":[],
                "sourceSnapshot":observed_source,"sourceSnapshotMeaning":"observed-at-import","sourceObservations":[],
                "latestObservedSourceSnapshot":null,"pendingChanges":null,"conflicts":[],"syncStatus":"read-only-imported"});
            observe_source(&mut annotation, observed_source)?;
            store(&tx, &mut annotation)?;
            imported += 1;
            continue;
        }
        annotation = load(&tx, &id)?;
        if annotation["origin"] != "zotero"
            || annotation["remoteKey"] != remote["key"]
            || annotation["libraryIdentity"] != scope.library_identity
        {
            return Err("稳定批注ID与已有记录冲突，未覆盖已有记录".into());
        }
        let old_version = annotation["remoteVersion"]
            .as_u64()
            .ok_or("已有远端批注版本无效，未覆盖")?;
        let new_version = remote["version"].as_u64().unwrap();
        if new_version < old_version {
            stale += 1;
            complete = false;
            continue;
        }
        let previous_remote = annotation["remote"].clone();
        if !scope.matches(&annotation) {
            let local = local_document(&annotation);
            let changed = conflict(
                &mut annotation,
                "parent-association-changed",
                previous_remote.clone(),
                local,
                remote.clone(),
            )?;
            invalidate_anchor(&mut annotation, "parent-association-changed")?;
            annotation["attachmentStatus"] = json!("mapping-changed");
            complete = false;
            conflicts += 1;
            if changed {
                bump(&mut annotation);
                store(&tx, &mut annotation)?;
            }
            continue;
        }
        let association_upgrade = previous_remote["parentAttachmentKey"].is_null()
            && remote["parentAttachmentKey"] == scope.attachment_key;
        let mut comparable_previous = previous_remote.clone();
        if association_upgrade {
            comparable_previous["parentAttachmentKey"] = remote["parentAttachmentKey"].clone();
        }
        if new_version == old_version
            && remote["parentAttachmentKey"].is_null()
            && !previous_remote["parentAttachmentKey"].is_null()
        {
            remote["parentAttachmentKey"] = previous_remote["parentAttachmentKey"].clone();
        }
        let changed_document = document(&remote) != document(&comparable_previous);
        if new_version == old_version && changed_document {
            let local = local_document(&annotation);
            if conflict(
                &mut annotation,
                "same-version-different-content",
                previous_remote,
                local,
                remote,
            )? {
                bump(&mut annotation);
                store(&tx, &mut annotation)?;
            }
            complete = false;
            conflicts += 1;
            continue;
        }
        let mut changed = observe_source(&mut annotation, observed_source)?;
        if annotation["remoteRead"] != read_evidence {
            annotation["remoteRead"] = read_evidence.clone();
            annotation["source"] = listing["source"].clone();
            changed = true;
        }
        if new_version > old_version
            || annotation["remoteState"] != "present"
            || association_upgrade
        {
            push(
                &mut annotation,
                "remoteHistory",
                json!({"remote":previous_remote,"savedAt":now()}),
            )?;
            if annotation["remoteState"] != "present" {
                let previous_presence = json!({"state":annotation["remoteState"],"evidence":annotation["remotePresenceEvidence"],"savedAt":now()});
                push(&mut annotation, "presenceHistory", previous_presence)?;
            }
            if !annotation["pendingChanges"].is_null() && changed_document {
                let base = annotation["pendingChanges"]["base"].clone();
                let local = local_document(&annotation);
                conflict(
                    &mut annotation,
                    "remote-changed-with-local-pending",
                    base,
                    local,
                    remote.clone(),
                )?;
                conflicts += 1;
            } else if annotation["pendingChanges"].is_null() {
                for field in [
                    "type",
                    "text",
                    "comment",
                    "color",
                    "pageLabel",
                    "sortIndex",
                    "position",
                ] {
                    annotation[field] = remote[field].clone();
                }
                if remote["position"] != previous_remote["position"]
                    || remote["type"] != previous_remote["type"]
                    || remote["text"] != previous_remote["text"]
                    || remote["parentAttachmentKey"].is_null()
                {
                    invalidate_anchor(&mut annotation, "remote-anchor-changed")?;
                }
            }
            annotation["remote"] = remote.clone();
            annotation["remoteVersion"] = remote["version"].clone();
            annotation["parentAttachmentKey"] = remote["parentAttachmentKey"].clone();
            annotation["associationVerification"] =
                json!(if remote["parentAttachmentKey"].is_null() {
                    "pending"
                } else {
                    "verified"
                });
            if remote["parentAttachmentKey"].is_null() {
                invalidate_anchor(&mut annotation, "parent-association-unverified")?;
            }
            annotation["remoteState"] = json!("present");
            annotation["remotePresenceEvidence"] =
                json!({"proofType":"observed-child","read":read_evidence});
            changed = true;
        }
        if changed {
            bump(&mut annotation);
            store(&tx, &mut annotation)?;
            updated += 1;
        } else {
            reused += 1;
        }
    }
    let mut deleted = 0;
    let mut missing = 0;
    if complete {
        for mut annotation in records(&tx, &scope.paper_id)?
            .into_iter()
            .filter(|item| scope.matches(item) && item["origin"] == "zotero")
        {
            if seen.contains(text(&annotation, "remoteKey"))
                || annotation["remoteState"] == "deleted"
            {
                continue;
            }
            let deletion = authoritative_deletion(
                scope,
                listing,
                text(&annotation, "remoteKey"),
                library_version,
            );
            let next_state = if deletion.is_some() {
                "deleted"
            } else {
                "missing-from-attachment"
            };
            if annotation["remoteState"] == next_state {
                continue;
            }
            let previous_presence = json!({"state":annotation["remoteState"],"evidence":annotation["remotePresenceEvidence"],"savedAt":now()});
            push(&mut annotation, "presenceHistory", previous_presence)?;
            let local = local_document(&annotation);
            if !annotation["pendingChanges"].is_null() {
                let base = annotation["pendingChanges"]["base"].clone();
                conflict(
                    &mut annotation,
                    if deletion.is_some() {
                        "remote-deleted-with-local-pending"
                    } else {
                        "remote-missing-with-local-pending"
                    },
                    base,
                    local,
                    Value::Null,
                )?;
                conflicts += 1;
            }
            invalidate_anchor(&mut annotation, next_state)?;
            annotation["remoteState"] = json!(next_state);
            annotation["remoteMissingAt"] = json!(now());
            annotation["pageLinkable"] = json!(false);
            annotation["remotePresenceEvidence"]=deletion.unwrap_or_else(||json!({"proofType":"complete-attachment-list-absence",
                "libraryIdentity":scope.library_identity,"attachmentKey":scope.attachment_key,"libraryVersion":library_version,"globalDeletionVerified":false}));
            if next_state == "deleted" {
                annotation["remoteDeletedAt"] = json!(now());
                deleted += 1;
            } else {
                missing += 1;
            }
            bump(&mut annotation);
            store(&tx, &mut annotation)?;
        }
        state["lastCompleteLibraryVersion"] = json!(library_version);
    }
    if let Some(version) = library_version {
        state["lastObservedLibraryVersion"] = json!(observed_checkpoint.max(version));
    }
    state["lastRead"] = json!({"source":listing["source"],"complete":complete,"libraryVersion":library_version,"readAt":now(),
        "associationPending":raw_items.len()>0 && raw_items.iter().any(|raw|remote_record(scope,raw).is_ok_and(|remote|remote["parentAttachmentKey"].is_null()))});
    put_state(&tx, scope, &state)?;
    let result = status(&tx, &scope.paper_id, Some(scope))?;
    tx.commit().map_err(|e| db_error("提交批注导入", e))?;
    Ok(
        json!({"items":result["items"],"imported":imported,"updated":updated,"reused":reused,"ignoredStale":stale,"conflicts":conflicts,"remoteDeleted":deleted,"remoteMissing":missing,
        "completeness":{"complete":complete,"libraryVersion":library_version,"membershipRemovalApplied":complete,"deletionApplied":deleted>0},"state":state,
        "writeEnabled":false,"capabilityStatus":"capability-unverified","networkAttempts":0}),
    )
}

pub fn status(
    db: &Connection,
    paper_id: &str,
    scope: Option<&AnnotationScope>,
) -> AnnotationResult<Value> {
    if paper_id.is_empty() {
        return Err("批注状态需要文献ID".into());
    }
    if scope.is_some_and(|scope| scope.paper_id != paper_id) {
        return Err("批注状态文献与作用域不一致".into());
    }
    let mut items = Vec::new();
    let mut unassigned = Vec::new();
    let mut queue = Vec::new();
    for annotation in records(db, paper_id)? {
        let annotation = safe_view(annotation)?;
        if text(&annotation, "attachmentKey").is_empty()
            || text(&annotation, "libraryIdentity").is_empty()
        {
            unassigned.push(annotation);
            continue;
        }
        if scope.is_some_and(|scope| !scope.matches(&annotation)) {
            continue;
        }
        if let Some(operations) = annotation["sync"]["queue"].as_array() {
            for operation in operations {
                let mut operation = operation.clone();
                operation["writeEnabled"] = json!(false);
                operation["networkAttempts"] = json!(0);
                queue.push(operation);
            }
        }
        items.push(annotation);
    }
    let state = if let Some(scope) = scope {
        read_state(db, scope)?
    } else {
        json!({"paused":null,"scope":null})
    };
    let pending = items
        .iter()
        .filter(|item| !item["pendingChanges"].is_null())
        .count();
    let conflicts = items.iter().filter(|item| has_conflict(item)).count();
    let deleted = items
        .iter()
        .filter(|item| item["remoteState"] == "deleted")
        .count();
    let missing = items
        .iter()
        .filter(|item| item["remoteState"] == "missing-from-attachment")
        .count();
    Ok(
        json!({"items":items,"unassigned":unassigned,"queue":queue,"paused":state["paused"],"state":state,
        "counts":{"annotations":items.len(),"unassigned":unassigned.len(),"pending":pending,"conflicts":conflicts,"remoteDeleted":deleted,"remoteMissing":missing,"queued":queue.len()},
        "writeEnabled":false,"capabilityStatus":"capability-unverified","networkAttempts":0}),
    )
}

fn normalized_rects(value: &Value) -> AnnotationResult<()> {
    let rects = value.as_array().ok_or("重新锚定需要归一化选区矩形")?;
    if rects.is_empty() || rects.len() > 10_000 {
        return Err("选区矩形数量无效".into());
    }
    for rect in rects {
        let x = rect["x"].as_f64().ok_or("选区矩形缺少x")?;
        let y = rect["y"].as_f64().ok_or("选区矩形缺少y")?;
        let w = rect["w"].as_f64().ok_or("选区矩形缺少w")?;
        let h = rect["h"].as_f64().ok_or("选区矩形缺少h")?;
        if [x, y, w, h].iter().any(|value| !value.is_finite())
            || x < 0.0
            || y < 0.0
            || w <= 0.0
            || h <= 0.0
            || x + w > 1.0 + 1e-9
            || y + h > 1.0 + 1e-9
        {
            return Err("选区矩形超出当前页的归一化范围".into());
        }
    }
    Ok(())
}
fn native_position(value: &Value, page: u64) -> AnnotationResult<()> {
    if value["pageIndex"].as_u64() != Some(page - 1) {
        return Err("原生PDF坐标的页序号与物理页不一致".into());
    }
    let rects = value["rects"].as_array().ok_or("原生PDF位置缺少矩形")?;
    if rects.is_empty() || rects.len() > 10_000 {
        return Err("原生PDF矩形数量无效".into());
    }
    for rect in rects {
        let coords = rect.as_array().ok_or("原生PDF矩形必须是四个坐标")?;
        if coords.len() != 4 {
            return Err("原生PDF矩形必须是四个坐标".into());
        }
        let coords: Vec<f64> = coords
            .iter()
            .map(|coordinate| coordinate.as_f64().ok_or("原生PDF坐标不是数字"))
            .collect::<Result<_, _>>()?;
        if coords.iter().any(|value| !value.is_finite())
            || coords[0] >= coords[2]
            || coords[1] >= coords[3]
        {
            return Err("原生PDF坐标的矩形范围无效".into());
        }
    }
    Ok(())
}
fn pending_edit(annotation: &mut Value, before: Value, fields: &[&str]) -> AnnotationResult<()> {
    if annotation["pendingChanges"].is_null() {
        let base = if annotation["origin"] == "zotero" {
            annotation["remote"].clone()
        } else {
            before
        };
        annotation["pendingChanges"] = json!({"base":base,"baseRemoteVersion":annotation["remoteVersion"],"fields":[],"createdAt":now()});
    }
    let mut changed: BTreeSet<String> = annotation["pendingChanges"]["fields"]
        .as_array()
        .ok_or("本地批注修改记录格式错误")?
        .iter()
        .map(|field| {
            field
                .as_str()
                .map(str::to_string)
                .ok_or("本地批注修改字段格式错误")
        })
        .collect::<Result<_, _>>()?;
    changed.extend(fields.iter().map(|field| field.to_string()));
    annotation["pendingChanges"]["fields"] = json!(changed);
    annotation["pendingChanges"]["local"] = local_document(annotation);
    annotation["syncStatus"] = json!(if has_conflict(annotation) {
        "conflict"
    } else {
        "local-pending"
    });
    Ok(())
}

pub fn update(
    db: &mut Connection,
    args: &Value,
    fresh_source: Option<&Value>,
) -> AnnotationResult<Value> {
    let id = required_id(args)?;
    let patch = args["patch"].as_object().ok_or("批注更新需要明确patch")?;
    if patch.is_empty()
        || patch
            .keys()
            .any(|key| !matches!(key.as_str(), "comment" | "color"))
    {
        return Err("批注更新只允许comment与color；来源和锚点需明确重新选取".into());
    }
    for (key, value) in patch {
        let value = value.as_str().ok_or("批注comment/color必须是文本")?;
        if value.len() > 256 * 1024 {
            return Err("批注文本过长，原记录已保留".into());
        }
        if key == "color"
            && (value.len() != 7
                || !value.starts_with('#')
                || !value[1..].bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err("批注颜色需要#RRGGBB格式".into());
        }
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_error("本地批注更新锁", e))?;
    let mut annotation = load(&tx, id)?;
    expected_revision(args, &annotation)?;
    let bound = !text(&annotation, "attachmentKey").is_empty();
    if bound {
        let fresh = fresh_source.ok_or("已有附件批注需要当前来源核对")?;
        let expected = args
            .get("expectedSourceSnapshot")
            .ok_or("已有附件批注需要expectedSourceSnapshot")?;
        same_current_snapshot(expected, fresh)?;
        if text(&annotation, "paperId") != text(fresh, "paperId")
            || text(&annotation, "attachmentKey") != text(fresh, "attachmentKey")
            || (!text(&annotation, "libraryIdentity").is_empty()
                && text(&annotation, "libraryIdentity") != text(fresh, "libraryIdentity"))
        {
            return Err("批注更新来源身份不同，未修改原关联".into());
        }
        let saved_sha = if !text(&annotation, "attachmentSha256").is_empty() {
            text(&annotation, "attachmentSha256")
        } else {
            text(&annotation["sourceSnapshot"], "contentSha256")
        };
        if !saved_sha.is_empty() && !saved_sha.eq_ignore_ascii_case(source_hash(fresh)?) {
            return Err("PDF内容版本已变化，请先明确重新锚定；原批注未改绑".into());
        }
    } else if args.get("expectedSourceSnapshot").is_some() {
        return Err("未归属批注不能通过普通更新绑定来源，请使用重新锚定".into());
    }
    let before = local_document(&annotation);
    let changed: Vec<&str> = patch
        .iter()
        .filter(|(key, value)| annotation[key.as_str()] != **value)
        .map(|(key, _)| key.as_str())
        .collect();
    if !changed.is_empty() {
        for key in &changed {
            annotation[*key] = patch[*key].clone();
        }
        if text(&annotation, "origin").is_empty() {
            annotation["origin"] = json!("legacy");
            annotation["anchorVerification"] = json!("legacy-unverified");
            annotation["pageLinkable"] = json!(false);
        }
        pending_edit(&mut annotation, before, &changed)?;
        bump(&mut annotation);
        store(&tx, &mut annotation)?;
    }
    tx.commit().map_err(|e| db_error("提交本地批注更新", e))?;
    Ok(
        json!({"annotation":safe_view(annotation)?,"localSaved":true,"reused":changed.is_empty(),"writeEnabled":false,"capabilityStatus":"capability-unverified"}),
    )
}

pub fn reanchor(
    db: &mut Connection,
    args: &Value,
    fresh_source: &Value,
) -> AnnotationResult<Value> {
    let id = required_id(args)?;
    let selection = &args["selection"];
    if !selection.is_object() {
        return Err("重新锚定需要明确的当前PDF选区".into());
    }
    let snapshot = &selection["snapshot"];
    same_current_snapshot(snapshot, fresh_source)?;
    let sha = source_hash(snapshot)?;
    if !sha.eq_ignore_ascii_case(text(selection, "attachmentSha256")) {
        return Err("选区SHA与原选区快照不一致，未绑定当前PDF".into());
    }
    let page = selection["page"]
        .as_u64()
        .filter(|page| *page > 0)
        .ok_or("重新锚定需要从1开始的实际页码")?;
    normalized_rects(&selection["rects"])?;
    if !selection["pdfPosition"].is_null() {
        native_position(&selection["pdfPosition"], page)?;
    }
    if !selection["text"].is_null() && !selection["text"].is_string() {
        return Err("选区原文必须是文本".into());
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_error("批注重新锚定锁", e))?;
    let mut annotation = load(&tx, id)?;
    expected_revision(args, &annotation)?;
    validate_owner(&annotation, fresh_source)?;
    let before = local_document(&annotation);
    let old_anchor = anchor_record(&annotation);
    push(
        &mut annotation,
        "anchorHistory",
        json!({"reason":"explicit-user-reanchor","anchor":old_anchor,"savedAt":now()}),
    )?;
    if text(&annotation, "origin").is_empty() || annotation["origin"] == "legacy" {
        annotation["origin"] = json!("workbench");
    }
    annotation["libraryIdentity"] = fresh_source["libraryIdentity"].clone();
    annotation["attachmentKey"] = fresh_source["attachmentKey"].clone();
    annotation["attachmentSha256"] = json!(sha.to_lowercase());
    annotation["anchorSnapshot"] = snapshot.clone();
    annotation["anchorVerification"] = json!("user-reanchored");
    annotation["pageLinkable"] = json!(true);
    annotation["attachmentStatus"] = json!("current");
    annotation["page"] = json!(page);
    annotation["rects"] = selection["rects"].clone();
    annotation["pdfPosition"] = selection["pdfPosition"].clone();
    annotation["pdfPositionVerification"] = json!(if selection["pdfPosition"].is_null() {
        "pending"
    } else {
        "user-selection-provided"
    });
    if selection["text"].is_string() {
        annotation["text"] = selection["text"].clone();
    }
    if text(&annotation, "type").is_empty() {
        annotation["type"] = json!("highlight");
    }
    pending_edit(&mut annotation, before, &["anchor"])?;
    bump(&mut annotation);
    store(&tx, &mut annotation)?;
    tx.commit().map_err(|e| db_error("提交批注重新锚定", e))?;
    Ok(
        json!({"annotation":annotation,"localSaved":true,"writeEnabled":false,"capabilityStatus":"capability-unverified"}),
    )
}

fn preview_record(annotation: &Value, fresh_source: Option<&Value>) -> Value {
    let origin = text(annotation, "origin");
    let kind = if origin == "zotero" {
        "update"
    } else {
        "create"
    };
    let target = json!({"libraryIdentity":annotation["libraryIdentity"],"remoteKey":if origin=="zotero"{annotation["remoteKey"].clone()}else{Value::Null},
        "remoteVersion":if origin=="zotero"{annotation["remoteVersion"].clone()}else{Value::Null},"localRevision":revision(annotation),
        "parentAttachmentKey":annotation["attachmentKey"],"annotationId":annotation["id"]});
    let mut result = json!({"annotation":annotation,"operation":kind,"target":target,"payload":null,"status":"needs-anchor","writeEnabled":false,
        "capabilityStatus":"capability-unverified","networkAttempts":0});
    if has_conflict(annotation) {
        result["status"] = json!("conflict");
        return result;
    }
    if matches!(
        text(annotation, "remoteState"),
        "deleted" | "missing-from-attachment"
    ) || annotation["attachmentStatus"] == "mapping-changed"
    {
        result["status"] = json!("remote-unavailable");
        return result;
    }
    if origin == "zotero"
        && (!valid_key(text(annotation, "remoteKey"))
            || annotation["associationVerification"] != "verified"
            || annotation["parentAttachmentKey"] != annotation["attachmentKey"])
    {
        result["status"] = json!("association-pending");
        return result;
    }
    if !matches!(
        text(annotation, "anchorVerification"),
        "user-reanchored" | "pdf-anchor-verified" | "user-selected"
    ) || (origin == "zotero"
        && !matches!(
            text(annotation, "anchorVerification"),
            "user-reanchored" | "pdf-anchor-verified"
        ))
    {
        return result;
    }
    let Some(fresh) = fresh_source else {
        result["status"] = json!("source-unverified");
        return result;
    };
    if fresh["libraryScope"] == "local" || !valid_key(text(annotation, "attachmentKey")) {
        result["status"] = json!("local-only");
        return result;
    }
    if same_current_snapshot(&annotation["anchorSnapshot"], fresh).is_err()
        || validate_owner(annotation, fresh).is_err()
        || !text(annotation, "attachmentSha256").eq_ignore_ascii_case(text(fresh, "contentSha256"))
    {
        result["status"] = json!("source-changed");
        return result;
    }
    let Some(page) = annotation["page"].as_u64().filter(|page| *page > 0) else {
        return result;
    };
    if normalized_rects(&annotation["rects"]).is_err()
        || native_position(&annotation["pdfPosition"], page).is_err()
    {
        return result;
    }
    if !matches!(text(annotation, "type"), "highlight" | "underline") {
        result["status"] = json!("unsupported-annotation-type");
        return result;
    }
    result["payload"] = json!({"itemType":"annotation","parentItem":annotation["attachmentKey"],"annotationType":annotation["type"],
        "annotationText":annotation["text"],"annotationComment":annotation["comment"],"annotationColor":annotation["color"],
        "annotationPosition":annotation["pdfPosition"].to_string()});
    result["status"] = json!("capability-unverified");
    result
}

pub fn preview(
    db: &Connection,
    args: &Value,
    fresh_source: Option<&Value>,
) -> AnnotationResult<Value> {
    let annotation = load(db, required_id(args)?)?;
    expected_revision(args, &annotation)?;
    Ok(preview_record(&safe_view(annotation)?, fresh_source))
}

pub fn set_paused(
    db: &mut Connection,
    scope: &AnnotationScope,
    paused: bool,
) -> AnnotationResult<Value> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_error("批注暂停状态锁", e))?;
    let mut state = read_state(&tx, scope)?;
    state["paused"] = json!(paused);
    state["changedAt"] = json!(now());
    put_state(&tx, scope, &state)?;
    for mut annotation in records(&tx, &scope.paper_id)?
        .into_iter()
        .filter(|item| scope.matches(item))
    {
        local_policy(&mut annotation)?;
        if let Some(queue) = annotation["sync"]["queue"].as_array_mut() {
            for operation in queue
                .iter_mut()
                .filter(|operation| operation["status"] != "superseded-local")
            {
                operation["status"] = if paused {
                    json!("paused")
                } else {
                    operation["blockedReason"].clone()
                };
                operation["writeEnabled"] = json!(false);
                operation["networkAttempts"] = json!(0);
            }
            store(&tx, &mut annotation)?;
        }
    }
    let result = status(&tx, &scope.paper_id, Some(scope))?;
    tx.commit().map_err(|e| db_error("提交批注暂停状态", e))?;
    Ok(result)
}

/// Enqueues local intent only. Resume/run never authorize or issue a Zotero request.
pub fn run(
    db: &mut Connection,
    scope: &AnnotationScope,
    fresh_source: Option<&Value>,
) -> AnnotationResult<Value> {
    if let Some(snapshot) = fresh_source {
        scope_snapshot(scope, snapshot)?;
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| db_error("批注本地队列锁", e))?;
    let mut state = read_state(&tx, scope)?;
    let paused = state["paused"] == true;
    let mut queued = 0;
    let mut reused = 0;
    for mut annotation in records(&tx, &scope.paper_id)?
        .into_iter()
        .filter(|item| scope.matches(item) && !item["pendingChanges"].is_null())
    {
        let preview = preview_record(&annotation, fresh_source);
        let operation_id = format!(
            "annotation-operation-{}",
            &fingerprint(&json!([
                annotation["id"],
                revision(&annotation),
                preview["operation"]
            ]))[..24]
        );
        local_policy(&mut annotation)?;
        if annotation["sync"]["queue"].is_null() {
            annotation["sync"]["queue"] = json!([]);
        }
        let operation = json!({"id":operation_id,"annotationId":annotation["id"],"localRevision":revision(&annotation),"operation":preview["operation"],
            "target":preview["target"],"status":if paused{json!("paused")}else{preview["status"].clone()},"blockedReason":preview["status"],
            "createdAt":now(),"writeEnabled":false,"networkAttempts":0});
        let queue = annotation["sync"]["queue"]
            .as_array_mut()
            .ok_or("批注本地队列格式错误，原队列已保留")?;
        if let Some(existing) = queue
            .iter_mut()
            .find(|operation| operation["id"] == operation_id)
        {
            existing["blockedReason"] = preview["status"].clone();
            existing["status"] = if paused {
                json!("paused")
            } else {
                preview["status"].clone()
            };
            existing["writeEnabled"] = json!(false);
            existing["networkAttempts"] = json!(0);
            store(&tx, &mut annotation)?;
            reused += 1;
            continue;
        }
        for operation in queue
            .iter_mut()
            .filter(|operation| operation["status"] != "superseded-local")
        {
            operation["status"] = json!("superseded-local");
        }
        queue.push(operation);
        store(&tx, &mut annotation)?;
        queued += 1;
    }
    state["lastRun"] =
        json!({"queued":queued,"reused":reused,"at":now(),"localOnly":true,"networkAttempts":0});
    put_state(&tx, scope, &state)?;
    let result = status(&tx, &scope.paper_id, Some(scope))?;
    tx.commit().map_err(|e| db_error("提交本地批注队列", e))?;
    Ok(
        json!({"queued":queued,"reused":reused,"status":if paused{"paused"}else{"capability-unverified"},"state":result,
        "writeEnabled":false,"capabilityStatus":"capability-unverified","networkAttempts":0}),
    )
}
