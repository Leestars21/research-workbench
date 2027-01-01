use crate::{err, hash, html_notes, limit, now, text, Core, CoreResult};
use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

/// Values that are expensive to derive (profile files) or only seen in responses.
#[derive(Default)]
pub(crate) struct Memo {
    data_dir: Option<(std::time::Instant, Option<PathBuf>)>,
    /// `Zotero-Server-ID` of the last Local API response. Zotero 10 stores this identifier
    /// in its database and sends it with every response; it names the instance.
    pub server_id: Option<String>,
    /// Server ID this workspace is bound to (outer `None` = not looked up yet).
    bound_server: Option<Option<String>>,
    /// Address and time of the last refused connection. Reading one paper asks Zotero
    /// several times, and each refusal takes about two seconds on Windows before the cache
    /// is used. While a refusal is remembered, the next requests fail at once for a moment
    /// and after that a short connection attempt decides whether Zotero is back.
    unreachable: Option<(std::time::Instant, String)>,
}
fn valid_server_id(value: &str) -> bool {
    (1..=64).contains(&value.len()) && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}
/// `Some(true)` same library, `Some(false)` a different one, `None` nothing comparable.
fn same_library(bound: &Value, current: &Value) -> Option<bool> {
    for field in ["serverId", "dataDirIdentity"] {
        let (b, c) = (text(bound, field), text(current, field));
        if !b.is_empty() && !c.is_empty() {
            return Some(b == c);
        }
    }
    None
}
fn library_mismatch(bound: &Value, current: &Value) -> String {
    format!("Zotero库身份：当前连接的 Zotero（{}）与此工作区已绑定的文献库（{}）不同。为避免附件、解析缓存和证据错配，已停止从它读取；此前的工作站缓存仍可查看。请切换回原 Zotero 实例、为另一个库新建独立工作区，或在设置的“文献库与 Zotero”中确认改绑。", text(current, "identity"), text(bound, "identity"))
}
pub(crate) fn is_library_mismatch(error: &str) -> bool {
    error.starts_with("Zotero库身份：") || error.starts_with("来源库身份：")
}
const MEMO_TTL: std::time::Duration = std::time::Duration::from_secs(60);
/// A listing this recent is reused inside one logical operation instead of asking Zotero again.
pub(crate) const LISTING_REUSE: std::time::Duration = std::time::Duration::from_secs(5);
/// How long after a refused connection further requests fail without any attempt. Kept
/// short: it only has to cover the remaining requests of the operation that was refused,
/// and a Zotero started meanwhile must be found by the next thing the user does.
const UNREACHABLE_REUSE: std::time::Duration = std::time::Duration::from_secs(2);
const UNREACHABLE: &str = "Zotero：本机连接失败，请确认已启动且启用Local API";

const PAGE_SIZE: usize = 100;
/// Upper bound for child items of one parent; reaching it is reported, never hidden.
const CHILD_CAP: usize = 2000;
/// Bound the personal-library annotation scan; an unfinished scan cannot prove absence.
const ANNOTATION_CAP: usize = 20_000;

pub(crate) struct ApiResponse {
    pub value: Value,
    pub status: u16,
    pub total: Option<usize>,
    pub version: Option<i64>,
    pub allow: Vec<String>,
}

pub(crate) struct ApiList {
    pub items: Vec<Value>,
    pub truncated: bool,
    pub version: Option<i64>,
    /// An exact, consistent Total-Results was observed for the completed list.
    pub complete: bool,
}

