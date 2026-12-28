use crate::{err, id, limit, now, text, Core, CoreResult};
use chrono::{Duration, Utc};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{
    fs, thread,
    time::{Duration as Wait, Instant},
};

/// Default endpoints of the two public scholarly indexes.
const OPENALEX_API: &str = "https://api.openalex.org";
const CROSSREF_API: &str = "https://api.crossref.org";

fn loopback_host(url: &url::Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1" | "[::1]"))
}
/// OpenAlex path of a work identified by DOI: `works/https://doi.org/<doi>`. Characters
/// that would end the path (`?`, `#`) or are not allowed in one are percent-encoded.
pub(crate) fn doi_work_path(doi: &str) -> String {
    let mut path = String::from("works/https://doi.org/");
    for byte in doi.trim().bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:;()".contains(&byte) {
            path.push(byte as char);
        } else {
            path.push_str(&format!("%{byte:02X}"));
        }
    }
    path
}

impl Core {
    /// Endpoint of a scholarly index: `<base>/<path>`. The base is the public API unless the
    /// user configured a mirror (`discoveryOpenAlexUrl` / `discoveryCrossrefUrl`), which must
    /// be HTTPS; plain HTTP is accepted only for a service on this computer.
    pub(crate) fn scholarly_url(&self, source: &str, path: &str) -> CoreResult<url::Url> {
        let (key, default) = if source == "OpenAlex" { ("discoveryOpenAlexUrl", OPENALEX_API) } else { ("discoveryCrossrefUrl", CROSSREF_API) };
        let configured = self.get_setting(key)?.and_then(|v| v.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty());
        let base = configured.as_deref().unwrap_or(default).trim_end_matches('/').to_string();
        let parsed = url::Url::parse(&format!("{base}/{}", path.trim_start_matches('/'))).map_err(|_| format!("文献发现：{source} 地址格式无效"))?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(format!("文献发现：{source} 地址中不能包含用户名或密码"));
        }
        match parsed.scheme() {
            "https" => Ok(parsed),
            "http" if loopback_host(&parsed) => Ok(parsed),
            _ => Err(format!("文献发现：{source} 地址必须使用 HTTPS（本机服务可使用 http://127.0.0.1）")),
        }
    }
    /// One logical request to a public scholarly index, with bounded retries. Every outcome
    /// is written to `source_attempts`; a failure is never turned into an empty result.
    pub(crate) fn public_get(&self, source: &str, url: &str, query: &str, run_id: &str) -> CoreResult<Value> {
        let start = Instant::now();
        let mut last_status = None;
        let mut failure = "连接失败".to_string();
        let mut tries = 0;
        let parsed = url::Url::parse(url).map_err(|_| format!("{source}：请求地址无效"))?;
        // A service on this computer is reached directly; the system proxy is for the internet.
        let client = if loopback_host(&parsed) { &self.local_http } else { &self.http };
        // An optional OpenAlex key raises the free daily budget. It is read from the system
        // credential store at call time and never stored with the attempt or shown in errors.
        let mut target = parsed.clone();
        if source == "OpenAlex" {
            if let Ok(Some(key)) = self.provider_key("openalex") {
                target.query_pairs_mut().append_pair("api_key", key.trim());
            }
        }
        for attempt in 0..3 {
            if self.run_cancelled(run_id)? {
                return Err("检索任务已暂停或取消".into());
            }
            tries = attempt;
            let response = client.get(target.clone()).timeout(Wait::from_secs(18)).send();
            match response {
                Ok(r) => {
                    let status = r.status();
                    last_status = Some(status.as_u16());
                    if status.is_success() {
                        let value: Value = match r.json() {
                            Ok(value) => value,
                            Err(error) => {
                                let failure = err("学术API JSON解析失败", error);
                                self.record_attempt(
                                    source,
                                    query,
                                    run_id,
                                    "parse_error",
                                    last_status,
                                    0,
                                    tries,
                                    start.elapsed().as_millis() as u64,
                                    Some(&failure),
                                )?;
                                return Err(failure);
                            }
                        };
                        self.record_attempt(
                            source,
                            query,
                            run_id,
                            "ok",
                            last_status,
                            0,
                            tries,
                            start.elapsed().as_millis() as u64,
                            None,
                        )?;
                        return Ok(value);
                    }
                    failure = match status.as_u16() {
                        429 => "HTTP 429（请求过多，或当日免费额度已用尽）".to_string(),
                        401 | 403 => format!("HTTP {}（来源拒绝访问，可能需要密钥或额度不足）", status.as_u16()),
                        504 => "HTTP 504（来源处理超时）".to_string(),
                        code => format!("HTTP {code}"),
                    };
                    if matches!(status.as_u16(), 429 | 503 | 502 | 504) && attempt < 2 {
                        let delay = r
                            .headers()
                            .get("retry-after")
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.parse::<u64>().ok())
                            .unwrap_or(1 << attempt)
                            .min(8);
                        if self.retry_wait(run_id, delay)? {
                            return Err("检索已取消".into());
                        }
                        continue;
                    }
                    break;
                }
                Err(e) => {
                    failure = if e.is_timeout() {
                        "连接超时".into()
                    } else if e.is_connect() {
                        "网络连接或TLS证书验证失败".into()
                    } else {
                        "网络请求失败".into()
                    };
                    if attempt < 2 {
                        if self.retry_wait(run_id, 1 << attempt)? {
                            return Err("检索已取消".into());
                        }
                    }
                }
            }
        }
        self.record_attempt(
            source,
            query,
            run_id,
            "failed",
            last_status,
            0,
            tries,
            start.elapsed().as_millis() as u64,
            Some(&failure),
        )?;
        Err(format!("{source}：{failure}，可手动重试；保留TLS证书验证"))
    }
    /// Keyword search URL of one source. `from` limits results to works published since
    /// that date (YYYY-MM-DD); `None` searches all years.
    pub(crate) fn search_url(&self, source: &str, query: &str, from: Option<&str>, rows: usize) -> CoreResult<String> {
        let today = Utc::now().date_naive();
        let mut u = self.scholarly_url(source, "works")?;
        if source == "OpenAlex" {
            u.query_pairs_mut().append_pair("search", query);
            if let Some(from) = from {
                u.query_pairs_mut().append_pair("filter", &format!("from_publication_date:{from},to_publication_date:{today}"));
            }
            u.query_pairs_mut().append_pair("per-page", &rows.to_string());
        } else {
            u.query_pairs_mut().append_pair("query.bibliographic", query);
            if let Some(from) = from {
                u.query_pairs_mut().append_pair("filter", &format!("from-pub-date:{from},until-pub-date:{today}"));
            }
            u.query_pairs_mut().append_pair("rows", &rows.to_string());
        }
        Ok(u.to_string())
    }
    fn retry_wait(&self, run_id: &str, seconds: u64) -> CoreResult<bool> {
        for _ in 0..seconds.saturating_mul(10) {
            if self.run_cancelled(run_id)? { return Ok(true); }
            thread::sleep(Wait::from_millis(100));
        }
        self.run_cancelled(run_id)
    }
    fn record_attempt(
        &self,
        source: &str,
        query: &str,
        run_id: &str,
        status: &str,
        http_status: Option<u16>,
        count: usize,
        retries: u32,
        elapsed: u64,
        error: Option<&str>,
    ) -> CoreResult<()> {
        self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.execute("INSERT INTO source_attempts(id,run_id,source,query,status,http_status,count,retries,elapsed_ms,created_at,error) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",params![id("attempt"),run_id,source,query,status,http_status,if matches!(status,"failed"|"parse_error"){None}else{Some(count)},retries,elapsed,now(),error]).map_err(|e|err("检索来源日志",e))?;
        Ok(())
    }
    /// Records how many works a successful request returned.
    pub(crate) fn attempt_count(&self, run_id: &str, source: &str, query: &str, count: usize) -> CoreResult<()> {
        self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.execute("UPDATE source_attempts SET count=?1 WHERE run_id=?2 AND source=?3 AND query=?4 AND status='ok'",params![count,run_id,source,query]).map_err(|e|err("来源数量更新",e))?;
        Ok(())
    }
    /// A response that parsed as JSON but lacks the result list is a failure, not zero results.
    pub(crate) fn attempt_malformed(&self, run_id: &str, source: &str, query: &str, error: &str) -> CoreResult<()> {
        self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.execute("UPDATE source_attempts SET status='parse_error',count=NULL,error=?1 WHERE run_id=?2 AND source=?3 AND query=?4",params![error,run_id,source,query]).map_err(|e|err("来源格式记录",e))?;
        Ok(())
    }
    pub(crate) fn discovery_search(&self, args: &Value) -> CoreResult<Value> {
        let mut request = args.clone();
        if text(&request,"runId").is_empty() {
            request["runId"] = json!(id("discovery"));
        }
        let outcome = self.discovery_search_inner(&request);
        if let Err(error) = &outcome {
            if error.starts_with("创建检索运行") || error.starts_with("文献发现：") || error == "报告标识无效" {
                return outcome;
            }
            let db = self.db.lock().map_err(|_|"SQLite锁失效".to_string())?;
            let failed = json!({"runId":request["runId"],"query":request["query"],"state":"failed","error":error,"updatedAt":now()});
            db.execute("UPDATE discovery_runs SET state='failed',data=?1,updated_at=?2 WHERE id=?3 AND state='running'",params![failed.to_string(),now(),text(&request,"runId")]).map_err(|e|err("检索失败记录",e))?;
        }
        outcome
    }
    fn discovery_search_inner(&self, args: &Value) -> CoreResult<Value> {
        let query = text(args, "query").trim();
        if query.is_empty() {
            return Err("文献发现：请输入研究问题或查询词".into());
        }
        let run_id = if text(args, "runId").is_empty() {
            id("discovery")
        } else {
            safe_id(text(args, "runId"))?.to_string()
        };
        let days = args["windowDays"].as_i64().unwrap_or(365).clamp(1, 1825);
        let from = (Utc::now() - Duration::days(days)).date_naive().to_string();
        let result_limit = limit(args).min(40);
        // A misconfigured mirror address is reported before a run is recorded.
        for source in ["OpenAlex", "Crossref"] {
            self.scholarly_url(source, "works")?;
        }
        let mut queries = vec![query.to_string()];
        if let Some(additional) = args["queries"].as_array() {
            for q in additional.iter().take(3).filter_map(Value::as_str) {
                if !q.trim().is_empty() && !queries.iter().any(|x| x == q) {
                    queries.push(q.into());
                }
            }
        }
        {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            db.execute("INSERT INTO discovery_runs(id,state,data,started_at,updated_at) VALUES(?1,'running',?2,?3,?3)",params![run_id,json!({"runId":run_id,"query":query,"queries":queries,"ownerPid":std::process::id(),"state":"running","stage":"准备检索","completedSources":0,"totalSources":queries.len()*2}).to_string(),now()]).map_err(|e|err("创建检索运行（运行ID不可重复）",e))?;
        }
        // Explicit query variants are retained. No unsupported claim of autonomous deep research.
        let mut items = Vec::new();
        let mut failures = Vec::new();
        let mut source_results = Vec::new();
        'rounds: for (round, q) in queries.iter().enumerate() {
            if self.run_cancelled(&run_id)? {
                break;
            }
            for source in ["OpenAlex", "Crossref"] {
                if self.run_cancelled(&run_id)? {
                    break 'rounds;
                }
                self.discovery_progress(&run_id,&json!({"runId":run_id,"query":query,"queries":queries,"ownerPid":std::process::id(),"state":"running","stage":format!("正在检索 {source}"),"round":round+1,"activeQuery":q,"activeSource":source,"completedSources":source_results.len(),"totalSources":queries.len()*2,"candidateCount":items.len(),"items":items,"sources":source_results}))?;
                let url = self.search_url(source, q, Some(&from), result_limit)?;
                match self.public_get(source, &url, q, &run_id) {
                    Ok(data) => {
                        let values = if source == "OpenAlex" {
                            data["results"].as_array()
                        } else {
                            data["message"]["items"].as_array()
                        };
                        if values.is_none() {
                            let error = "学术API响应缺少结果数组，不能当作零结果";
                            self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.execute("UPDATE source_attempts SET status='parse_error',count=NULL,error=?1 WHERE run_id=?2 AND source=?3 AND query=?4",params![error,&run_id,source,q]).map_err(|e|err("来源格式记录",e))?;
                            failures.push(json!({"source":source,"query":q,"error":error,"retryable":true}));
                            source_results.push(json!({"source":source,"query":q,"status":"failed","count":null}));
                            continue;
                        }
                        let count = values.map(Vec::len).unwrap_or(0);
                        // A record that cannot be stored (it has no title) is counted and
                        // skipped; it does not fail the search.
                        let mut unusable = 0;
                        if let Some(values) = values {
                            for value in values {
                                let saved = if source == "OpenAlex" { self.adopt_work(value) } else { self.save_paper(crossref_paper(value)) };
                                let Ok(p) = saved else {
                                    unusable += 1;
                                    continue;
                                };
                                let stable_id = text(&p, "id");
                                if !items.iter().any(|x: &Value| text(x, "id") == stable_id) {
                                    items.push(p);
                                }
                            }
                        }
                        source_results.push(json!({"source":source,"query":q,"status":if count==0{"empty"}else{"ok"},"count":count,"unusable":unusable,"retrievedAt":now()}));
                        self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.execute("UPDATE source_attempts SET count=?1 WHERE run_id=?2 AND source=?3 AND query=?4 AND status='ok'",params![count,&run_id,source,q]).map_err(|e|err("来源数量更新",e))?;
                    }
                    Err(e) => {
                        failures
                            .push(json!({"source":source,"query":q,"error":e,"retryable":true}));
                        source_results.push(
                            json!({"source":source,"query":q,"status":"failed","count":null}),
                        );
                    }
                }
            }
        }
        let terms = query
            .split_whitespace()
            .filter(|w| w.len() > 2)
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        for p in &mut items {
            let hay = format!("{} {}", text(p, "title"), text(p, "abstract")).to_lowercase();
            let matches = terms.iter().filter(|t| hay.contains(t.as_str())).count();
            p["relevanceScore"] = json!(if terms.is_empty() {
                0.0
            } else {
                matches as f64 / terms.len() as f64
            });
            p["screening"] = json!("metadata-candidate-unreviewed");
            p["evidenceLevel"] = json!(if text(p, "abstract").is_empty() {
                "title"
            } else {
                "metadata-abstract"
            });
        }
        items.sort_by(|a, b| {
            b["relevanceScore"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&a["relevanceScore"].as_f64().unwrap_or(0.0))
        });
        let cancelled = self.run_cancelled(&run_id)?;
        let state = if cancelled {"cancelled"} else if source_results.iter().all(|s| s["status"] == "failed") {"failed"} else if !failures.is_empty() {"partial"} else {"completed"};
        let result = json!({"runId":run_id,"query":query,"queries":queries,"windowDays":days,"fromDate":from,"items":items,"sources":source_results,"failures":failures,"state":state,"partialCoverage":cancelled || !failures.is_empty(),"retrievedAt":now(),"completedSources":source_results.len(),"totalSources":queries.len()*2,"stopCondition":if cancelled{"用户取消；保留已取得结果"}else{"完成用户设定的查询变体及两项公开来源预算"},"coverageLimit":"元数据/摘要候选，尚未自动完成全文研究适配核验。引用扩展从图谱单独执行。","zoteroImported":false});
        let path = self.output_directory("research")?.join(format!("{run_id}.json"));
        fs::write(
            &path,
            serde_json::to_string_pretty(&result).map_err(|e| err("检索报告", e))?,
        )
        .map_err(|e| err("检索报告", e))?;
        let md = self.discovery_markdown(&result);
        fs::write(path.with_extension("md"), md).map_err(|e| err("检索报告", e))?;
        let mut output = result;
        output["reportPath"] = json!(path.with_extension("md"));
        self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.execute("UPDATE discovery_runs SET state=?1,data=?2,updated_at=?3 WHERE id=?4",params![state,output.to_string(),now(),run_id]).map_err(|e|err("检索历史保存",e))?;
        Ok(output)
    }
    fn discovery_markdown(&self, result: &Value) -> String {
        let mut out=format!("# 文献发现报告\n\n研究问题：{}\n\n生成时间：{}\n\n检索窗口：{} 天。覆盖不完整：{}。\n\n",text(result,"query"),text(result,"retrievedAt"),result["windowDays"],result["partialCoverage"]);
        for s in result["sources"].as_array().into_iter().flatten() {
            out.push_str(&format!(
                "- 来源 {}：{}；查询 {}；返回 {}。\n",
                text(s, "source"),
                text(s, "status"),
                text(s, "query"),
                s["count"]
            ));
        }
        out.push_str("\n## 待人工核验文献\n\n");
        for p in result["items"].as_array().into_iter().flatten() {
            out.push_str(&format!(
                "- **{}**（{}），DOI {}，来源 {}，依据 {}。\n",
                text(p, "title"),
                p["year"],
                text(p, "doi"),
                text(p, "source"),
                text(p, "evidenceLevel")
            ));
        }
        out.push_str(&format!(
            "\n停止条件：{}\n\n覆盖限制：{}\n\n未自动导入 Zotero。\n",
            text(result, "stopCondition"),
            text(result, "coverageLimit")
        ));
        out
    }
    pub(crate) fn task_create(&self, args: &Value) -> CoreResult<Value> {
        if let Some(value) = args.get("workingDirectory") { crate::agent_identity::working_directory(value)?; }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|error| err("创建任务事务", error))?;
        let task = self.task_save_in_transaction(&tx, &json!({"task":args}), Some(&id("task")), "create")?;
        tx.commit().map_err(|error| err("创建任务提交", error))?;
        Ok(task)
    }

    pub(crate) fn task_read_in_transaction(&self, db: &rusqlite::Connection, task_id: &str) -> CoreResult<Value> {
        let (raw, status): (String, String) = db.query_row("SELECT data,status FROM tasks WHERE id=?1", [task_id], |row| Ok((row.get(0)?, row.get(1)?))).optional().map_err(|error| err("自动化任务读取", error))?.ok_or("没有找到自动化任务。")?;
        let mut task: Value = serde_json::from_str(&raw).map_err(|error| err("自动化任务记录无效", error))?;
        if !task.is_object() || task["id"] != task_id { return Err("自动化任务记录身份无效。".into()); }
        task["status"] = json!(status);
        task["configVersion"] = json!(task["configVersion"].as_u64().unwrap_or(0));
        task["configFingerprint"] = json!(crate::config_targets::config_fingerprint(&task));
        Ok(task)
    }

    pub(crate) fn task_save_in_transaction(&self, db: &rusqlite::Connection, args: &Value, create_id: Option<&str>, reason: &str) -> CoreResult<Value> {
        let mut task = args["task"].clone();
        crate::config_targets::validate_task_config(&task)?;
        let (task_id, status, version) = if let Some(task_id) = create_id {
            let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)", [task_id], |row| row.get(0)).map_err(|error| err("任务创建身份", error))?;
            if exists { return Err("任务标识已被使用，未覆盖已有任务。".into()); }
            task["createdAt"] = json!(now());
            task["systemScheduleRegistered"] = json!(false);
            task["enabled"] = json!(false);
            (task_id.to_string(), "ready".to_string(), 1)
        } else {
            let task_id = text(&task, "id").to_string();
            let current = self.task_read_in_transaction(db, &task_id)?;
            let active: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM task_runs WHERE task_id=?1 AND state='running')", [&task_id], |row| row.get(0)).map_err(|error| err("任务运行状态", error))?;
            if active || current["status"] == "running" { return Err("任务仍在运行，请结束后再修改配置。".into()); }
            if args["expectedVersion"] != current["configVersion"] || args["expectedFingerprint"] != current["configFingerprint"]
                || args.get("expectedUpdatedAt").is_some_and(|expected| expected != &current["updatedAt"]) { return Err("自动化任务已变化，请重新读取后审核。".into()); }
            for key in ["createdAt", "status", "enabled", "systemScheduleRegistered", "executionMode", "connectionId", "configurationPath", "compatibilityValidated", "sourceSchedule"] {
                if let Some(value) = current.get(key) { task[key] = value.clone(); }
                else if let Some(object) = task.as_object_mut() { object.remove(key); }
            }
            crate::config_targets::append_history(db, "automation-task", &task_id, &current, reason)?;
            (task_id, text(&current, "status").to_string(), current["configVersion"].as_u64().unwrap_or(0) + 1)
        };
        if !crate::reading::valid_id(&task_id) { return Err("自动化任务标识无效。".into()); }
        if let Some(object) = task.as_object_mut() { object.remove("configFingerprint"); }
        task["id"] = json!(task_id);
        task["status"] = json!(status);
        task["configVersion"] = json!(version);
        task["updatedAt"] = json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true));
        db.execute("INSERT INTO tasks(id,data,status) VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET data=excluded.data,status=excluded.status", params![task_id, task.to_string(), status]).map_err(|error| err("自动化任务配置保存", error))?;
        task["configFingerprint"] = json!(crate::config_targets::config_fingerprint(&task));
        Ok(task)
    }

    pub(crate) fn task_get(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        self.task_read_in_transaction(&db, task_id(args))
    }

    pub(crate) fn task_save(&self, args: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|error| err("任务配置保存事务", error))?;
        let current = self.task_read_in_transaction(&tx, text(args, "id"))?;
        let mut merged = current;
        crate::config_targets::merge_task_fields(&mut merged, &args["task"])?;
        let mut request = args.clone(); request["task"] = merged;
        let task = self.task_save_in_transaction(&tx, &request, None, "edit")?;
        tx.commit().map_err(|error| err("任务配置保存提交", error))?;
        Ok(task)
    }

    pub(crate) fn task_config_history(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        self.task_read_in_transaction(&db, task_id(args))?;
        Ok(json!({"items":crate::config_targets::history(&db, "automation-task", task_id(args))?}))
    }

    pub(crate) fn task_config_restore(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true { return Err("恢复自动任务配置需要确认。".into()); }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|error| err("任务配置恢复事务", error))?;
        let mut request = args.clone();
        request["task"] = crate::config_targets::history_configuration(&tx, "automation-task", task_id(args), text(args, "historyId"))?;
        let task = self.task_save_in_transaction(&tx, &request, None, "restore")?;
        tx.commit().map_err(|error| err("任务配置恢复提交", error))?;
        Ok(task)
    }
    pub(crate) fn task_list(&self) -> CoreResult<Value> {
        self.recover_orphaned_runs()?;
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut stmt = db
            .prepare("SELECT data,status FROM tasks ORDER BY rowid DESC")
            .map_err(|e| err("任务", e))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| err("任务", e))?;
        let mut items = Vec::new();
        for row in rows {
            let (data, status) = row.map_err(|e| err("任务", e))?;
            let mut t: Value = serde_json::from_str(&data).map_err(|e| err("任务JSON", e))?;
            t["status"] = json!(status);
            t["configVersion"] = json!(t["configVersion"].as_u64().unwrap_or(0));
            t["configFingerprint"] = json!(crate::config_targets::config_fingerprint(&t));
            items.push(t);
        }
        Ok(json!({"items":items}))
    }
    pub(crate) fn task_state(&self, args: &Value, op: &str) -> CoreResult<Value> {
        let task_id = task_id(args);
        let state = match op {
            "tasks.pause" => "paused",
            "tasks.resume" => "ready",
            _ => "cancelled",
        };
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        if op == "tasks.resume" {
            let data:String=db.query_row("SELECT data FROM tasks WHERE id=?1",[task_id],|r|r.get(0)).map_err(|e|err("任务配置",e))?;
            let task:Value=serde_json::from_str(&data).map_err(|e|err("任务配置",e))?;
            if task["executionMode"]=="legacy-fidelity-gated" {return Err("旧任务仅导入配置；忠实runner与调度所有权未验证，保持暂停".into());}
            let active: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM task_runs WHERE task_id=?1 AND state='running'",
                    [task_id],
                    |r| r.get(0),
                )
                .map_err(|e| err("恢复任务检查", e))?;
            if active > 0 {
                return Err("正在等待本次HTTP请求结束；结束后再恢复任务".into());
            }
        }
        let changed = db
            .execute(
                "UPDATE tasks SET status=?1 WHERE id=?2",
                params![state, task_id],
            )
            .map_err(|e| err("任务状态", e))?;
        if changed == 0 {
            return Err("任务不存在".into());
        }
        Ok(json!({"taskId":task_id,"status":state}))
    }
    pub(crate) fn run_cancelled(&self, run_id: &str) -> CoreResult<bool> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let cancelled:bool = db.query_row("SELECT EXISTS(SELECT 1 FROM discovery_runs WHERE id=?1 AND state='cancelled')",[run_id],|r|r.get(0)).map_err(|e|err("检索取消检查",e))?;
        if cancelled { return Ok(true); }
        let state:Option<String>=db.query_row("SELECT tasks.status FROM tasks JOIN task_runs ON task_runs.task_id=tasks.id WHERE task_runs.id=?1",[run_id],|r|r.get(0)).ok();
        Ok(matches!(state.as_deref(), Some("cancelled" | "paused")))
    }
    pub(crate) fn task_run(&self, args: &Value) -> CoreResult<Value> {
        self.recover_orphaned_runs()?;
        let task_id = task_id(args);
        let run_id = id("run");
        let task;
        {
            let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("任务启动", e))?;
            let (data, status): (String, String) = tx
                .query_row(
                    "SELECT data,status FROM tasks WHERE id=?1",
                    [task_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|e| err("任务启动", e))?;
            if status == "running" {
                return Err("任务已在执行".into());
            }
            if status == "paused" {
                return Err("任务已暂停，请先恢复".into());
            }
            if status == "cancelled" {
                return Err("任务已取消，请先显式恢复".into());
            }
            let active: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM task_runs WHERE task_id=?1 AND state='running'",
                    [task_id],
                    |r| r.get(0),
                )
                .map_err(|e| err("任务并发检查", e))?;
            if active > 0 {
                return Err("该任务仍有活动运行，不能启动第二次".into());
            }
            task = serde_json::from_str::<Value>(&data).map_err(|e| err("任务JSON", e))?;
            if task["executionMode"]=="legacy-fidelity-gated" {return Err("旧任务尚未通过忠实兼容检查，不能用通用检索器替代执行".into());}
            tx.execute("UPDATE tasks SET status='running' WHERE id=?1", [task_id])
                .map_err(|e| err("任务启动", e))?;
            tx.execute("INSERT INTO task_runs(id,task_id,state,data,started_at) VALUES(?1,?2,'running',?3,?4)",params![run_id,task_id,json!({"ownerPid":std::process::id()}).to_string(),now()]).map_err(|e|err("任务启动",e))?;
            tx.commit().map_err(|e| err("任务启动", e))?;
        }
        let mut request = task.clone();
        request["runId"] = json!(run_id);
        let outcome = self.discovery_search(&request);
        let result = match outcome {
            Ok(v) => v,
            Err(e) => json!({"runId":run_id,"error":e,"state":"failed"}),
        };
        self.finish_task_run(task_id, &run_id, result)
    }
    pub(crate) fn finish_task_run(
        &self,
        task_id: &str,
        run_id: &str,
        result: Value,
    ) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("任务结果", e))?;
        let stored_status: String = tx
            .query_row("SELECT status FROM tasks WHERE id=?1", [task_id], |r| {
                r.get(0)
            })
            .map_err(|e| err("任务结果状态", e))?;
        let state = if stored_status == "paused" {
            "paused"
        } else if stored_status == "cancelled" || result["state"] == "cancelled" {
            "cancelled"
        } else if result.get("error").is_some() || result["state"] == "failed" {
            "failed"
        } else if result["partialCoverage"] == true {
            "partial"
        } else {
            "completed"
        };
        tx.execute(
            "UPDATE task_runs SET state=?1,data=?2,completed_at=?3 WHERE id=?4",
            params![state, result.to_string(), now(), run_id],
        )
        .map_err(|e| err("任务结果", e))?;
        tx.execute(
            "UPDATE tasks SET status=?1 WHERE id=?2",
            params![
                if matches!(state, "cancelled" | "paused") {
                    state
                } else {
                    "ready"
                },
                task_id
            ],
        )
        .map_err(|e| err("任务结果", e))?;
        tx.commit().map_err(|e| err("任务结果", e))?;
        Ok(json!({"runId":run_id,"taskId":task_id,"state":state,"result":result}))
    }
    pub(crate) fn recover_orphaned_runs(&self) -> CoreResult<()> {
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let records = {
            let mut stmt = db
                .prepare("SELECT id,task_id,data FROM task_runs WHERE state='running'")
                .map_err(|e| err("任务恢复", e))?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| err("任务恢复", e))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| err("任务恢复", e))?
        };
        if records.is_empty(){
            let discoveries:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM discovery_runs WHERE state='running')",[],|r|r.get(0)).map_err(|e|err("检索恢复检查",e))?;
            if !discoveries{return Ok(());}
        }
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("任务恢复", e))?;
        for (run_id, task_id, data) in records {
            let mut result: Value = serde_json::from_str(&data).unwrap_or(json!({}));
            let pid = result["ownerPid"]
                .as_u64()
                .and_then(|p| u32::try_from(p).ok());
            if pid.map(process_alive).unwrap_or(false) {
                continue;
            }
            result["recoveryReason"] =
                json!("执行进程已经退出或旧运行缺少进程标识；保留历史，等待人工重试");
            tx.execute(
                "UPDATE task_runs SET state='interrupted',data=?1,completed_at=?2 WHERE id=?3",
                params![result.to_string(), now(), run_id],
            )
            .map_err(|e| err("任务恢复", e))?;
            tx.execute(
                "UPDATE tasks SET status='ready' WHERE id=?1 AND status='running'",
                [task_id],
            )
            .map_err(|e| err("任务恢复", e))?;
        }
        let orphaned_discoveries = {
            let mut stmt = tx.prepare("SELECT id,data FROM discovery_runs WHERE state='running'").map_err(|e|err("检索恢复",e))?;
            let rows = stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(|e|err("检索恢复",e))?;
            rows.collect::<Result<Vec<_>,_>>().map_err(|e|err("检索恢复",e))?
        };
        for (run_id, data) in orphaned_discoveries {
            let mut result: Value = serde_json::from_str(&data).unwrap_or(json!({}));
            let alive = result["ownerPid"].as_u64().and_then(|p|u32::try_from(p).ok()).map(process_alive).unwrap_or(false);
            if alive { continue; }
            result["state"] = json!("interrupted");
            result["recoveryReason"] = json!("执行进程已经退出；保留进度，请手动重试");
            tx.execute("UPDATE discovery_runs SET state='interrupted',data=?1,updated_at=?2 WHERE id=?3",params![result.to_string(),now(),run_id]).map_err(|e|err("检索恢复",e))?;
        }
        tx.commit().map_err(|e| err("任务恢复", e))?;
        Ok(())
    }
    pub(crate) fn task_history(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut stmt=db.prepare("SELECT id,task_id,state,data,started_at,completed_at FROM task_runs WHERE ?1='' OR task_id=?1 ORDER BY started_at DESC LIMIT 100").map_err(|e|err("任务历史",e))?;
        let rows=stmt.query_map([task_id(args)],|r|{let s:String=r.get(3)?;Ok(json!({"id":r.get::<_,String>(0)?,"taskId":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,"result":serde_json::from_str::<Value>(&s).unwrap_or(Value::Null),"startedAt":r.get::<_,String>(4)?,"completedAt":r.get::<_,Option<String>>(5)?}))}).map_err(|e|err("任务历史",e))?;
        let items = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| err("任务历史", e))?;
        Ok(json!({"items":items}))
    }
    pub(crate) fn report(&self, args: &Value) -> CoreResult<Value> {
        if !text(args, "runId").is_empty() {
            let run_id=safe_id(text(args, "runId"))?;
            let records: Vec<String>={
                let db=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?;
                let mut statement=db.prepare("SELECT data FROM discovery_runs WHERE id=?1 UNION ALL SELECT data FROM task_runs WHERE id=?1").map_err(|e|err("历史报告记录",e))?;
                let rows=statement.query_map([run_id],|row|row.get::<_,String>(0)).map_err(|e|err("历史报告记录",e))?;
                rows.collect::<Result<Vec<_>,_>>().map_err(|e|err("历史报告记录",e))?
            };
            let mut stored_path=None;
            for data in records {
                let record:Value=serde_json::from_str(&data).map_err(|e|err("历史报告记录",e))?;
                if let Some(saved)=record["reportPath"].as_str().filter(|path|!path.trim().is_empty()) {
                    let path=std::path::PathBuf::from(saved);
                    if path.extension().and_then(|extension|extension.to_str())!=Some("md") { return Err("历史报告记录的文件类型无效，未读取其他文件。".into()); }
                    stored_path=Some(path);
                    break;
                }
            }
            // Older records without a saved path retain the original workspace lookup.
            let path=stored_path.unwrap_or_else(||self.paths.reports_dir.join(format!("{run_id}.md")));
            return Ok(
                json!({"path":path,"content":fs::read_to_string(&path).map_err(|e|err("检索报告",e))?}),
            );
        }
        let paper_id = text(args, "paperId");
        let paper = self.paper(paper_id)?;
        let mineru = self.mineru_read(&json!({"paperId":paper_id,"attachmentKey":text(args,"attachmentKey"),"includeMarkdown":false}))?;
        let notes = self.notes(paper_id)?;
        let mut outline = format!(
            "# {}：组会汇报资料\n\nDOI：{}\n\n来源附件：{}（{}）\n\n解析缓存：{}\n\n解析状态：{}\n\n",
            text(&paper, "title"),
            text(&paper, "doi"),
            text(&mineru["attachment"], "title"),
            text(&mineru, "attachmentKey"),
            text(&mineru, "path"),
            text(&mineru, "verification")
        );
        outline.push_str("## 原文章节与页码\n\n");
        for s in mineru["sections"].as_array().into_iter().flatten() {
            outline.push_str(&format!(
                "- {}；解析页码 {}。\n",
                text(s, "heading"),
                s["parserPage"]
                    .as_i64()
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "未映射".into())
            ));
        }
        outline.push_str("\n## 个人笔记\n\n");
        for n in notes["items"].as_array().into_iter().flatten() {
            outline.push_str(&format!(
                "### {}\n\n{}\n\n",
                text(n, "title"),
                text(n, "content")
            ));
        }
        outline.push_str("\n本文件是可追溯的资料提纲。研究问题、公式、结果与局限需在 Agent 或人工阅读后填写；未把原文章节目录冒充完成的文献分析。\n");
        let path = self
            .output_directory("general")?
            .join(format!("{}.md", id("journal-club")));
        fs::write(&path, &outline).map_err(|e| err("汇报资料", e))?;
        Ok(json!({"path":path,"content":outline,"status":"source-outline","paperId":paper_id}))
    }
}
pub(crate) fn safe_id(s: &str) -> CoreResult<&str> {
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        Err("报告标识无效".into())
    } else {
        Ok(s)
    }
}
fn task_id(v: &Value) -> &str {
    if text(v, "taskId").is_empty() {
        text(v, "id")
    } else {
        text(v, "taskId")
    }
}
#[cfg(windows)]
pub(crate) fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError},
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return GetLastError() != 87;
        }
        let mut exit_code = 0;
        let ok = GetExitCodeProcess(handle, &mut exit_code);
        CloseHandle(handle);
        ok == 0 || exit_code == 259
    }
}
#[cfg(not(windows))]
pub(crate) fn process_alive(pid: u32) -> bool {
    std::path::PathBuf::from(format!("/proc/{pid}")).exists()
}
pub(crate) fn openalex_paper(v: &Value) -> Value {
    let authors = v["authorships"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["author"]["display_name"].as_str())
        .collect::<Vec<_>>();
    let abstract_text = if let Some(words) = v["abstract_inverted_index"].as_object() {
        let mut positions = Vec::new();
        for (word, indexes) in words {
            for i in indexes
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
            {
                positions.push((i, word.clone()));
            }
        }
        positions.sort_by_key(|p| p.0);
        positions
            .into_iter()
            .map(|p| p.1)
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        String::new()
    };
    json!({"title":v["display_name"].as_str().unwrap_or(""),"doi":v["doi"].as_str().unwrap_or(""),"abstract":abstract_text,"authors":authors,"year":v["publication_year"],"venue":v["primary_location"]["source"]["display_name"].as_str().unwrap_or(""),"openalexId":v["id"],"collections":[],"source":"OpenAlex","citationCount":v["cited_by_count"],"citationStatus":"fetched","citationUpdatedAt":now()})
}
/// Crossref abstracts arrive as JATS markup (`<jats:p>…`); only their text is kept.
fn plain_text(markup: &str) -> String {
    let mut out = String::with_capacity(markup.len());
    let mut inside = false;
    for c in markup.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => {
                inside = false;
                out.push(' ');
            }
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub(crate) fn crossref_paper(v: &Value) -> Value {
    let authors = v["author"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            format!("{} {}", text(a, "given"), text(a, "family"))
                .trim()
                .to_string()
        })
        .collect::<Vec<_>>();
    let year = v["published"]["date-parts"][0][0]
        .as_i64()
        .or_else(|| v["issued"]["date-parts"][0][0].as_i64());
    json!({"title":v["title"][0].as_str().unwrap_or(""),"doi":v["DOI"].as_str().unwrap_or(""),"abstract":plain_text(v["abstract"].as_str().unwrap_or("")),"authors":authors,"year":year,"venue":v["container-title"][0].as_str().unwrap_or(""),"collections":[],"source":"Crossref","citationCount":v["is-referenced-by-count"],"citationStatus":"fetched","citationUpdatedAt":now()})
}

