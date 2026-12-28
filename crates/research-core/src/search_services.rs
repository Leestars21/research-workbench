//! Search returns evidence candidates; adoption and result saving remain business actions.
use crate::{err, id, now, text, Core, CoreResult};
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::Read,
    thread,
    time::{Duration, Instant},
};

const SETTINGS_KEY: &str = "researchSearchServices";
const RESPONSE_LIMIT: u64 = 16 * 1024 * 1024;
fn safe_url(raw: &str) -> CoreResult<url::Url> {
    let url = url::Url::parse(raw).map_err(|_| "搜索服务地址格式无效。")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query_pairs().any(|(key, _)| {
            ["key", "api_key", "token", "secret"].contains(&key.to_ascii_lowercase().as_str())
        })
    {
        return Err("搜索服务地址不能包含凭据或片段；密钥使用安全存储。".into());
    }
    if url.scheme() != "https"
        && !(url.scheme() == "http"
            && matches!(
                url.host_str(),
                Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
            ))
    {
        return Err("搜索服务使用 HTTPS，本机隔离服务可使用 HTTP。".into());
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, net::TcpListener};
    fn server(responses: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let thread = thread::spawn(move || {
            for (status, body) in responses {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(10))
                        }
                        Err(error) => panic!("fixture accept: {error}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut buffer = [0u8; 8192];
                let _ = stream.read(&mut buffer).unwrap();
                write!(stream,"HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nRetry-After: 0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        (format!("http://{address}"), thread)
    }
    fn configure(core: &Core, id: &str, kind: &str, url: &str) {
        core.call(
            "research.search.services.save",
            json!({"service":{"id":id,"name":id,"kind":kind,"url":url,"enabled":true}}),
        )
        .unwrap();
    }
    #[test]
    fn retries_and_doi_dedup_retain_sources_without_adopting_papers() {
        let (_temp, core) = crate::test_support::core();
        let (url,server)=server(vec![(429,"{}".into()),(200,json!({"results":[{"id":"https://openalex.org/W1","display_name":"Composite research","doi":"https://doi.org/10.1000/TEST","publication_year":2025,"authorships":[]}]}).to_string()),(200,json!({"message":{"items":[{"title":["Composite research"],"DOI":"10.1000/test","URL":"https://doi.org/10.1000/test"}]}}).to_string())]);
        configure(&core, "openalex", "openalex", &url);
        configure(&core, "crossref", "crossref", &url);
        let result = core
            .call(
                "research.search.call",
                json!({"query":"composite","maxRequests":4,"maxRetries":1}),
            )
            .unwrap();
        server.join().unwrap();
        assert_eq!(result["state"], "completed");
        assert_eq!(result["usage"]["actualRequests"], 3);
        assert_eq!(result["usage"]["retries"], 1);
        assert_eq!(result["items"].as_array().unwrap().len(), 1);
        assert_eq!(
            result["items"][0]["sourceRecords"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(result["access"]["fullTextRetrieved"], false);
        assert!(result["usage"]["estimatedCost"].is_null());
        assert!(core.call("papers", json!({})).unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty());
    }
    #[test]
    fn authentication_failure_does_not_retry_and_fallback_is_partial() {
        let (_temp, core) = crate::test_support::core();
        let (url, server) = server(vec![
            (401, "{}".into()),
            (200, json!({"message":{"items":[]}}).to_string()),
        ]);
        configure(&core, "openalex", "openalex", &url);
        configure(&core, "crossref", "crossref", &url);
        let result = core
            .call(
                "research.search.call",
                json!({"query":"failure","maxRequests":5,"maxRetries":3}),
            )
            .unwrap();
        server.join().unwrap();
        assert_eq!(result["state"], "partial");
        assert_eq!(result["usage"]["actualRequests"], 2);
        assert_eq!(result["usage"]["retries"], 0);
        assert!(result["failures"][0]["count"].is_null());
        assert_eq!(result["sources"][1]["status"], "empty");
    }
    #[test]
    fn invalid_json_and_missing_array_remain_failures() {
        for body in ["not-json", "{}"] {
            let (_temp, core) = crate::test_support::core();
            let (url, server) = server(vec![(200, body.into())]);
            configure(&core, "openalex", "openalex", &url);
            let result = core
                .call(
                    "research.search.call",
                    json!({"query":"broken","providerIds":["openalex"],"maxRequests":1}),
                )
                .unwrap();
            server.join().unwrap();
            assert_eq!(result["state"], "failed");
            assert!(result["failures"][0]["count"].is_null());
            assert!(result["items"].as_array().unwrap().is_empty());
        }
    }
    #[test]
    fn memory_secret_is_not_stored_and_echo_is_redacted() {
        let (_temp, core) = crate::test_support::core();
        let secret = "test-secret-045-only";
        let (url,server)=server(vec![(200,json!({"items":[{"title":format!("Result {secret}"),"url":"https://example.org/result","snippet":secret}]}).to_string())]);
        configure(&core, "web-fixture", "json-web", &url);
        core.call(
            "research.search.services.secret.set",
            json!({"id":"web-fixture","key":secret}),
        )
        .unwrap();
        let result=core.call("research.search.call",json!({"query":"test","channels":["web"],"providerIds":["web-fixture"],"maxRequests":1})).unwrap();
        server.join().unwrap();
        assert_eq!(result["state"], "completed");
        assert_eq!(result["stopReason"], "sources-exhausted");
        assert!(!result.to_string().contains(secret));
        assert!(result.to_string().contains("[redacted]"));
        assert!(!core
            .call("settings.get", json!({}))
            .unwrap()
            .to_string()
            .contains(secret));
        assert_eq!(
            core.call("research.search.services.list", json!({}))
                .unwrap()["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == "web-fixture")
                .unwrap()["hasKey"],
            true
        );
    }
    #[test]
    fn request_budget_bounds_actual_requests_and_cancel_skips_network() {
        let (_temp, core) = crate::test_support::core();
        let (url, server) = server(vec![(429, "{}".into())]);
        configure(&core, "openalex", "openalex", &url);
        let result = core
            .call(
                "research.search.call",
                json!({"query":"budget","providerIds":["openalex"],"maxRequests":1,"maxRetries":3}),
            )
            .unwrap();
        server.join().unwrap();
        assert_eq!(result["usage"]["actualRequests"], 1);
        assert_eq!(result["usage"]["retries"], 0);
        assert_eq!(result["stopReason"], "request-budget");
        core.call("request.cancel", json!({"requestId":"cancel-search-045"}))
            .unwrap();
        let cancelled = core
            .call(
                "research.search.call",
                json!({"query":"cancel","runId":"cancel-search-045"}),
            )
            .unwrap();
        assert_eq!(cancelled["state"], "cancelled");
        assert_eq!(cancelled["usage"]["actualRequests"], 0);
    }
    #[test]
    fn credentials_in_url_and_config_fields_are_rejected() {
        let (_temp, core) = crate::test_support::core();
        for url in [
            "https://user:password@example.org",
            "http://example.org",
            "https://example.org?api_key=secret",
        ] {
            assert!(core
                .call(
                    "research.search.services.save",
                    json!({"service":{"id":"bad","kind":"json-web","url":url}})
                )
                .is_err());
        }
        assert!(core.call("research.search.services.save",json!({"service":{"id":"bad","kind":"json-web","url":"https://example.org","key":"secret"}})).is_err());
    }
}
fn service_id(value: &str) -> CoreResult<&str> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return Err("搜索服务标识无效。".into());
    }
    Ok(value)
}
fn redact(value: &mut Value, key: Option<&str>) {
    let Some(key) = key.filter(|key| !key.is_empty()) else {
        return;
    };
    match value {
        Value::String(text) => *text = text.replace(key, "[redacted]"),
        Value::Array(values) => values.iter_mut().for_each(|value| redact(value, Some(key))),
        Value::Object(values) => values
            .values_mut()
            .for_each(|value| redact(value, Some(key))),
        _ => {}
    }
}
fn defaults() -> Vec<Value> {
    vec![
        json!({"id":"openalex","name":"OpenAlex","kind":"openalex","channels":["scholarly","metadata","doi","oa"],"enabled":true,"url":"https://api.openalex.org","cost":null}),
        json!({"id":"crossref","name":"Crossref","kind":"crossref","channels":["scholarly","metadata","doi"],"enabled":true,"url":"https://api.crossref.org","cost":null}),
    ]
}
fn result_item(provider: &Value, raw: &Value, channel: &str) -> Value {
    let kind = text(provider, "kind");
    let mut paper = match kind {
        "openalex" => crate::discovery::openalex_paper(raw),
        "crossref" => crate::discovery::crossref_paper(raw),
        _ => {
            json!({"title":raw["title"],"url":raw["url"],"doi":raw["doi"],"authors":raw["authors"],"abstract":raw["abstract"],"snippet":raw["snippet"],"year":raw["year"]})
        }
    };
    let doi = crate::normalized_doi(text(&paper, "doi"));
    paper["doi"] = json!(doi);
    let url = if kind == "openalex" {
        raw["primary_location"]["landing_page_url"]
            .as_str()
            .or(raw["doi"].as_str())
            .unwrap_or("")
    } else if kind == "crossref" {
        raw["URL"].as_str().unwrap_or("")
    } else {
        raw["url"].as_str().unwrap_or("")
    };
    paper["url"] = json!(url);
    let oa = if kind == "openalex" {
        raw["best_oa_location"]["pdf_url"]
            .as_str()
            .or(raw["open_access"]["oa_url"].as_str())
    } else {
        None
    };
    paper["access"] = json!({"status":if oa.is_some(){"oa-link"}else{"metadata-only"},"fullTextRetrieved":false,"fullTextUrl":oa,"license":raw["best_oa_location"]["license"]});
    paper["evidenceLevel"] = json!(if !text(&paper, "abstract").is_empty() {
        "abstract"
    } else if !text(&paper, "snippet").is_empty() {
        "snippet"
    } else {
        "metadata"
    });
    let identity = if !doi.is_empty() {
        format!("doi:{doi}")
    } else if !crate::normalized_title(text(&paper, "title")).is_empty() {
        format!("title:{}", crate::normalized_title(text(&paper, "title")))
    } else {
        format!("url:{url}")
    };
    paper["id"] = json!(identity);
    paper["sourceRecords"] = json!([{"providerId":provider["id"],"provider":provider["name"],"channel":channel,"url":url,"retrievedAt":now()}]);
    paper
}

impl Core {
    fn search_cancelled(&self, run_id: &str) -> CoreResult<bool> {
        Ok(self.cancelled(run_id) || self.run_cancelled(run_id)?)
    }
    pub(crate) fn research_search_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "research.search.services.list" | "search.services.list" => self.search_services_list(),
            "research.search.services.save" | "search.services.save" => {
                self.search_service_save(args)
            }
            "research.search.services.secret.set" | "search.services.secret.set" => {
                self.search_service_secret(args, false)
            }
            "research.search.services.secret.clear" | "search.services.secret.clear" => {
                self.search_service_secret(args, true)
            }
            "research.search.services.check" | "search.services.test" => {
                self.search_service_check(args)
            }
            "research.search.call" | "search.query" => self.research_search(args),
            _ => return None,
        })
    }
    fn search_service_records(&self) -> CoreResult<Vec<Value>> {
        let configured = self
            .get_setting(SETTINGS_KEY)?
            .unwrap_or_else(|| json!({"version":1,"items":[]}));
        if configured["version"] != 1 || !configured["items"].is_array() {
            return Err("搜索配置版本不支持，原记录已保留。".into());
        }
        let mut values = defaults();
        for incoming in configured["items"].as_array().ok_or("搜索配置无效。")? {
            service_id(text(incoming, "id"))?;
            if !matches!(text(incoming, "kind"), "openalex" | "crossref" | "json-web") {
                return Err("搜索配置适配器不支持。".into());
            }
            safe_url(text(incoming, "url"))?;
            if let Some(existing) = values
                .iter_mut()
                .find(|value| value["id"] == incoming["id"])
            {
                *existing = incoming.clone();
            } else {
                values.push(incoming.clone());
            }
        }
        for value in &mut values {
            if matches!(text(value, "kind"), "openalex" | "crossref")
                && !configured["items"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["id"] == value["id"]))
            {
                let key = if value["kind"] == "openalex" {
                    "discoveryOpenAlexUrl"
                } else {
                    "discoveryCrossrefUrl"
                };
                if let Some(url) = self
                    .get_setting(key)?
                    .and_then(|value| value.as_str().map(str::to_string))
                    .filter(|url| !url.trim().is_empty())
                {
                    safe_url(&url)?;
                    value["url"] = json!(url);
                }
            }
        }
        Ok(values)
    }
    fn search_services_list(&self) -> CoreResult<Value> {
        let mut items = self.search_service_records()?;
        for item in &mut items {
            item["hasKey"] = json!(self.secrets.exists(&format!("search:{}", text(item, "id"))));
            item["secretBackend"] = json!(self.secrets.backend());
            item["fullTextAccess"] = json!(false);
            item["cost"] = Value::Null;
        }
        Ok(json!({"items":items,"channels":["web","scholarly","metadata","doi","oa","local"]}))
    }
    fn search_service_save(&self, args: &Value) -> CoreResult<Value> {
        let incoming = &args["service"];
        let object = incoming.as_object().ok_or("搜索配置需为 service 对象。")?;
        if object.keys().any(|key| {
            !["id", "name", "kind", "url", "enabled", "channels"].contains(&key.as_str())
        }) {
            return Err("搜索配置包含未支持字段；密钥请单独安全保存。".into());
        }
        let service_id = service_id(text(incoming, "id"))?;
        let kind = text(incoming, "kind");
        if !matches!(kind, "openalex" | "crossref" | "json-web") {
            return Err("搜索适配器暂支持 OpenAlex、Crossref 与 JSON 网页接口。".into());
        }
        safe_url(text(incoming, "url"))?;
        let channels = match kind {
            "openalex" => json!(["scholarly", "metadata", "doi", "oa"]),
            "crossref" => json!(["scholarly", "metadata", "doi"]),
            _ => json!(["web"]),
        };
        let record = json!({"id":service_id,"name":incoming["name"].as_str().unwrap_or(service_id),"kind":kind,"url":text(incoming,"url"),"enabled":incoming["enabled"].as_bool().unwrap_or(true),"channels":channels,"cost":null});
        let mut records = self.search_service_records()?;
        if let Some(existing) = records.iter_mut().find(|value| value["id"] == service_id) {
            *existing = record.clone();
        } else {
            records.push(record.clone());
        }
        self.put_setting(SETTINGS_KEY, &json!({"version":1,"items":records}))?;
        Ok(
            json!({"service":record,"localSaved":true,"hasKey":self.secrets.exists(&format!("search:{service_id}"))}),
        )
    }
    fn search_service_secret(&self, args: &Value, clear: bool) -> CoreResult<Value> {
        let service_id = service_id(text(args, "id"))?;
        if !self
            .search_service_records()?
            .iter()
            .any(|value| value["id"] == service_id)
        {
            return Err("搜索服务未登记。".into());
        }
        let key = format!("search:{service_id}");
        if clear {
            self.secrets.delete(&key)?;
        } else {
            self.secrets.set(&key, text(args, "key"))?;
        }
        Ok(json!({"id":service_id,"hasKey":!clear,"secretBackend":self.secrets.backend()}))
    }
    fn search_service_check(&self, args: &Value) -> CoreResult<Value> {
        let service_id = service_id(text(args, "id"))?;
        let result=self.research_search(&json!({"query":args["query"].as_str().unwrap_or("composite materials"),"providerIds":[service_id],"maxResults":1,"maxRequests":1,"maxRetries":0,"timeoutMs":args["timeoutMs"].as_u64().unwrap_or(10000),"runId":id("search-check")}))?;
        Ok(
            json!({"id":service_id,"connected":matches!(text(&result,"state"),"completed"|"partial"),"result":result,"verifiedAt":now(),"fullTextAccessVerified":false}),
        )
    }
    fn search_request_url(
        &self,
        provider: &Value,
        query: &str,
        channel: &str,
        rows: usize,
    ) -> CoreResult<url::Url> {
        let mut url = safe_url(text(provider, "url"))?;
        let kind = text(provider, "kind");
        if kind == "json-web" {
            url.query_pairs_mut()
                .append_pair("q", query)
                .append_pair("limit", &rows.to_string());
            return Ok(url);
        }
        let base = url.path().trim_end_matches('/').to_string();
        if channel == "doi" {
            let doi = crate::normalized_doi(query);
            if !doi.starts_with("10.") || !doi.contains('/') || doi.len() > 500 {
                return Err("DOI 查找需提供有效 DOI。".into());
            }
            if kind == "openalex" {
                url.set_path(&format!("{base}/{}", crate::discovery::doi_work_path(&doi)));
            } else {
                url.set_path(&format!("{base}/works"));
                url.path_segments_mut()
                    .map_err(|_| "DOI 路径无效。")?
                    .push(&doi);
            }
            return Ok(url);
        }
        url.set_path(&format!("{base}/works"));
        if kind == "openalex" {
            url.query_pairs_mut()
                .append_pair("search", query)
                .append_pair("per-page", &rows.to_string());
            if channel == "oa" {
                url.query_pairs_mut().append_pair("filter", "is_oa:true");
            }
        } else {
            url.query_pairs_mut()
                .append_pair("query.bibliographic", query)
                .append_pair("rows", &rows.to_string());
        }
        Ok(url)
    }
    fn search_http(
        &self,
        provider: &Value,
        target: url::Url,
        query: &str,
        run_id: &str,
        timeout: u64,
        max_retries: u64,
        max_requests: u64,
        actual: &mut u64,
        retries: &mut u64,
    ) -> CoreResult<Value> {
        let service_id = text(provider, "id");
        let mut target = target;
        let key = self
            .secrets
            .get(&format!("search:{service_id}"))?
            .or_else(|| {
                if provider["kind"] == "openalex" {
                    self.provider_key("openalex").ok().flatten()
                } else {
                    None
                }
            });
        if provider["kind"] == "openalex" {
            if let Some(key) = &key {
                target.query_pairs_mut().append_pair("api_key", key);
            }
        }
        let client = if matches!(
            target.host_str(),
            Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
        ) {
            &self.local_http
        } else {
            &self.http
        };
        let start = Instant::now();
        let mut failure = "连接失败".to_string();
        let mut status = None;
        let mut attempted_retry = 0;
        for attempt in 0..=max_retries {
            if self.search_cancelled(run_id)? {
                return Err("检索已取消。".into());
            }
            if *actual >= max_requests {
                return Err("搜索请求预算已用尽。".into());
            }
            *actual += 1;
            attempted_retry = attempt;
            if attempt > 0 {
                *retries += 1;
            }
            let mut request = client
                .get(target.clone())
                .timeout(Duration::from_millis(timeout));
            if provider["kind"] != "openalex" {
                if let Some(key) = &key {
                    request = request.bearer_auth(key);
                }
            }
            let response = request.send();
            let retry;
            let mut wait = 1u64;
            match response {
                Ok(response) => {
                    let code = response.status().as_u16();
                    status = Some(code);
                    if response.status().is_success() {
                        let mut bytes = Vec::new();
                        response
                            .take(RESPONSE_LIMIT + 1)
                            .read_to_end(&mut bytes)
                            .map_err(|_| "搜索响应读取失败。")?;
                        if bytes.len() as u64 > RESPONSE_LIMIT {
                            return Err("搜索响应超过大小限制。".into());
                        }
                        let mut value: Value = match serde_json::from_slice(&bytes) {
                            Ok(value) => value,
                            Err(_) => {
                                self.search_attempt(
                                    service_id,
                                    query,
                                    run_id,
                                    "parse_error",
                                    status,
                                    attempt,
                                    start.elapsed().as_millis() as u64,
                                    Some("无效 JSON"),
                                )?;
                                return Err("搜索响应不是有效 JSON，不能视为空结果。".into());
                            }
                        };
                        redact(&mut value, key.as_deref());
                        self.search_attempt(
                            service_id,
                            query,
                            run_id,
                            "ok",
                            status,
                            attempt,
                            start.elapsed().as_millis() as u64,
                            None,
                        )?;
                        return Ok(value);
                    }
                    failure = format!("HTTP {code}");
                    retry = matches!(code, 429 | 502 | 503 | 504);
                    wait = response
                        .headers()
                        .get("retry-after")
                        .and_then(|value| value.to_str().ok())
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or(1u64 << attempt.min(3))
                        .min(8);
                }
                Err(error) => {
                    failure = if error.is_timeout() {
                        "连接超时"
                    } else if error.is_connect() {
                        "网络或 TLS 连接失败"
                    } else {
                        "网络请求失败"
                    }
                    .into();
                    retry = true;
                }
            }
            if !retry || attempt == max_retries {
                break;
            }
            for _ in 0..wait * 10 {
                if self.search_cancelled(run_id)? {
                    return Err("检索已取消。".into());
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        self.search_attempt(
            service_id,
            query,
            run_id,
            "failed",
            status,
            attempted_retry,
            start.elapsed().as_millis() as u64,
            Some(&failure),
        )?;
        Err(format!("搜索来源 {service_id}：{failure}"))
    }
    fn search_attempt(
        &self,
        source: &str,
        query: &str,
        run_id: &str,
        status: &str,
        http: Option<u16>,
        retries: u64,
        elapsed: u64,
        error: Option<&str>,
    ) -> CoreResult<()> {
        self.db.lock().map_err(|_|"SQLite 锁失效")?.execute("INSERT INTO source_attempts(id,run_id,source,query,status,http_status,count,retries,elapsed_ms,created_at,error) VALUES(?1,?2,?3,?4,?5,?6,NULL,?7,?8,?9,?10)",params![id("search-attempt"),run_id,source,query,status,http,retries,elapsed,now(),error]).map_err(|e|err("搜索来源记录",e))?;
        Ok(())
    }
    fn search_attempt_result(
        &self,
        source: &str,
        query: &str,
        run_id: &str,
        count: Option<usize>,
        error: Option<&str>,
    ) -> CoreResult<()> {
        self.db.lock().map_err(|_|"SQLite 锁失效")?.execute("UPDATE source_attempts SET count=?1,status=?2,error=?3 WHERE id=(SELECT id FROM source_attempts WHERE run_id=?4 AND source=?5 AND query=?6 ORDER BY created_at DESC,rowid DESC LIMIT 1)",params![count,if error.is_some(){"parse_error"}else{"ok"},error,run_id,source,query]).map_err(|e|err("搜索来源结果记录",e))?;
        Ok(())
    }
    fn research_search(&self, args: &Value) -> CoreResult<Value> {
        let query = text(args, "query").trim();
        if query.is_empty() || query.len() > 4000 {
            return Err("搜索 query 需为 1–4000 字节。".into());
        }
        let requested = args["channels"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| vec!["scholarly".into()]);
        if requested.is_empty()
            || requested.iter().any(|channel| {
                !["web", "scholarly", "metadata", "doi", "oa", "local"].contains(&channel.as_str())
            })
        {
            return Err("搜索渠道无效。".into());
        }
        let provider_ids = args["providerIds"].as_array().map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
        let max_requests = args["maxRequests"].as_u64().unwrap_or(8).clamp(1, 40);
        let max_results = args["maxResults"].as_u64().unwrap_or(20).clamp(1, 100) as usize;
        let timeout = args["timeoutMs"]
            .as_u64()
            .unwrap_or(18000)
            .clamp(100, 30000);
        let max_retries = args["maxRetries"].as_u64().unwrap_or(2).min(3);
        let run_id = args["runId"]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| id("search"));
        let records = self.search_service_records()?;
        let mut items = BTreeMap::<String, Value>::new();
        let mut failures = Vec::new();
        let mut sources = Vec::new();
        let mut actual = 0u64;
        let mut retries = 0u64;
        let mut cancelled = false;
        let mut budget_limited = false;
        for channel in &requested {
            if channel == "local" {
                let cached = self.call("papers", json!({"query":query,"limit":max_results}))?;
                let values = cached
                    .as_array()
                    .or(cached["items"].as_array())
                    .cloned()
                    .unwrap_or_default();
                for mut paper in values {
                    let identity = format!("local:{}", text(&paper, "id"));
                    paper["sourceRecords"] =
                        json!([{"providerId":"local","channel":"local","retrievedAt":now()}]);
                    paper["access"] = json!({"status":"local-metadata","fullTextRetrieved":false});
                    items.insert(identity, paper);
                }
                sources.push(json!({"providerId":"local","channel":"local","status":"ok","count":items.len()}));
                continue;
            }
            let providers = records
                .iter()
                .filter(|provider| {
                    provider["enabled"] != false
                        && provider_ids
                            .as_ref()
                            .map(|ids| ids.iter().any(|id| provider["id"] == id.as_str()))
                            .unwrap_or(true)
                        && provider["channels"].as_array().is_some_and(|channels| {
                            channels
                                .iter()
                                .any(|supported| supported == channel.as_str())
                        })
                })
                .collect::<Vec<_>>();
            if providers.is_empty() {
                failures.push(
                    json!({"channel":channel,"error":"未配置或启用适用搜索服务。","count":null}),
                );
                continue;
            }
            for provider in providers {
                if self.search_cancelled(&run_id)? {
                    cancelled = true;
                    break;
                }
                if actual >= max_requests {
                    budget_limited = true;
                    break;
                }
                let url = self.search_request_url(provider, query, channel, max_results.min(40))?;
                match self.search_http(
                    provider,
                    url,
                    query,
                    &run_id,
                    timeout,
                    max_retries,
                    max_requests,
                    &mut actual,
                    &mut retries,
                ) {
                    Ok(data) => {
                        let values = if channel == "doi" {
                            if provider["kind"] == "crossref" {
                                Some(vec![data["message"].clone()])
                            } else {
                                Some(vec![data.clone()])
                            }
                        } else if provider["kind"] == "openalex" {
                            data["results"].as_array().cloned()
                        } else if provider["kind"] == "crossref" {
                            data["message"]["items"].as_array().cloned()
                        } else {
                            data["items"].as_array().cloned()
                        };
                        let Some(values) = values else {
                            self.search_attempt_result(
                                text(provider, "id"),
                                query,
                                &run_id,
                                None,
                                Some("来源响应缺少结果数组"),
                            )?;
                            failures.push(json!({"providerId":provider["id"],"channel":channel,"error":"来源响应缺少结果数组，不能视为空结果。","count":null}));
                            sources.push(json!({"providerId":provider["id"],"channel":channel,"status":"failed","count":null}));
                            continue;
                        };
                        let count = values.len();
                        self.search_attempt_result(
                            text(provider, "id"),
                            query,
                            &run_id,
                            Some(count),
                            None,
                        )?;
                        for value in values {
                            let incoming = result_item(provider, &value, channel);
                            if text(&incoming, "title").is_empty() {
                                continue;
                            }
                            let identity = text(&incoming, "id").to_string();
                            if let Some(existing) = items.get_mut(&identity) {
                                let mut source_records = existing["sourceRecords"]
                                    .as_array()
                                    .cloned()
                                    .unwrap_or_default();
                                source_records.extend(
                                    incoming["sourceRecords"]
                                        .as_array()
                                        .cloned()
                                        .unwrap_or_default(),
                                );
                                existing["sourceRecords"] = json!(source_records);
                                if text(existing, "abstract").is_empty()
                                    && !text(&incoming, "abstract").is_empty()
                                {
                                    existing["abstract"] = incoming["abstract"].clone();
                                    existing["evidenceLevel"] = incoming["evidenceLevel"].clone();
                                }
                                if existing["access"]["status"] != "oa-link"
                                    && incoming["access"]["status"] == "oa-link"
                                {
                                    existing["access"] = incoming["access"].clone();
                                }
                            } else if items.len() < max_results {
                                items.insert(identity, incoming);
                            }
                        }
                        sources.push(json!({"providerId":provider["id"],"channel":channel,"status":if count==0{"empty"}else{"ok"},"count":count,"retrievedAt":now()}));
                    }
                    Err(error) => {
                        budget_limited |= error.contains("请求预算已用尽");
                        cancelled |= self.search_cancelled(&run_id)?;
                        failures.push(json!({"providerId":provider["id"],"channel":channel,"error":error,"count":null}));
                        sources.push(json!({"providerId":provider["id"],"channel":channel,"status":"failed","count":null}));
                    }
                }
            }
            if cancelled {
                break;
            }
        }
        let state = if cancelled {
            "cancelled"
        } else if sources
            .iter()
            .any(|source| source["status"] == "ok" || source["status"] == "empty")
        {
            if failures.is_empty() && !budget_limited {
                "completed"
            } else {
                "partial"
            }
        } else {
            "failed"
        };
        Ok(
            json!({"runId":run_id,"query":query,"channels":requested,"state":state,"items":items.into_values().collect::<Vec<_>>(),"failures":failures,"sources":sources,"usage":{"actualRequests":actual,"retries":retries,"estimatedCost":null,"currency":null},"access":{"fullTextRetrieved":false},"stopReason":if cancelled{"cancelled"}else if budget_limited{"request-budget"}else{"sources-exhausted"},"papersAdopted":false}),
        )
    }
}