impl Core {
    pub(crate) fn zotero_base(&self) -> CoreResult<url::Url> {
        let configured = self
            .get_setting("zoteroUrl")?
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "http://127.0.0.1:23119".into());
        let parsed = url::Url::parse(&configured).map_err(|e| err("Zotero 地址", e))?;
        if !matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "::1"))
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err("Zotero：只允许无认证参数的本机回环地址".into());
        }
        Ok(parsed)
    }
    pub(crate) fn zotero_health(&self) -> Value {
        let base = match self.zotero_base() {
            Ok(b) => b,
            Err(e) => return json!({"status":"invalid-config","error":e}),
        };
        // Loopback requests never go through a system proxy: a proxy answering 502 for a
        // stopped Zotero would otherwise be reported as "Zotero is running but unavailable".
        let probe = self
            .local_http
            .get(base.join("connector/ping").unwrap_or(base.clone()))
            .timeout(std::time::Duration::from_secs(3))
            .send();
        match probe {
            Ok(response) => {
                let version = response
                    .headers()
                    .get("x-zotero-version")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let status = response.status().as_u16();
                let api = self
                    .local_http
                    .get(
                        base.join("api/users/0/items/top?limit=1")
                            .unwrap_or(base.clone()),
                    )
                    .timeout(std::time::Duration::from_secs(3))
                    .send();
                let api_status = api.as_ref().map(|r| r.status().as_u16()).ok();
                let header = |name: &str| {
                    api.as_ref()
                        .ok()
                        .and_then(|r| r.headers().get(name))
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string)
                };
                let api_version = header("zotero-api-version");
                let server_id = header("zotero-server-id").filter(|id| valid_server_id(id));
                if let Ok(mut memo) = self.zotero_memo.lock() {
                    memo.unreachable = None;
                    if let Some(id) = &server_id {
                        memo.server_id = Some(id.clone());
                    }
                }
                let schema_version = header("zotero-schema-version");
                let total_items = header("total-results").and_then(|s| s.parse::<u64>().ok());
                let mcp=self.local_http.post(base.join("llm-for-zotero/mcp").unwrap_or(base.clone())).timeout(std::time::Duration::from_secs(3)).header("Accept","application/json, text/event-stream").json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"research-workbench","version":"0.1.0"}}})).send();
                let mcp_status = mcp.as_ref().map(|r| r.status().as_u16()).ok();
                let major = version
                    .as_deref()
                    .and_then(|v| v.split('.').next())
                    .and_then(|v| v.parse::<u64>().ok());
                json!({"status":if status==200{"running"}else{"unavailable"},"httpStatus":status,"version":version,"majorVersion":major,"localApi":{"httpStatus":api_status,"available":api_status==Some(200),"apiVersion":api_version,"schemaVersion":schema_version,"serverId":server_id,"topLevelItems":total_items,"writeEnabled":false,"writeCapability":if major.is_some_and(|m|m>=10){"此版本提供本地写入授权流程；工作站未取得授权，保持只读"}else{"未进行写入探测"}},"mcp":{"httpStatus":mcp_status,"status":match mcp_status{Some(200)=>"available",Some(401)=>"authorization-required",_=>"unavailable"}},"dataDir":self.zotero_data_dir(),"library":self.zotero_library_identity(),"binding":self.library_binding_status(true),"mode":"read-only"})
            }
            Err(error) => {
                json!({"status":"offline","version":null,"reason":if error.is_timeout(){"timeout"}else if error.is_connect(){"connection-refused"}else{"request-failed"},"error":"无法连接本机Zotero。请启动Zotero并检查本地API权限；已有工作站缓存仍可访问。","mode":"read-only"})
            }
        }
    }
    pub(crate) fn bound_server_id(&self) -> Option<String> {
        if let Ok(memo) = self.zotero_memo.lock() {
            if let Some(known) = &memo.bound_server {
                return known.clone();
            }
        }
        let bound = self
            .get_setting("zoteroLibraryBinding")
            .ok()
            .flatten()
            .and_then(|b| b["serverId"].as_str().map(str::to_string))
            .filter(|id| valid_server_id(id));
        if let Ok(mut memo) = self.zotero_memo.lock() {
            memo.bound_server = Some(bound.clone());
        }
        bound
    }
    pub(crate) fn zotero_get(&self, path: &str) -> CoreResult<(Value, usize)> {
        let response = self.zotero_api_response(path, reqwest::Method::GET)?;
        require_success(response.status)?;
        Ok((response.value,response.total.unwrap_or(0)))
    }
    /// Read-only protocol responses retain server revisions and public capabilities.
    pub(crate) fn zotero_api_response(&self, path: &str, method: reqwest::Method) -> CoreResult<ApiResponse> {
        if method != reqwest::Method::GET && method != reqwest::Method::OPTIONS {
            return Err("Zotero能力探测仅允许 GET/OPTIONS，未尝试授权或写入".into());
        }
        let base = self.zotero_base()?;
        let endpoint = base.to_string();
        let refused = self.zotero_memo.lock().ok().and_then(|memo| memo.unreachable.clone()).filter(|(_, address)| *address == endpoint);
        if let Some((at, _)) = refused {
            // Just refused: fail at once. Later: a short connection attempt (instead of the
            // two seconds a refused HTTP request takes on Windows) tells whether Zotero has
            // been started since; only then is the real request sent.
            let recent = at.elapsed() < UNREACHABLE_REUSE;
            if recent || !port_accepts(&base) {
                if !recent {
                    if let Ok(mut memo) = self.zotero_memo.lock() {
                        memo.unreachable = Some((std::time::Instant::now(), endpoint));
                    }
                }
                return Err(UNREACHABLE.into());
            }
        }
        let url = base
            .join(&format!("api/users/0/{path}"))
            .map_err(|e| err("Zotero地址", e))?;
        // Naming the bound instance lets Zotero itself refuse (412) when another instance,
        // i.e. another library, answers on this port.
        let bound = self.bound_server_id();
        let mut request = self.local_http.request(method,url).header("Zotero-API-Version", "3");
        if let Some(id) = &bound {
            request = request.header("Zotero-Server-ID", id);
        }
        let response = match request.send() {
            Ok(response) => response,
            Err(error) => {
                if error.is_connect() {
                    if let Ok(mut memo) = self.zotero_memo.lock() {
                        memo.unreachable = Some((std::time::Instant::now(), endpoint));
                    }
                }
                return Err(UNREACHABLE.into());
            }
        };
        if let Ok(mut memo) = self.zotero_memo.lock() {
            memo.unreachable = None;
            if let Some(server_id) = response.headers().get("zotero-server-id").and_then(|v| v.to_str().ok()).filter(|id| valid_server_id(id)) {
                memo.server_id = Some(server_id.to_string());
            }
        }
        let status = response.status().as_u16();
        let server = response.headers().get("zotero-server-id").and_then(|v|v.to_str().ok()).filter(|id|valid_server_id(id));
        if (status == 412 && bound.is_some()) || server.zip(bound.as_deref()).is_some_and(|(current,bound)|current!=bound) {
            let stored = self.get_setting("zoteroLibraryBinding")?.unwrap_or(Value::Null);
            return Err(library_mismatch(&stored, &self.zotero_library_identity()));
        }
        let total = response
            .headers()
            .get("total-results")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse().ok());
        let version = response.headers().get("last-modified-version").and_then(|v|v.to_str().ok()).and_then(|s|s.parse::<i64>().ok()).filter(|v|*v>=0);
        let allow = response.headers().get("allow").and_then(|v|v.to_str().ok()).unwrap_or("").split(',').map(str::trim).filter(|s|!s.is_empty()).map(str::to_string).collect();
        let bytes = response.bytes().map_err(|e|err("Zotero响应读取",e))?;
        if bytes.len()>100*1024*1024 { return Err("Zotero响应超过100MB，未继续处理不完整数据".into()); }
        let value = if bytes.is_empty() {Value::Null} else {
            match serde_json::from_slice(&bytes) {
                Ok(value)=>value,
                Err(_) if !(200..300).contains(&status)=>Value::Null,
                Err(_) if path.contains("format=keys") || attachment_url_endpoint(path)=>json!(String::from_utf8_lossy(&bytes).trim()),
                Err(error)=>return Err(err("Zotero响应JSON",error)),
            }
        };
        Ok(ApiResponse { value,status,total,version,allow })
    }
    /// Reads every page of a list endpoint. Returns the items and whether the cap cut them short.
    /// Kept for existing internal adapters; new synchronization needs ApiList proof fields.
    #[allow(dead_code)]
    pub(crate) fn zotero_get_all(&self, path: &str, cap: usize) -> CoreResult<(Vec<Value>, bool)> {
        let response = self.zotero_get_list(path,cap,"")?;
        Ok((response.items,response.truncated))
    }
    pub(crate) fn zotero_get_list(&self, path: &str, cap: usize, request_id: &str) -> CoreResult<ApiList> {
        let mut items = Vec::new();
        let mut expected_total = None;
        let mut expected_version = None;
        let mut seen = std::collections::HashSet::new();
        let separator = if path.contains('?') { '&' } else { '?' };
        loop {
            if self.cancelled(request_id) { return Err("Zotero同步已取消；完整响应尚未提交，检查点保留".into()); }
            let response = self.zotero_api_response(&format!(
                "{path}{separator}limit={PAGE_SIZE}&start={}",
                items.len()
            ),reqwest::Method::GET)?;
            require_success(response.status)?;
            if !items.is_empty() && (expected_version!=response.version || expected_total!=response.total) {
                return Err("Zotero分页：读取期间库版本或结果总数发生变化，未将部分响应视为完整同步".into());
            }
            expected_total = response.total;
            expected_version = response.version;
            let list = response.value.as_array().ok_or("Zotero列表响应格式无效")?;
            let received = list.len();
            for item in list {
                let key=text(item,"key");
                if key.is_empty() || !seen.insert(key.to_string()) {
                    return Err("Zotero分页：响应缺少 key 或有重叠条目，未提交不完整列表".into());
                }
            }
            items.extend(list.iter().cloned());
            if expected_total.is_some_and(|total|items.len()>total) || (received<PAGE_SIZE && expected_total.is_some_and(|total|items.len()<total)) {
                return Err("Zotero分页：短页与 Total-Results 不一致，未删除任何缓存记录".into());
            }
            if received < PAGE_SIZE || expected_total==Some(items.len()) {
                return Ok(ApiList {complete:expected_total==Some(items.len()),items,truncated:false,version:expected_version});
            }
            if items.len() >= cap {
                return Ok(ApiList {items,truncated:true,version:expected_version,complete:false});
            }
        }
    }
    pub(crate) fn zotero_collections(&self) -> CoreResult<Value> {
        let response = match self.zotero_get_list("collections",10_000,"") {
            Ok(response)=>response,
            Err(error)=>{
                let mut cached=self.json_records("SELECT data FROM collections WHERE ?1=''","")?;
                cached["source"]=json!("cache");
                cached["warning"]=json!(error);
                cached["complete"]=json!(false);
                return Ok(cached);
            }
        };
        let identity = self.ensure_library_binding()?;
        let values = response.items.iter().map(|x|project_collection(x,&identity)).collect::<Vec<_>>();
        let cached_at = now();
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("分类缓存", e))?;
        cache_collections(&tx,&identity,&values,response.version,!response.truncated)?;
        tx.commit().map_err(|e| err("分类缓存", e))?;
        drop(db);
        let mut result=self.json_records("SELECT data FROM collections WHERE ?1=''","")?;
        result["source"]=json!("zotero-local-api");
        result["cachedAt"]=json!(cached_at);
        result["complete"]=json!(!response.truncated);
        result["truncated"]=json!(response.truncated);
        result["libraryVersion"]=json!(response.version);
        if response.truncated {result["warning"]=json!("分类列表达到读取上限，已保留尚未核对的旧缓存；不作为删除证据");}
        Ok(result)
    }
    pub(crate) fn zotero_search(&self, args: &Value) -> CoreResult<Value> {
        let scope = text(args, "libraryScope");
        if args.get("groupId").is_some_and(|v| !v.is_null() && v != "")
            || (!scope.is_empty() && !matches!(scope, "personal" | "personal-users-0"))
            || args["libraryId"].as_u64().is_some_and(|v| v > 1)
        {
            return Err("当前连接只支持个人Zotero库；群组库尚未完成缓存身份隔离，请切换个人库。未将群组查询替换为个人库结果。".into());
        }
        if args["includeSubcollections"] == true && !text(args, "collectionKey").is_empty() {
            return self.zotero_subcollection_search(args);
        }
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        let (sort_field, sort_direction) = crate::library_order::zotero_order(args)?;
        query
            .append_pair("limit", &limit(args).to_string())
            .append_pair("start", &args["offset"].as_u64().unwrap_or(0).to_string())
            .append_pair("sort", sort_field)
            .append_pair("direction", sort_direction);
        if !text(args, "query").is_empty() {
            query.append_pair("q", text(args, "query"));
        }
        let collection = text(args, "collectionKey");
        if !collection.is_empty() && !valid_key(collection) {
            return Err("Zotero分类key无效".into());
        }
        let path = if collection.is_empty() {
            format!("items/top?{}", query.finish())
        } else {
            format!("collections/{collection}/items/top?{}", query.finish())
        };
        let (page, total) = match self.zotero_get(&path) {
            Ok(v) => v,
            Err(e) => {
                let mut scoped_args = args.clone();
                scoped_args["zoteroOnly"] = json!(true);
                let mut cached = self.cached_papers(&scoped_args)?;
                cached["warning"] = json!(e);
                cached["libraryScope"] = json!("personal-users-0");
                return Ok(cached);
            }
        };
        let identity = self.ensure_library_binding()?;
        let list = page.as_array().ok_or("Zotero论文响应格式无效")?;
        let mut items = Vec::new();
        for x in list {
            if matches!(
                text(&x["data"], "itemType"),
                "attachment" | "note" | "annotation"
            ) {
                continue;
            }
            let mut paper = project_paper(x);
            paper["libraryIdentity"] = json!(identity);
            items.push(self.save_zotero_paper(paper)?);
        }
        Ok(
            json!({"items":items,"total":total,"source":"zotero-local-api","libraryScope":"personal-users-0","libraryIdentity":identity,"cachedAt":now(),"offset":args["offset"].as_u64().unwrap_or(0)}),
        )
    }
    fn save_zotero_paper(&self, paper: Value) -> CoreResult<Value> {
        let mut db=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?;
        let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e|err("Zotero题录事务",e))?;
        let saved=save_zotero_paper_in(&tx,paper)?;
        tx.commit().map_err(|e|err("Zotero题录提交",e))?;
        Ok(saved)
    }
    fn zotero_subcollection_search(&self, args: &Value) -> CoreResult<Value> {
        let collection = text(args, "collectionKey");
        if !valid_key(collection) {
            return Err("Zotero分类key无效".into());
        }
        let collections = self.zotero_collections()?;
        let values = collections["items"].as_array().ok_or("Zotero分类格式无效")?;
        let keys = descendant_collection_keys(values, collection);
        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut warnings = Vec::new();
        let mut truncated = false;
        for key in &keys {
            let mut offset = 0usize;
            loop {
                let mut request = args.clone();
                request["includeSubcollections"] = json!(false);
                request["collectionKey"] = json!(key);
                request["limit"] = json!(100);
                request["offset"] = json!(offset);
                let page = self.zotero_search(&request)?;
                if let Some(warning) = page.get("warning") {
                    warnings.push(json!({"collectionKey":key,"warning":warning}));
                }
                let page_items = page["items"].as_array().ok_or("分类论文格式无效")?;
                for paper in page_items {
                    if seen.insert(text(paper, "id").to_string()) {
                        items.push(paper.clone());
                    }
                }
                offset += page_items.len();
                let known_total = page["total"].as_u64().unwrap_or(0) as usize;
                if page_items.len() < 100 || (known_total > 0 && offset >= known_total) {
                    break;
                }
                if offset >= 5000 || items.len() >= 5000 {
                    truncated = true;
                    break;
                }
            }
            if truncated {
                break;
            }
        }
        if let Some(warning) = collections.get("warning") {
            warnings.push(json!({"module":"collections","warning":warning}));
        }
        crate::library_order::sort_papers(&mut items, args, "dateModified")?;
        let total = items.len();
        let requested_offset = args["offset"].as_u64().unwrap_or(0) as usize;
        let items = items.into_iter().skip(requested_offset).take(limit(args)).collect::<Vec<_>>();
        Ok(json!({"items":items,"total":total,"offset":requested_offset,"collectionKeys":keys,"includeSubcollections":true,"source":if warnings.is_empty(){"zotero-local-api"}else{"cache-or-partial"},"libraryScope":"personal-users-0","warnings":warnings,"partialCoverage":truncated || !warnings.is_empty(),"truncated":truncated,"cachedAt":now()}))
    }
    /// Re-reads one top-level item so the detail page does not depend on a list page being loaded.
    pub(crate) fn zotero_refresh_paper(&self, paper_id: &str) -> CoreResult<Value> {
        let stored = self.paper(paper_id)?;
        let key = text(&stored, "key");
        if key.is_empty() || !valid_key(key) {
            return Ok(stored);
        }
        self.verify_existing_paper_library(&stored)?;
        match self.zotero_get(&format!("items/{key}")) {
            Ok((item, _)) => {
                let identity = self.ensure_library_binding()?;
                if matches!(text(&item["data"], "itemType"), "attachment" | "note" | "annotation") {
                    return Ok(stored);
                }
                let mut paper = project_paper(&item);
                paper["libraryIdentity"] = json!(identity);
                self.save_zotero_paper(paper)
            }
            Err(warning) => {
                let mut cached = stored;
                cached["refreshWarning"] = json!(warning);
                Ok(cached)
            }
        }
    }
    /// The attachment listing of a paper, reusing the stored one when it is at most
    /// `max_age` old. Batch operations pass a longer window so that hundreds of papers do
    /// not each cost a round trip; file availability is always re-checked on disk.
    pub(crate) fn attachment_listing(&self, paper_id: &str, max_age: std::time::Duration) -> CoreResult<Value> {
        let paper = self.paper(paper_id)?;
        let id = text(&paper, "id");
        if text(&paper, "key").is_empty() {
            return self.zotero_attachments(id);
        }
        self.verify_existing_paper_library(&paper)?;
        let newest: Option<String> = self
            .db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .query_row("SELECT MAX(cached_at) FROM attachments WHERE paper_id=?1", [id], |r| r.get(0))
            .unwrap_or(None);
        let fresh = newest
            .as_deref()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .is_some_and(|at| {
                let age = chrono::Utc::now().signed_duration_since(at);
                age.num_milliseconds() >= 0 && age.to_std().is_ok_and(|age| age <= max_age)
            });
        if !fresh {
            return self.zotero_attachments(id);
        }
        let library = self.source_library(&paper)?;
        let cached = self.json_records("SELECT data FROM attachments WHERE paper_id=?1", id)?;
        let all = cached["items"].as_array().cloned().unwrap_or_default();
        validate_cached_children(&all, id, text(&paper, "key"), &library)?;
        // Older projections did not resolve external links. An unchanged Zotero item
        // version must not keep that negative result alive after upgrading.
        if all.iter().any(|item| matches!(text(item, "linkMode"), "linked_file" | "linked_url") && item["pathResolutionVersion"] != 1) {
            return self.zotero_attachments(id);
        }
        let listing=self.paper_state(id)?["attachmentListing"].clone();
        Ok(json!({"items":all.iter().filter(|v|text(v,"itemType")=="attachment").collect::<Vec<_>>(),"notes":all.iter().filter(|v|text(v,"itemType")=="note").collect::<Vec<_>>(),"annotations":[],"source":"zotero-local-api","reused":true,"cachedAt":newest,"complete":listing["complete"]!=false,"libraryVersion":listing["version"]}))
    }
    /// Lists every child of a Zotero item: attachments and notes, across all result pages.
    pub(crate) fn zotero_attachments(&self, paper_id: &str) -> CoreResult<Value> {
        let p = self.paper(paper_id)?;
        let paper_id = text(&p, "id");
        let key = text(&p, "key");
        if key.is_empty() {
            let path = text(&p, "pdfPath");
            let mut items = self.local_capture_attachments(paper_id)?;
            if !path.is_empty() {
                let file = PathBuf::from(path);
                let mut local = json!({"key":"local","paperId":paper_id,"itemType":"attachment","path":path,"contentType":"application/pdf","isPdf":true,"title":"本地PDF","filename":file.file_name().map(|n|n.to_string_lossy().into_owned()),"linkMode":"local-file","available":file.is_file(),"source":"local"});
                file_facts(&file, &mut local);
                items.push(local);
            }
            return Ok(json!({"items":items,"notes":[],"annotations":[],"source":"local","complete":true}));
        }
        if !valid_key(key) {
            return Err("Zotero条目key无效".into());
        }
        let identity_before = self.verify_existing_paper_library(&p)?;
        let response = match self.zotero_get_list(&format!("items/{key}/children"), CHILD_CAP, "") {
            Ok(v) => v,
            Err(e) => {
                if is_library_mismatch(&e) { return Err(e); }
                let identity = self.source_library(&p)?;
                let cached =
                    self.json_records("SELECT data FROM attachments WHERE paper_id=?1", paper_id)?;
                let all = cached["items"].as_array().cloned().unwrap_or_default();
                validate_cached_children(&all, paper_id, key, &identity)?;
                let at: Option<String> = self
                    .db
                    .lock()
                    .map_err(|_| "SQLite锁失效".to_string())?
                    .query_row("SELECT MAX(cached_at) FROM attachments WHERE paper_id=?1", [paper_id], |r| r.get(0))
                    .unwrap_or(None);
                // What Zotero said is as old as the cache, but the files are on this machine:
                // their presence, size and modification time are read again.
                let attachments = all
                    .iter()
                    .filter(|v| text(v, "itemType") == "attachment")
                    .map(|v| {
                        let mut item = v.clone();
                        let path = text(v, "path");
                        if !path.is_empty() {
                            let file = std::path::Path::new(path);
                            item["available"] = json!(file.is_file());
                            file_facts(file, &mut item);
                        }
                        item
                    })
                    .collect::<Vec<_>>();
                return Ok(
                    json!({"items":attachments,"notes":all.iter().filter(|v|text(v,"itemType")=="note").collect::<Vec<_>>(),"annotations":[],"source":"cache","cachedAt":at,"warning":e,"complete":false}),
                );
            }
        };
        let mut children=response.items;
        let truncated=response.truncated;
        if children.iter().any(|child| text(&child["data"], "parentItem") != key) {
            return Err("Zotero子条目来源：返回条目的父项与请求文献不一致或缺失，未读取文件或更新旧缓存。".into());
        }
        let identity = self.source_library(&self.paper(paper_id)?)?;
        if identity_before.is_some_and(|before| before != identity) {
            return Err("Zotero子条目来源：读取期间库身份发生变化，未更新旧缓存。".into());
        }
        let data_dir = self.zotero_data_dir();
        self.resolve_zotero_file_urls(&mut children)?;
        let mut items = Vec::new();
        let mut notes = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for child in &children {
            let child_key = text(child, "key");
            // A repeated key (overlapping pages while Zotero syncs) must not create a second copy.
            if !valid_key(child_key) || !seen.insert(child_key.to_string()) {
                continue;
            }
            let d = &child["data"];
            match text(d, "itemType") {
                "attachment" => {
                    if let Some(att) = project_child(child, paper_id, &identity, data_dir.as_deref()) {
                        items.push(att);
                    }
                }
                "note" => {
                    let html = d["note"].as_str().unwrap_or("");
                    let content = html_notes::note_from_html(html);
                    let tags = d["tags"].as_array().into_iter().flatten().filter_map(|t| t["tag"].as_str()).map(str::to_string).collect::<Vec<_>>();
                    let origin = note_origin(&tags, &content.title, &content.text, html);
                    notes.push(json!({"key":child_key,"paperId":paper_id,"parentKey":key,"itemType":"note","title":if content.title.is_empty(){"Zotero 笔记".to_string()}else{content.title.clone()},"markdown":content.markdown,"text":content.text,"images":content.images,"removedElements":content.dropped,"truncated":content.truncated,"htmlBytes":html.len(),"contentSha256":hash(html.as_bytes()),"tags":tags,"origin":origin,"version":child["version"],"dateAdded":d["dateAdded"],"dateModified":d["dateModified"],"libraryIdentity":identity,"readOnly":true,"source":"zotero-local-api"}));
                }
                _ => {}
            }
        }
        let values=items.iter().chain(notes.iter()).cloned().collect::<Vec<_>>();
        let missing=if truncated{Vec::new()}else{self.zotero_missing_attachment_states(paper_id,&values,response.version)?};
        let cached_at = now();
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("附件缓存", e))?;
        cache_children(&tx,&identity,paper_id,&values,response.version,!truncated)?;
        for (key,status,parent) in missing {
            if status=="mapping-changed" {crate::sources::mark_source_moved_in(&tx,&identity,paper_id,&key,parent.as_deref().unwrap_or(""))?;}
            else {crate::sources::mark_source_in(&tx,&identity,paper_id,&key,&status)?;}
        }
        tx.commit().map_err(|e| err("附件缓存", e))?;
        drop(db);
        let cached=self.json_records("SELECT data FROM attachments WHERE paper_id=?1",paper_id)?;
        let all=cached["items"].as_array().cloned().unwrap_or_default();
        validate_cached_children(&all, paper_id, key, &identity)?;
        Ok(json!({"items":all.iter().filter(|v|text(v,"itemType")=="attachment").collect::<Vec<_>>(),"notes":all.iter().filter(|v|text(v,"itemType")=="note").collect::<Vec<_>>(),"annotations":[],"source":"zotero-local-api","libraryIdentity":identity,"childCount":children.len(),"truncated":truncated,"complete":!truncated,"libraryVersion":response.version,"cachedAt":cached_at,"warning":if truncated{json!("子条目列表达到读取上限，未删除未核对的缓存")}else{Value::Null}}))
    }
    pub(crate) fn zotero_attachment_presence(&self, paper_id: &str, key: &str, observed_version: Option<i64>) -> CoreResult<(String,Option<String>)> {
        let response=self.zotero_api_response(&format!("items/{key}"),reqwest::Method::GET)?;
        if response.status==404 {return Ok(("deleted".into(),None));}
        require_success(response.status)?;
        if response.value["key"]!=key || text(&response.value["data"],"itemType")!="attachment" {return Err("Zotero附件核对：单条目响应不对应请求的附件，未作为删除证据".into());}
        if observed_version.zip(response.version).is_some_and(|(library,item)|item>library) {return Err("Zotero附件核对期间版本发生变化，请重新读取当前附件列表".into());}
        let cached:Option<String>=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.query_row("SELECT data FROM attachments WHERE key=?1",[key],|row|row.get(0)).optional().map_err(|e|err("附件关联修订",e))?;
        let known=cached.and_then(|data|serde_json::from_str::<Value>(&data).ok()).and_then(|data|data["version"].as_i64()).or_else(||self.attachment_state(paper_id,key).ok().and_then(|state|state["sourceSnapshot"]["attachmentVersion"].as_i64()));
        if known.zip(response.value["version"].as_i64()).is_some_and(|(known,current)|known>current) {return Err("Zotero附件核对：单条目修订早于已保存状态，未以旧响应更改父关联".into());}
        if response.value["data"]["deleted"]==true || response.value["data"]["deleted"]==1 {return Ok(("deleted".into(),None));}
        let parent=text(&response.value["data"],"parentItem");
        if parent!=text(&self.paper(paper_id)?,"key") {return Ok(("mapping-changed".into(),Some(parent.to_string())));}
        Ok(("present".into(),None))
    }

    fn verify_existing_paper_library(&self, paper: &Value) -> CoreResult<Option<String>> {
        if self.get_setting("zoteroLibraryBinding")?.is_some() || !text(paper, "libraryIdentity").is_empty() {
            return self.source_library(paper).map(Some);
        }
        // A first response can supply the server identity before legacy rows are stamped.
        Ok(None)
    }

    fn zotero_missing_attachment_states(&self, paper_id: &str, values: &[Value], version: Option<i64>) -> CoreResult<Vec<(String,String,Option<String>)>> {
        let cached=self.json_records("SELECT data FROM attachments WHERE paper_id=?1",paper_id)?;
        let mut missing=Vec::new();
        for old in cached["items"].as_array().into_iter().flatten() {
            let key=text(old,"key");
            if text(old,"itemType")!="attachment" || values.iter().any(|value|value["key"]==key) || version.zip(old["version"].as_i64()).is_some_and(|(incoming,old)|old>incoming) {continue;}
            let (status,parent)=self.zotero_attachment_presence(paper_id,key,version)?;
            if status=="present" {return Err("Zotero附件核对：完整子条目列表缺少仍属于此文献的附件，未移除旧缓存；请重新同步".into());}
            missing.push((key.to_string(),status,parent));
        }
        Ok(missing)
    }

    /// Read annotations through their typed library endpoint, then use the real parentItem.
    /// Zotero Local API may omit annotations from an attachment's children endpoint.
    pub(crate) fn zotero_annotations(&self, args: &Value) -> CoreResult<Value> {
        let key = text(args, "attachmentKey");
        if !valid_key(key) {
            return Err("Zotero附件key无效".into());
        }
        let paper_id = text(args, "paperId");
        let paper = if paper_id.is_empty() {
            Value::Null
        } else {
            self.paper(paper_id)?
        };
        let identity = if paper.is_null() {
            self.ensure_library_binding()?
        } else {
            self.source_library(&paper)?
        };
        let read_parent = || -> CoreResult<Option<ApiResponse>> {
            if paper.is_null() {
                return Ok(None);
            }
            let parent = self.zotero_api_response(&format!("items/{key}"), reqwest::Method::GET)?;
            require_success(parent.status)?;
            Ok(Some(parent))
        };
        let read = (|| -> CoreResult<_> {
            let parent_before = read_parent()?;
            let response = self.zotero_get_list("items?itemType=annotation", ANNOTATION_CAP, "")?;
            let parent_after = read_parent()?;
            // List headers describe the library revision; a single-item header can be 0.
            // Recheck the same list endpoint after verifying the attachment instead of
            // requiring unrelated item and list revision values to be equal.
            let latest = if response.complete && !response.truncated && !paper.is_null() {
                let latest = self.zotero_api_response(
                    "items?itemType=annotation&limit=1&start=0",
                    reqwest::Method::GET,
                )?;
                require_success(latest.status)?;
                Some(latest)
            } else {
                None
            };
            Ok((response, parent_before, parent_after, latest))
        })();
        let (response, parent_before, parent_after, latest) = match read {
            Ok(response) => response,
            Err(error) => {
                // A changed instance must not be presented as an offline view of the old one.
                if self.ensure_library_binding()? != identity {
                    return Err("批注文献库身份变化，未混合读取".into());
                }
                let cached =
                    self.json_records("SELECT data FROM annotations WHERE paper_id=?1", paper_id)?;
                let mut items = cached["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| {
                        item["origin"] == "zotero"
                            && item["libraryIdentity"] == identity
                            && item["attachmentKey"] == key
                    })
                    .map(|item| project_annotation(&item["remote"]["raw"], key, &identity, "cache"))
                    .collect::<Vec<_>>();
                items.sort_by(|a, b| text(a, "sortIndex").cmp(text(b, "sortIndex")));
                return Ok(
                    json!({"items":items,"attachmentKey":key,"libraryIdentity":identity,"source":if items.is_empty(){"unavailable"}else{"cache"},
                    "complete":false,"truncated":false,"libraryVersion":null,"parentAssociationVerified":false,"warning":error,
                    "writeEnabled":false,"capabilityStatus":"capability-unverified"}),
                );
            }
        };
        let identity_after = self.ensure_library_binding()?;
        if identity_after != identity {
            return Err("批注文献库身份在读取期间变化，未混合导入".into());
        }
        let mut parent_verified = false;
        let mut parent_stable = false;
        if let Some((before, after)) = parent_before.as_ref().zip(parent_after.as_ref()) {
            for parent in [before, after] {
                if parent.value["key"] != key
                    || parent.value["data"]["itemType"] != "attachment"
                    || parent.value["data"]["parentItem"] != paper["key"]
                {
                    return Err("批注父附件与文献的真实父关联不一致，未从请求key补造归属".into());
                }
            }
            parent_verified = true;
            parent_stable = before.value["version"].as_u64().is_some()
                && before.value["version"] == after.value["version"]
                && before.version.is_some()
                && before.version == after.version
                && before.value["data"] == after.value["data"]
                && before.value["library"] == after.value["library"];
        }
        let parent_library = parent_after.as_ref().map(|parent| &parent.value["library"]);
        let same_personal_library = |item: &Value| {
            let library = &item["library"];
            (library["type"].is_null() || library["type"] == "user")
                && parent_library.is_none_or(|parent| {
                    parent["id"].is_null()
                        || library["id"].is_null()
                        || parent["id"] == library["id"]
                })
        };
        if parent_after
            .as_ref()
            .is_some_and(|parent| !same_personal_library(&parent.value))
            || response
                .items
                .iter()
                .any(|item| !same_personal_library(item))
        {
            return Err("批注条目的真实文献库与个人库读取范围不一致，未混合导入".into());
        }
        let valid_annotation = |child: &Value| {
            child["data"]["itemType"] == "annotation"
                && valid_key(text(child, "key"))
                && valid_key(text(&child["data"], "parentItem"))
        };
        let list_stable = latest.as_ref().is_some_and(|latest| {
            latest.version == response.version
                && latest.total == Some(response.items.len())
                && latest.value.as_array().is_some_and(|items| {
                    items.len() == response.items.len().min(1)
                        && items.first() == response.items.first()
                        && items
                            .iter()
                            .all(|item| valid_annotation(item) && same_personal_library(item))
                })
        });
        let complete = response.complete
            && !response.truncated
            && response.version.is_some()
            && parent_verified
            && parent_stable
            && list_stable
            && response
                .items
                .iter()
                .all(|child| valid_annotation(child) && child["version"].as_u64().is_some());
        let mut items = response
            .items
            .iter()
            .filter(|child| valid_annotation(child) && child["data"]["parentItem"] == key)
            .map(|child| project_annotation(child, key, &identity, "zotero-local-api"))
            .collect::<Vec<_>>();
        items.sort_by(|a, b| text(a, "sortIndex").cmp(text(b, "sortIndex")));
        Ok(
            json!({"items":items,"attachmentKey":key,"libraryIdentity":identity,"truncated":response.truncated,"complete":complete,
            "libraryVersion":response.version,"parentAssociationVerified":parent_verified,"source":"zotero-local-api",
            "warning":if complete{Value::Null}else if response.truncated{json!("个人库批注列表达到读取上限，尚未核对全部批注；保留旧记录，不确认附件批注缺失")}else{json!("批注列表缺少完整计数、稳定父附件或库版本证明，保留尚未确认的旧记录")},
            "writeEnabled":false,"capabilityStatus":"capability-unverified",
            "notice":"Zotero 原批注只读显示；pageLabel 是 Zotero 记录的页标签，不等于物理页序号。"}),
        )
    }
    /// Resolves images embedded in a cached Zotero note to data URLs for display.
    pub(crate) fn zotero_note_images(&self, args: &Value) -> CoreResult<Value> {
        const MAX_IMAGE: u64 = 4 * 1024 * 1024;
        const MAX_TOTAL: usize = 16 * 1024 * 1024;
        let note_key = text(args, "noteKey");
        if !valid_key(note_key) {
            return Err("Zotero笔记key无效".into());
        }
        let (paper_id, stored): (String, String) = self
            .db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .query_row("SELECT paper_id,data FROM attachments WHERE key=?1", [note_key], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|_| "笔记图片：请先读取该文献的 Zotero 笔记".to_string())?;
        let note: Value = serde_json::from_str(&stored).map_err(|e| err("笔记缓存", e))?;
        let paper = self.paper(&paper_id)?;
        let library = self.source_library(&paper)?;
        validate_cached_children(std::slice::from_ref(&note), text(&paper, "id"), text(&paper, "key"), &library)?;
        let data_dir = self.zotero_data_dir();
        let mut images = serde_json::Map::new();
        let mut failures = Vec::new();
        let mut total = 0usize;
        for image in note["images"].as_array().into_iter().flatten() {
            let reference = text(image, "ref");
            match text(image, "kind") {
                "inline" => {
                    images.insert(reference.into(), image["dataUrl"].clone());
                }
                "attachment" => {
                    let key = text(image, "key");
                    let loaded = (|| -> CoreResult<String> {
                        if !valid_key(key) {
                            return Err("图片key无效".into());
                        }
                        let (item, _) = self.zotero_get(&format!("items/{key}"))?;
                        let d = &item["data"];
                        // Only images that Zotero itself attached to this note are readable here.
                        if text(d, "parentItem") != note_key || text(d, "itemType") != "attachment" {
                            return Err("图片不属于该笔记".into());
                        }
                        let content_type = text(d, "contentType");
                        if !matches!(content_type, "image/png" | "image/jpeg" | "image/gif" | "image/webp") {
                            return Err(format!("不支持的图片类型 {content_type}"));
                        }
                        let filename = text(d, "filename");
                        if filename.is_empty() || filename.contains(['/', '\\']) || filename.contains("..") {
                            return Err("图片文件名无效".into());
                        }
                        let file = data_dir.as_ref().ok_or("未找到Zotero数据目录")?.join("storage").join(key).join(filename);
                        let meta = fs::metadata(&file).map_err(|_| "图片文件尚未同步到本机".to_string())?;
                        if !meta.is_file() || meta.len() > MAX_IMAGE {
                            return Err("图片超过4MB，未内嵌显示".into());
                        }
                        let bytes = fs::read(&file).map_err(|e| err("笔记图片", e))?;
                        Ok(format!("data:{content_type};base64,{}", STANDARD.encode(bytes)))
                    })();
                    match loaded {
                        Ok(url) if total + url.len() <= MAX_TOTAL => {
                            total += url.len();
                            images.insert(reference.into(), json!(url));
                        }
                        Ok(_) => failures.push(json!({"ref":reference,"error":"笔记图片总量超过16MB，其余图片未加载"})),
                        Err(error) => failures.push(json!({"ref":reference,"error":error})),
                    }
                }
                _ => {}
            }
        }
        Ok(json!({"noteKey":note_key,"images":images,"failures":failures}))
    }
    pub(crate) fn zotero_forget(&self) {
        if let Ok(mut memo) = self.zotero_memo.lock() {
            memo.data_dir = None;
            memo.unreachable = None;
        }
    }
    /// Whether a refused connection is remembered, so that requests do not wait for another.
    #[cfg(test)]
    pub(crate) fn zotero_refusal_remembered(&self) -> bool {
        self.zotero_memo.lock().is_ok_and(|memo| memo.unreachable.is_some())
    }
    /// Makes a remembered refusal look older than the window in which requests fail at once.
    #[cfg(test)]
    pub(crate) fn zotero_age_refusal(&self) {
        if let Ok(mut memo) = self.zotero_memo.lock() {
            if let Some((at, _)) = &mut memo.unreachable {
                *at = at.checked_sub(UNREACHABLE_REUSE * 2).expect("the test machine has been running for a few seconds");
            }
        }
    }
    /// Zotero resolves linked files itself, including its base-directory preference.
    /// Fetch only the path, never the redirecting file/open endpoint.
    pub(crate) fn resolve_zotero_file_urls(&self, children: &mut [Value]) -> CoreResult<()> {
        for child in children {
            let key = text(child, "key");
            if !valid_key(key) || text(&child["data"], "itemType") != "attachment" || text(&child["data"], "linkMode") != "linked_file" {
                continue;
            }
            let response = match self.zotero_api_response(&format!("items/{key}/file/view/url"), reqwest::Method::GET) {
                Ok(response) => response,
                Err(error) if error == UNREACHABLE || error.starts_with("Zotero响应读取：") => {
                    child["_rwbFileUrlWarning"] = json!("链接附件位置暂时读取失败，请保持 Zotero 运行后在文献详情重试");
                    continue;
                },
                Err(error) => return Err(error),
            };
            if !(200..300).contains(&response.status) {
                // One missing file or unsupported path endpoint must not hide the
                // paper's other attachments and notes. Instance mismatches already
                // fail inside zotero_api_response before reaching this branch.
                child["_rwbFileUrlWarning"] = json!(format!("链接附件路径读取返回 HTTP {}，请在 Zotero 核对该文件位置", response.status));
                continue;
            }
            if let Some(value) = response.value.as_str() {
                child["_rwbLocalFileUrl"] = json!(value.trim());
            }
        }
        Ok(())
    }
    pub(crate) fn zotero_data_dir(&self) -> Option<PathBuf> {
        if let Ok(memo) = self.zotero_memo.lock() {
            if let Some((at, value)) = &memo.data_dir {
                if at.elapsed() < MEMO_TTL {
                    return value.clone();
                }
            }
        }
        let found = self.find_zotero_data_dir();
        if let Ok(mut memo) = self.zotero_memo.lock() {
            memo.data_dir = Some((std::time::Instant::now(), found.clone()));
        }
        found
    }
    fn find_zotero_data_dir(&self) -> Option<PathBuf> {
        if let Ok(Some(v)) = self.get_setting("zoteroDataDir") {
            if let Some(p) = v.as_str() {
                let path = PathBuf::from(p);
                if path.is_dir() {
                    return Some(path);
                }
            }
        }
        if !self.profile_discovery_enabled() {
            return None;
        }
        for prefs in profile_preferences() {
            if let Some(p) = preference_path(&prefs, "extensions.zotero.dataDir") {
                if p.is_dir() {
                    return Some(p);
                }
            }
        }
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .map(|p| p.join("Zotero"))
            .filter(|p| p.is_dir())
    }
    /// `zoteroProfileDiscovery=false` stops the workbench from reading Zotero profile path
    /// preferences; only explicitly configured directories are then used.
    pub(crate) fn profile_discovery_enabled(&self) -> bool {
        !matches!(self.get_setting("zoteroProfileDiscovery"), Ok(Some(Value::Bool(false))))
    }
    /// Identity of the connected personal library. Zotero's own server ID is authoritative;
    /// the data directory is the fallback for versions that do not send one. Attachment and
    /// cache keys are only unique inside one library, so cached mappings record this value
    /// and a workspace stays bound to a single library.
    pub(crate) fn zotero_library_identity(&self) -> Value {
        let base = self.zotero_base().map(|u| u.to_string()).unwrap_or_default();
        let server_id = self.zotero_memo.lock().ok().and_then(|memo| memo.server_id.clone());
        let dir = self.zotero_data_dir();
        let dir_identity = dir.as_ref().map(|dir| {
            let resolved = dir.canonicalize().unwrap_or(dir.clone());
            let normal = resolved.to_string_lossy().trim_start_matches("\\\\?\\").replace('\\', "/").to_lowercase();
            format!("zotero:dir-{}:user", &hash(normal.as_bytes())[..12])
        });
        let (identity, basis) = match (&server_id, &dir_identity) {
            (Some(id), _) => (format!("zotero:{id}:user"), "zotero-server-id"),
            (None, Some(identity)) => (identity.clone(), "zotero-data-directory"),
            (None, None) => ("zotero:unknown-instance:user".to_string(), "unknown"),
        };
        let mut out = json!({"identity":identity,"basis":basis,"serverId":server_id,"dataDirIdentity":dir_identity,"dataDir":dir,"libraryScope":"personal-users-0","endpoint":base});
        if basis == "unknown" {
            out["notice"] = json!("未能确定 Zotero 实例：没有收到 Server ID，也没有找到数据目录。请启动 Zotero，或在设置中指定数据目录。");
        }
        out
    }
    fn save_binding(&self, binding: &Value) -> CoreResult<()> {
        self.put_setting("zoteroLibraryBinding", binding)?;
        if let Ok(mut memo) = self.zotero_memo.lock() {
            memo.bound_server = None;
        }
        Ok(())
    }
    /// Binds the workspace to the first library it reads and refuses to mix a different one
    /// in. The identity stamped on stored rows never changes for the same library.
    pub(crate) fn ensure_library_binding(&self) -> CoreResult<String> {
        let current = self.zotero_library_identity();
        let Some(mut bound) = self.get_setting("zoteroLibraryBinding")? else {
            let mut binding = current.clone();
            binding["boundAt"] = json!(now());
            self.save_binding(&binding)?;
            return Ok(text(&current, "identity").to_string());
        };
        let verdict = same_library(&bound, &current);
        if verdict == Some(false) {
            return Err(library_mismatch(&bound, &current));
        }
        // Same library, or nothing comparable yet: complete the record.
        let mut changed = false;
        for field in ["serverId", "dataDirIdentity", "dataDir"] {
            let missing = text(&bound, field).is_empty();
            // A data directory that moved with its database is still the same library.
            let moved = verdict == Some(true) && field != "serverId" && !text(&bound, "serverId").is_empty();
            if (missing || moved) && !current[field].is_null() && bound[field] != current[field] {
                bound[field] = current[field].clone();
                changed = true;
            }
        }
        if text(&bound, "identity") == "zotero:unknown-instance:user" && current["basis"] != "unknown" {
            bound["identity"] = current["identity"].clone();
            bound["basis"] = current["basis"].clone();
            bound["identifiedAt"] = json!(now());
            changed = true;
        }
        if changed {
            self.save_binding(&bound)?;
        }
        Ok(text(&bound, "identity").to_string())
    }
    /// Asks the running Zotero which instance it is, without naming the bound one.
    fn zotero_probe(&self) -> bool {
        let Ok(base) = self.zotero_base() else { return false };
        let response = self
            .local_http
            .get(base.join("api/").unwrap_or(base))
            .timeout(std::time::Duration::from_secs(3))
            .send();
        match response {
            Ok(response) => {
                if let Ok(mut memo) = self.zotero_memo.lock() {
                    // An explicit probe answered: later reads must not keep failing fast.
                    memo.unreachable = None;
                    memo.server_id = response.headers().get("zotero-server-id").and_then(|v| v.to_str().ok()).filter(|id| valid_server_id(id)).map(str::to_string);
                }
                true
            }
            Err(_) => false,
        }
    }
    pub(crate) fn library_binding_status(&self, reachable: bool) -> Value {
        let current = self.zotero_library_identity();
        let bound = self.get_setting("zoteroLibraryBinding").ok().flatten();
        let status = match &bound {
            None => "unbound",
            Some(_) if !reachable => "bound-zotero-not-running",
            Some(b) => match same_library(b, &current) {
                Some(true) => "bound",
                Some(false) => "mismatch",
                None => "bound-unidentified",
            },
        };
        json!({"status":status,"bound":bound,"current":if reachable{current}else{Value::Null},"zoteroReachable":reachable})
    }
    pub(crate) fn library_binding(&self, args: &Value, rebind: bool) -> CoreResult<Value> {
        let reachable = self.zotero_probe();
        if rebind {
            if args["confirmed"] != true {
                return Err("改绑文献库需要明确确认 confirmed:true；已有附件映射与解析索引将需要重新核对。".into());
            }
            if !reachable {
                return Err("改绑文献库：请先启动要绑定的 Zotero，以便确认其实例身份。".into());
            }
            let current = self.zotero_library_identity();
            if current["basis"] == "unknown" {
                return Err("改绑文献库：无法确定当前 Zotero 的实例身份（没有 Server ID，也没有数据目录）。".into());
            }
            let previous = self.get_setting("zoteroLibraryBinding")?;
            let mut binding = current;
            binding["boundAt"] = json!(now());
            binding["previousIdentity"] = previous.as_ref().map(|p| p["identity"].clone()).unwrap_or(Value::Null);
            self.save_binding(&binding)?;
        }
        Ok(self.library_binding_status(reachable))
    }
}