#[cfg(test)]
mod network_tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    #[test]
    fn http_200_invalid_json_is_a_recorded_failure_not_an_empty_source() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let peer = thread::spawn(move || {
            let deadline = Instant::now() + Wait::from_secs(3);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Wait::from_millis(10))
                    }
                    Err(error) => panic!("Local test peer did not receive the request: {error}"),
                }
            };
            // On Windows an accepted socket can inherit the listener's nonblocking mode.
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(Wait::from_secs(3))).unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while request.len() < 8192 {
                let count = stream.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|v| v == b"\r\n\r\n") {
                    break;
                }
            }
            let body = b"invalid-json-test-response";
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
            stream.write_all(body).unwrap();
            request
        });
        let temp = tempfile::tempdir().unwrap();
        let mut core = Core::open(temp.path()).unwrap();
        core.http = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap();
        let result = core.public_get(
            "Local test peer",
            &format!("http://{address}/invalid-json"),
            "invalid-json-fixture",
            "local-peer-run",
        );
        assert!(result.unwrap_err().contains("JSON解析失败"));
        let request = peer.join().unwrap();
        assert!(request.starts_with(b"GET /invalid-json HTTP/1.1"));
        let db = core.db.lock().unwrap();
        let(status,http_status,count,error):(String,i64,Option<i64>,String)=db.query_row("SELECT status,http_status,count,error FROM source_attempts WHERE run_id='local-peer-run'",[],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).unwrap();
        assert_eq!(status, "parse_error");
        assert_eq!(http_status, 200);
        assert_eq!(count, None);
        assert!(error.contains("JSON解析失败"));
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM source_attempts WHERE run_id='local-peer-run'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
}