/// Whether anything accepts connections at the loopback address, decided within a fraction
/// of a second. Opens and closes a TCP connection; nothing is sent.
pub(crate) fn require_success(status: u16) -> CoreResult<()> {
    if (200..300).contains(&status) {return Ok(());}
    Err(format!("Zotero Local API：HTTP {status}。当前版本或本地权限可能不支持此读取；没有修改Zotero。"))
}

pub(crate) fn project_collection(item: &Value, library: &str) -> Value {
    json!({"key":item["key"],"name":item["data"]["name"],"parentKey":if item["data"]["parentCollection"].is_string(){item["data"]["parentCollection"].clone()}else{Value::Null},"version":item["version"],"libraryIdentity":library,"source":"zotero-local-api"})
}

pub(crate) fn cached_paper_for_zotero(db: &rusqlite::Connection, paper: &Value) -> CoreResult<Option<(String,String,String,String)>> {
    let key=text(paper,"key");
    let doi=crate::normalized_doi(text(paper,"doi"));
    let norm=crate::normalized_title(text(paper,"title"));
    // Local-library records retain their own source identity even when DOI/title match.
    db.query_row("SELECT id,metadata,zotero_key,doi FROM papers WHERE NOT EXISTS(SELECT 1 FROM library_records lr WHERE lr.paper_id=papers.id) AND (zotero_key=?1 OR (zotero_key='' AND ((doi!='' AND doi=?2) OR (normalized_title=?3 AND (doi='' OR ?2='') AND id NOT LIKE 'local-pdf-%')))) ORDER BY CASE WHEN zotero_key=?1 THEN 0 ELSE 1 END LIMIT 1",params![key,doi,norm],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().map_err(|e|err("Zotero题录身份",e))
}

// Reading status belongs to the Workbench row, rather than the Zotero metadata snapshot.
fn project_zotero_reading_status(db: &rusqlite::Connection, mut paper: Value, paper_id: &str) -> CoreResult<Value> {
    let status: String = db.query_row("SELECT triage FROM papers WHERE id=?1", [paper_id], |row| row.get(0))
        .map_err(|e| err("Zotero阅读状态", e))?;
    paper["id"] = json!(paper_id);
    paper["status"] = json!(status);
    Ok(paper)
}

pub(crate) fn save_zotero_paper_in(db: &rusqlite::Connection, mut paper: Value) -> CoreResult<Value> {
    let key=text(&paper,"key").to_string();
    if !valid_key(&key) || text(&paper,"title").trim().is_empty() {return Err("Zotero题录缺少有效 key 或标题，未保存不完整响应".into());}
    let doi=crate::normalized_doi(text(&paper,"doi"));
    // Distinct Zotero keys remain distinct; a previously imported DOI may acquire its key.
    let existing=cached_paper_for_zotero(db,&paper)?;
    let mut paper_id=format!("zotero-{key}");
    if let Some((stored_id,stored,sql_key,sql_doi))=existing {
        let old:Value=serde_json::from_str(&stored).map_err(|e|err("Zotero旧题录",e))?;
        if !text(&old,"libraryIdentity").is_empty() && !text(&paper,"libraryIdentity").is_empty() && old["libraryIdentity"]!=paper["libraryIdentity"] {
            return Err("Zotero题录库身份不同，未覆盖旧文献；请使用独立工作区".into());
        }
        if old["version"].as_i64().zip(paper["version"].as_i64()).is_some_and(|(old,new)|old>new) {return project_zotero_reading_status(db, old, &stored_id);}
        crate::metadata::merge_metadata(&mut paper,&old,&sql_key,&sql_doi);
        paper_id=stored_id;
    }
    paper["id"]=json!(paper_id);
    paper["doi"]=json!(doi);
    paper["cachedAt"]=json!(now());
    paper["zoteroStatus"]=json!("current");
    db.execute("INSERT INTO papers(id,zotero_key,doi,title,normalized_title,metadata,triage,cached_at) VALUES(?1,?2,?3,?4,?5,?6,'Inbox',?7) ON CONFLICT(id) DO UPDATE SET zotero_key=excluded.zotero_key,doi=CASE WHEN excluded.doi='' THEN papers.doi ELSE excluded.doi END,title=excluded.title,normalized_title=excluded.normalized_title,metadata=excluded.metadata,cached_at=excluded.cached_at",params![paper_id,key,doi,text(&paper,"title"),crate::normalized_title(text(&paper,"title")),paper.to_string(),now()]).map_err(|e|err("Zotero题录保存",e))?;
    db.execute("INSERT INTO identifiers(kind,value,paper_id) VALUES('zotero',?1,?2) ON CONFLICT(kind,value) DO UPDATE SET paper_id=excluded.paper_id",params![key,paper_id]).map_err(|e|err("Zotero题录标识",e))?;
    if !doi.is_empty() { db.execute("INSERT INTO identifiers(kind,value,paper_id) VALUES('doi',?1,?2) ON CONFLICT(kind,value) DO NOTHING",params![doi,paper_id]).map_err(|e|err("Zotero DOI标识",e))?; }
    project_zotero_reading_status(db, paper, &paper_id)
}

fn attachment_url_endpoint(path: &str) -> bool {
    path.strip_prefix("items/").and_then(|rest| rest.strip_suffix("/file/view/url")).is_some_and(valid_key)
}

fn local_file_url(value: &str) -> Option<PathBuf> {
    let url = url::Url::parse(value).ok()?;
    if url.scheme() != "file" || url.host_str().is_some_and(|host| !host.eq_ignore_ascii_case("localhost")) || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    url.to_file_path().ok().filter(|path| path.is_absolute())
}

fn absolute_file_path(value: &str) -> Option<PathBuf> {
    if value.starts_with("file:") {
        return local_file_url(value);
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn zotero_attachment_path(child: &Value, data_dir: Option<&std::path::Path>) -> Option<PathBuf> {
    let data = &child["data"];
    let mode = text(data, "linkMode");
    if mode == "linked_file" {
        return local_file_url(text(child, "_rwbLocalFileUrl"))
            .or_else(|| absolute_file_path(text(data, "path")))
            .or_else(|| local_file_url(text(&child["links"]["enclosure"], "href")));
    }
    if mode == "linked_url" {
        return local_file_url(text(data, "url"));
    }
    if let Some(path) = local_file_url(text(&child["links"]["enclosure"], "href")) {
        return Some(path);
    }
    let filename = text(data, "filename");
    let mut components = std::path::Path::new(filename).components();
    // Imported attachments have one filename within their storage-key directory.
    if !matches!(components.next(), Some(std::path::Component::Normal(_))) || components.next().is_some() {
        return None;
    }
    data_dir.map(|root| root.join("storage").join(text(child, "key")).join(filename))
}

fn validate_cached_children(values: &[Value], paper_id: &str, parent_key: &str, library: &str) -> CoreResult<()> {
    for value in values {
        if value["libraryIdentity"] != library {
            return Err("附件缓存的库身份缺失或属于另一个库，未复用或覆盖历史来源。请在原库重新读取文献。".into());
        }
        let parent = value.get("parentKey").or_else(|| value.get("parentItem")).and_then(Value::as_str);
        if (!text(value, "paperId").is_empty() && value["paperId"] != paper_id) || parent != Some(parent_key) {
            return Err("Zotero子条目缓存：文献或父项身份不一致或缺失，未复用或改写旧记录。请在原库重新读取文献。".into());
        }
    }
    Ok(())
}

pub(crate) fn project_child(child: &Value, paper_id: &str, library: &str, data_dir: Option<&std::path::Path>) -> Option<Value> {
    let key=text(child,"key");
    if !valid_key(key) {return None;}
    let d=&child["data"];
    match text(d,"itemType") {
        "attachment"=>{
            let filename=text(d,"filename");
            let path=zotero_attachment_path(child,data_dir);
            let available=path.as_ref().is_some_and(|p|p.is_file());
            let is_pdf=text(d,"contentType")=="application/pdf" || filename.to_lowercase().ends_with(".pdf") || path.as_ref().and_then(|p|p.extension()).and_then(|ext|ext.to_str()).is_some_and(|ext|ext.eq_ignore_ascii_case("pdf"));
            let mut value=json!({"key":key,"paperId":paper_id,"parentKey":d["parentItem"],"itemType":"attachment","title":d["title"],"filename":d["filename"],"contentType":d["contentType"],"linkMode":d["linkMode"],"isPdf":is_pdf,"path":path,"available":available,"pathResolutionVersion":1,"version":child["version"],"zoteroMd5":d["md5"],"zoteroMtime":d["mtime"],"tags":d["tags"].as_array().into_iter().flatten().filter_map(|t|t["tag"].as_str()).collect::<Vec<_>>(),"dateAdded":d["dateAdded"],"dateModified":d["dateModified"],"libraryIdentity":library,"source":"zotero-local-api"});
            if let Some(warning) = child.get("_rwbFileUrlWarning") { value["pathWarning"] = warning.clone(); }
            if let Some(path)=path {file_facts(&path,&mut value);}
            Some(value)
        },
        "note"=>{
            let html=text(d,"note");
            let content=html_notes::note_from_html(html);
            let tags=d["tags"].as_array().into_iter().flatten().filter_map(|t|t["tag"].as_str()).map(str::to_string).collect::<Vec<_>>();
            let origin=note_origin(&tags,&content.title,&content.text,html);
            Some(json!({"key":key,"paperId":paper_id,"parentKey":d["parentItem"],"itemType":"note","title":if content.title.is_empty(){"Zotero 笔记".to_string()}else{content.title.clone()},"markdown":content.markdown,"text":content.text,"images":content.images,"removedElements":content.dropped,"truncated":content.truncated,"htmlBytes":html.len(),"contentSha256":hash(html.as_bytes()),"tags":tags,"origin":origin,"version":child["version"],"dateAdded":d["dateAdded"],"dateModified":d["dateModified"],"libraryIdentity":library,"readOnly":true,"source":"zotero-local-api"}))
        },
        _=>None,
    }
}

pub(crate) fn cache_children(db: &rusqlite::Connection, library: &str, paper_id: &str, values: &[Value], version: Option<i64>, complete: bool) -> CoreResult<()> {
    let mut stmt=db.prepare("SELECT key,data FROM attachments WHERE paper_id=?1").map_err(|e|err("旧附件读取",e))?;
    let old=stmt.query_map([paper_id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(|e|err("旧附件读取",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("旧附件读取",e))?;
    drop(stmt);
    for (key,data) in old {
        let old:Value=serde_json::from_str(&data).map_err(|e|err("旧附件JSON",e))?;
        if !text(&old,"libraryIdentity").is_empty() && old["libraryIdentity"]!=library {return Err("附件缓存属于另一个库，未覆盖历史来源".into());}
        if complete && !values.iter().any(|v|v["key"]==key) && !version.zip(old["version"].as_i64()).is_some_and(|(incoming,old)|old>incoming) {
            if text(&old,"itemType")=="attachment" {crate::sources::mark_source_in(db,library,paper_id,&key,"unavailable")?;}
            db.execute("DELETE FROM attachments WHERE key=?1 AND paper_id=?2",params![key,paper_id]).map_err(|e|err("附件删除核对",e))?;
        }
    }
    for value in values {
        let old:Option<(String,String)>=db.query_row("SELECT paper_id,data FROM attachments WHERE key=?1",[text(value,"key")],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|e|err("附件版本读取",e))?;
        if let Some((parent,data))=old {
            let old:Value=serde_json::from_str(&data).map_err(|e|err("附件旧版本JSON",e))?;
            if !text(&old,"libraryIdentity").is_empty() && old["libraryIdentity"]!=library {return Err("同名附件 key 来自另一库，未覆盖旧附件".into());}
            if old["version"].as_i64().zip(value["version"].as_i64()).is_some_and(|(old,new)|old>new) {continue;}
            if parent!=paper_id {crate::sources::mark_source_moved_in(db,library,&parent,text(value,"key"),text(value,"parentKey"))?;}
        }
        db.execute("INSERT INTO attachments(key,paper_id,data,cached_at) VALUES(?1,?2,?3,?4) ON CONFLICT(key) DO UPDATE SET paper_id=excluded.paper_id,data=excluded.data,cached_at=excluded.cached_at",params![text(value,"key"),paper_id,value.to_string(),now()]).map_err(|e|err("附件缓存保存",e))?;
    }
    let stored:Option<String>=db.query_row("SELECT data FROM paper_state WHERE paper_id=?1",[paper_id],|r|r.get(0)).optional().map_err(|e|err("附件列表状态",e))?;
    let mut state=stored.and_then(|v|serde_json::from_str::<Value>(&v).ok()).unwrap_or(json!({}));
    state["attachmentListing"]=json!({"complete":complete,"version":version,"libraryIdentity":library,"cachedAt":now()});
    db.execute("INSERT INTO paper_state(paper_id,data,updated_at) VALUES(?1,?2,?3) ON CONFLICT(paper_id) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",params![paper_id,state.to_string(),now()]).map_err(|e|err("附件列表状态保存",e))?;
    Ok(())
}

pub(crate) fn cache_collections(db: &rusqlite::Connection, library: &str, values: &[Value], version: Option<i64>, complete: bool) -> CoreResult<()> {
    let mut stmt=db.prepare("SELECT key,data FROM collections").map_err(|e|err("旧分类读取",e))?;
    let old=stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(|e|err("旧分类读取",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("旧分类读取",e))?;
    drop(stmt);
    for (key,data) in old {
        let old:Value=serde_json::from_str(&data).map_err(|e|err("旧分类JSON",e))?;
        if !text(&old,"libraryIdentity").is_empty() && old["libraryIdentity"]!=library {return Err("分类缓存属于另一个库，未覆盖历史库内容".into());}
        if complete && !values.iter().any(|v|v["key"]==key) && !version.zip(old["version"].as_i64()).is_some_and(|(incoming,old)|old>incoming) {
            db.execute("DELETE FROM collections WHERE key=?1",[key]).map_err(|e|err("分类删除核对",e))?;
        }
    }
    for value in values {
        let old:Option<String>=db.query_row("SELECT data FROM collections WHERE key=?1",[text(value,"key")],|r|r.get(0)).optional().map_err(|e|err("分类版本读取",e))?;
        if old.and_then(|s|serde_json::from_str::<Value>(&s).ok()).and_then(|v|v["version"].as_i64()).zip(value["version"].as_i64()).is_some_and(|(old,new)|old>new) {continue;}
        db.execute("INSERT INTO collections(key,data,cached_at) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET data=excluded.data,cached_at=excluded.cached_at",params![text(value,"key"),value.to_string(),now()]).map_err(|e|err("分类缓存保存",e))?;
    }
    Ok(())
}

pub(crate) fn port_accepts(base: &url::Url) -> bool {
    base.socket_addrs(|| None)
        .map(|addresses| addresses.iter().any(|address| std::net::TcpStream::connect_timeout(address, std::time::Duration::from_millis(300)).is_ok()))
        .unwrap_or(false)
}

/// Fills size and modification time from the file system. These, not the file name, decide
/// whether an attachment still is the file that was read or parsed earlier.
pub(crate) fn file_facts(path: &std::path::Path, target: &mut Value) {
    if let Ok(meta) = fs::metadata(path) {
        target["bytes"] = json!(meta.len());
        if let Ok(modified) = meta.modified() {
            let stamp: chrono::DateTime<chrono::Utc> = modified.into();
            target["fileModifiedAt"] = json!(stamp.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        }
    }
}

/// Preserves annotation read metadata without turning remote positions into drawing anchors.
fn project_annotation(child: &Value, requested_key: &str, identity: &str, source: &str) -> Value {
    let data=if child["data"].is_object(){&child["data"]}else{child};
    let original_position=data.get("annotationPosition").or_else(||child.get("positionOriginal")).or_else(||child.get("position")).cloned().unwrap_or(Value::Null);
    let position=original_position.as_str().and_then(|encoded|serde_json::from_str::<Value>(encoded).ok()).unwrap_or_else(||original_position.clone());
    let field=|original: &str, normalized: &str|data.get(original).or_else(||child.get(normalized)).cloned().unwrap_or(Value::Null);
    let original=if child["raw"].is_object(){child["raw"].clone()}else{child.clone()};
    json!({"key":child["key"],"version":child["version"],"attachmentKey":requested_key,
        "parentAttachmentKey":data.get("parentItem").or_else(||child.get("parentAttachmentKey")).cloned().unwrap_or(Value::Null),
        "libraryIdentity":identity,"type":field("annotationType","type"),"text":field("annotationText","text"),
        "comment":field("annotationComment","comment"),"color":field("annotationColor","color"),"position":position,"positionOriginal":original_position,
        "pageLabel":field("annotationPageLabel","pageLabel"),"sortIndex":field("annotationSortIndex","sortIndex"),"dateModified":data["dateModified"],
        "data":data,"raw":original,"readOnly":true,"source":source})
}

/// Projects a Zotero top-level item to the fields the workbench stores. Citation counts and
/// venue metrics are not Zotero data and are deliberately absent here.
pub(crate) fn project_paper(x: &Value) -> Value {
    let d = &x["data"];
    let authors: Vec<_> = d["creators"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            let name = text(a, "name");
            if !name.is_empty() {
                name.to_string()
            } else {
                format!("{} {}", text(a, "firstName"), text(a, "lastName"))
                    .trim()
                    .to_string()
            }
        })
        .filter(|name| !name.is_empty())
        .collect();
    let year = text(d, "date")
        .split(|c: char| !c.is_ascii_digit())
        .find(|part| part.len() == 4)
        .and_then(|part| part.parse::<i64>().ok());
    let venue = [
        "publicationTitle",
        "proceedingsTitle",
        "conferenceName",
        "bookTitle",
        "repository",
        "university",
        "institution",
        "websiteTitle",
    ]
    .iter()
    .map(|field| text(d, field))
    .find(|value| !value.trim().is_empty())
    .unwrap_or("");
    let field = |name: &str| d[name].as_str().unwrap_or("").to_string();
    json!({"key":x["key"],"title":d["title"],"itemType":field("itemType"),"doi":field("DOI"),"abstract":field("abstractNote"),"authors":authors,"year":year,"date":field("date"),"venue":venue,"issn":field("ISSN"),"volume":field("volume"),"issue":field("issue"),"pages":field("pages"),"publisher":field("publisher"),"url":field("url"),"language":field("language"),"collections":d["collections"].as_array().cloned().unwrap_or_default(),"tags":d["tags"].as_array().into_iter().flatten().map(|t|t["tag"].clone()).collect::<Vec<_>>(),"version":x["version"],"dateAdded":field("dateAdded"),"dateModified":field("dateModified"),"source":"zotero-local-api"})
}

/// Recognises notes written by summarising plugins so they can be reused instead of
/// regenerated. The basis is returned with the verdict; nothing is inferred silently.
pub(crate) fn note_origin(tags: &[String], title: &str, text_content: &str, html: &str) -> Value {
    // Tags written by the AI Butler plugin (current and 3.x generations) and what they mean.
    const TAGS: [(&str, &str); 9] = [
        ("ai-summary", "summary"),
        ("ai-generated", "summary"),
        ("ai-deepread", "deep-read"),
        ("ai-review", "review"),
        ("ai-table", "table"),
        ("ai-butler-chat", "chat"),
        ("ai-mindmap", "mindmap"),
        ("ai-image-summary", "image-summary"),
        ("ai-imagesummary", "image-summary"),
    ];
    const HEADINGS: [(&str, &str); 5] = [
        ("AI 总结 - ", "summary"),
        ("AI Summary - ", "summary"),
        ("AI 管家 - ", "summary"),
        ("AI 精读 - ", "deep-read"),
        ("AI Deep Reading - ", "deep-read"),
    ];
    let mut basis = Vec::new();
    let mut category = "";
    let mut generation = Value::Null;
    let mut incomplete: Vec<String> = Vec::new();
    // AI Butler wraps its output in comment markers and records how it was produced.
    if html.contains("AI_BUTLER_LLM_BLOCK_BEGIN::") {
        basis.push("笔记包含 AI Butler 生成块标记".to_string());
        const MARKER: &str = "AI_BUTLER_LLM_META_B64URL::v1::";
        if let Some(start) = html.find(MARKER) {
            let encoded: String = html[start + MARKER.len()..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(8192).collect();
            if let Some(meta) = URL_SAFE_NO_PAD.decode(encoded).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()) {
                // Only descriptive fields are kept; endpoint identifiers are not copied.
                let field = |name: &str| meta[name].as_str().map(|s| s.chars().take(120).collect::<String>());
                if let Some(completion) = field("completion").filter(|c| c != "complete") {
                    incomplete.push(format!("生成记录的完成状态为“{completion}”"));
                }
                generation = json!({"tool":"AI Butler","task":field("task"),"model":field("modelId"),"provider":field("providerName"),"generatedAt":field("generatedAt"),"completion":field("completion"),"finishReason":field("finishReason")});
            }
        }
    }
    // Deep-reading notes are filled slot by slot; unfinished slots stay marked.
    for state in ["pending", "running", "error"] {
        let marker = format!(":{state} -->");
        if html.match_indices("<!-- zab:slot:").any(|(at, _)| html[at..].find("-->").is_some_and(|end| html[at..at + end + 3].ends_with(&marker))) {
            incomplete.push(format!("精读章节存在“{state}”状态"));
        }
    }
    for tag in tags {
        let lower = tag.to_lowercase();
        if lower == "ai-incomplete" {
            incomplete.push(format!("标签“{tag}”"));
            basis.push(format!("标签“{tag}”"));
        } else if let Some((_, kind)) = TAGS.iter().find(|(name, _)| *name == lower) {
            if category.is_empty() {
                category = kind;
            }
            basis.push(format!("标签“{tag}”"));
        }
    }
    let head: String = text_content.chars().take(200).collect();
    if let Some((marker, kind)) = HEADINGS.iter().find(|(marker, _)| title.starts_with(marker) || head.starts_with(marker)) {
        if category.is_empty() {
            category = kind;
        }
        basis.push(format!("标题以“{}”开头", marker.trim_end_matches(" - ")));
    }
    if basis.is_empty() {
        return json!({"kind":"zotero-note","label":"Zotero 笔记","basis":[]});
    }
    if category.is_empty() {
        category = generation["task"].as_str().filter(|task| *task == "summary").unwrap_or("other");
    }
    let label = match category {
        "summary" => "AI 总结",
        "deep-read" => "AI 精读",
        "review" => "AI 综述",
        "table" => "AI 表格",
        "chat" => "AI 对话记录",
        "mindmap" => "AI 思维导图",
        "image-summary" => "AI 图片总结",
        _ => "AI 生成内容",
    };
    let summary_like = matches!(category, "summary" | "deep-read");
    json!({"kind":if summary_like{"ai-summary-note"}else{"ai-plugin-note"},"category":category,"label":format!("{label}（由 Zotero 插件生成）"),"basis":basis,"complete":incomplete.is_empty(),"incompleteReasons":incomplete,"reusableAsSummary":summary_like && incomplete.is_empty(),"generation":generation})
}
pub(crate) fn valid_key(key: &str) -> bool {
    key.len() == 8
        && key
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}
pub(crate) fn descendant_collection_keys(collections: &[Value], root: &str) -> Vec<String> {
    let mut keys = vec![root.to_string()];
    let mut index = 0;
    while index < keys.len() {
        let parent = keys[index].clone();
        for collection in collections {
            let key = text(collection, "key");
            if text(collection, "parentKey") == parent && valid_key(key) && !keys.iter().any(|k| k == key) {
                keys.push(key.to_string());
            }
        }
        index += 1;
    }
    keys
}
pub(crate) fn profile_preferences() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let root = PathBuf::from(appdata).join("Zotero/Zotero");
        if let Ok(ini) = fs::read_to_string(root.join("profiles.ini")) {
            let mut relative = true;
            for line in ini.lines() {
                if let Some(v) = line.strip_prefix("IsRelative=") {
                    relative = v == "1";
                }
                if let Some(v) = line.strip_prefix("Path=") {
                    let p = if relative {
                        root.join(v)
                    } else {
                        PathBuf::from(v)
                    };
                    let prefs = p.join("prefs.js");
                    if prefs.is_file() {
                        paths.push(prefs);
                    }
                }
            }
        }
    }
    paths
}
pub(crate) fn preference_path(file: &PathBuf, key: &str) -> Option<PathBuf> {
    // Read only the named non-secret path preference. Never expose or copy the preferences file.
    let contents = fs::read_to_string(file).ok()?;
    let needle = format!("user_pref(\"{key}\",");
    let line = contents
        .lines()
        .find(|s| s.trim_start().starts_with(&needle))?;
    let value = line
        .split_once(',')?
        .1
        .trim()
        .trim_end_matches(';')
        .trim_end_matches(')')
        .trim();
    let value: String = serde_json::from_str(value).ok()?;
    Some(PathBuf::from(value))
}
