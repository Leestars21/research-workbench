use super::scoring::normalized_doi;
use super::{review, scoring, workflow};
use crate::{err, hash, id, now, text, Core, CoreResult};
use chrono::{Datelike, Duration, Utc};
use regex::Regex;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

const STAGES: [&str; 6] = [
    "准备资料",
    "检索文献",
    "去重与筛选",
    "模型候选分析",
    "全文精读",
    "生成报告",
];

/// The old help-only scope failed before ModelRun registration. Recover this exact
/// frozen request while keeping generic missing identities and all active runs blocked.
fn legacy_help_identity_failure(run: &Value, workspace_id: &str) -> bool {
    let request = &run["generationRequest"];
    let scope = &request["businessTools"];
    run["review"]["status"] == "failed" && run["review"]["category"] == "config"
        && run["review"]["message"] == "业务工具范围、任务身份或调用预算无效。任务尚未发送。"
        && request["generationPrepared"] == true && request["preparedWorkspaceId"] == workspace_id
        && request["route"]["kind"] == "agent"
        && scope["formatVersion"] == 1 && scope["workspaceId"] == workspace_id
        && scope["toolIds"] == json!(["business.help.read"])
        && scope["allowNetwork"] == false && scope["maxCalls"] == 6
        && scope["origin"]["module"] == "research" && text(&scope["origin"],"objectId").is_empty()
        && text(&scope["origin"],"projectId").is_empty()
        && request["origin"]["module"] == "research"
        && (text(&request["origin"],"objectId").is_empty() || request["origin"]["objectId"] == run["runId"])
        && text(&request["origin"],"projectId").is_empty()
}
fn push_warning(run: &mut Value, message: impl Into<String>) {
    run["warnings"]
        .as_array_mut()
        .unwrap()
        .push(json!(message.into()));
}
fn stage(run: &mut Value, index: usize, state: &str) {
    run["stage"] = json!(STAGES[index]);
    run["stageIndex"] = json!(index);
    run["steps"][index]["status"] = json!(state);
    run["updatedAt"] = json!(now());
}

fn latest_reads(run: &Value) -> Vec<&Value> {
    let reads = run["reads"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    reads
        .iter()
        .enumerate()
        .filter(|(index, read)| {
            !reads
                .iter()
                .skip(index + 1)
                .any(|later| later["paperId"] == read["paperId"])
        })
        .map(|(_, read)| read)
        .collect()
}

fn matches_reading_source(read: &Value, paper: &Value) -> bool {
    if read["paperId"] != paper["id"] {
        return false;
    }
    let source = &paper["readingSource"];
    if !source.is_object() {
        return true;
    }
    let expected_hash = text(source, "contentSha256");
    read["sourcePaperId"] == source["paperId"]
        && (text(source, "attachmentKey").is_empty()
            || read["attachmentKey"] == source["attachmentKey"])
        && (expected_hash.is_empty()
            || text(&read["sourceSnapshot"], "contentSha256") == expected_hash)
}

pub(super) fn diary_snapshot(path: &str) -> Value {
    if path.trim().is_empty() {
        return json!({"available":true,"disabled":true,"records":[],"unresolvedEntries":[]});
    }
    let chosen = Path::new(path);
    let raw = match fs::read(chosen) {
        Ok(raw) if raw.len() <= 10 * 1024 * 1024 => raw,
        Ok(_) => return json!({"path":path,"available":false,"error":"阅读日记超过10MB"}),
        Err(error) => return json!({"path":path,"available":false,"error":error.to_string()}),
    };
    let body = match std::str::from_utf8(raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&raw)) {
        Ok(body) => body,
        Err(_) => return json!({"path":path,"available":false,"error":"阅读日记不是UTF-8文本"}),
    };
    let header = Regex::new(r"(?i)^#{1,2}\s+paper(?:_?(?:\d+|little))\s*$").unwrap();
    let words = Regex::new(r"[A-Za-z][A-Za-z'-]*").unwrap();
    let doi = Regex::new(r"(?i)10\.\d{4,9}/[-._;()/:A-Z0-9]+").unwrap();
    let lines = body.lines().collect::<Vec<_>>();
    let starts = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| header.is_match(line))
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let mut records = Vec::new();
    let mut unresolved = Vec::new();
    for (index, start) in starts.iter().enumerate() {
        let end = starts.get(index + 1).copied().unwrap_or(lines.len());
        let mut found = None;
        for (offset, line) in lines
            .iter()
            .enumerate()
            .take(end.min(start + 18))
            .skip(start + 1)
        {
            let plain = line.trim().trim_start_matches('#').trim().replace("**", "");
            let plain = plain.trim_matches(['`', ' ', '\t']);
            let chinese = plain
                .chars()
                .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
                .count();
            let candidate = (!plain.is_empty()
                && !plain.starts_with(['!', '|', '>', '-', '$'])
                && !plain.starts_with("http")
                && plain.chars().count() <= 300
                && !plain.ends_with(['。', ':'])
                && ((words.find_iter(plain).count() >= 4 && !plain.ends_with('.'))
                    || (chinese >= 12 && plain.chars().count() <= 100)))
                .then(|| plain.to_string());
            if let Some(name) = candidate.filter(|name| !name.is_empty()) {
                found = Some((offset, name));
                break;
            }
        }
        if let Some((line, name)) = found {
            let matched = lines
                .iter()
                .take(end.min(line + 7))
                .skip(line + 1)
                .filter(|line| {
                    line.trim().to_lowercase().starts_with("doi")
                        || line.trim().starts_with("https://doi.org/")
                        || line.trim().starts_with("http://doi.org/")
                })
                .find_map(|line| {
                    doi.find(line).map(|value| {
                        normalized_doi(value.as_str())
                            .trim_end_matches(['.', ',', ';'])
                            .to_string()
                    })
                })
                .unwrap_or_default();
            records.push(json!({"entry":lines[*start].trim_start_matches('#').trim(),"line":line+1,"title":name,"doi":matched}));
        } else {
            unresolved.push(json!({"entry":lines[*start],"line":start+1}));
        }
    }
    json!({"path":path,"available":true,"sha256":hash(&raw),"records":records,"unresolvedEntries":unresolved,"recordedDoesNotMeanRead":true})
}

fn decision_snapshot(root: &str, seed_doi: &str) -> Value {
    if root.is_empty() {
        return json!({"complete":true,"disabled":true,"items":[],"seedReported":null});
    }
    let path = Path::new(root).join("data/runtime/literature_registry.sqlite");
    let result = (|| -> CoreResult<Value> {
        let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| err("历史决定只读连接", e))?;
        db.execute_batch("PRAGMA query_only=ON;")
            .map_err(|e| err("历史决定只读连接", e))?;
        let mut stmt=db.prepare("SELECT p.canonical_doi,p.title,p.first_author_family,p.year,lower(d.user_label) FROM user_decisions d JOIN papers p ON p.paper_id=d.paper_id WHERE lower(d.user_label) IN ('skip','skipped','import','imported')").map_err(|e|err("历史用户决定",e))?;
        let rows=stmt.query_map([],|r|Ok(json!({"doi":r.get::<_,Option<String>>(0)?.unwrap_or_default(),"title":r.get::<_,Option<String>>(1)?.unwrap_or_default(),"firstAuthorFamily":r.get::<_,Option<String>>(2)?.unwrap_or_default(),"year":r.get::<_,Option<i64>>(3)?,"label":if r.get::<_,String>(4)?.starts_with("skip"){"skip"}else{"import"}}))).map_err(|e|err("历史用户决定",e))?;
        let items = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| err("历史用户决定", e))?;
        let mut seed_reported = false;
        if !seed_doi.is_empty() {
            let mut seed=db.prepare("SELECT DISTINCT s.run_id,s.report_path FROM screening_results r JOIN papers p ON p.paper_id=r.paper_id JOIN screening_runs s ON s.run_id=r.run_id WHERE p.canonical_doi=?1 AND r.matched_keywords_json LIKE '%\"seed\": true%'").map_err(|e|err("种子历史只读检查",e))?;
            let rows = seed
                .query_map([normalized_doi(seed_doi)], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .map_err(|e| err("种子历史只读检查", e))?;
            let canonical_root = Path::new(root)
                .canonicalize()
                .map_err(|e| err("来源目录", e))?;
            for row in rows {
                let (run_id, stored) = row.map_err(|e| err("种子历史只读检查", e))?;
                let Some(stored) = stored else {
                    continue;
                };
                let chosen = PathBuf::from(&stored);
                let chosen = if chosen.is_absolute() {
                    chosen
                } else {
                    canonical_root.join(chosen)
                };
                let Ok(actual) = chosen.canonicalize() else {
                    continue;
                };
                if !actual.starts_with(&canonical_root) {
                    continue;
                }
                if let Ok(report) = fs::read_to_string(actual) {
                    if report.contains(&run_id)
                        && report.lines().any(|line| line.starts_with("- XS1."))
                    {
                        seed_reported = true;
                        break;
                    }
                }
            }
        }
        Ok(
            json!({"path":path,"complete":true,"items":items,"seedReported":seed_reported,"readOnly":true,"checkedAt":now()}),
        )
    })();
    result.unwrap_or_else(|message|json!({"path":path,"complete":false,"items":[],"error":message,"readOnly":true,"seedReported":null}))
}

fn queries_for_window(role: &Value, window: usize) -> Vec<Value> {
    let mut queries = Vec::new();
    let mut seen = HashSet::new();
    for group in role["queryGroups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|group| group["enabled"] == true)
    {
        for source in ["OpenAlex", "Crossref"] {
            let required = group["minimumQueries"][source].as_u64().unwrap_or(1) as usize;
            let terms = group["terms"].as_array().unwrap();
            for offset in 0..required.min(terms.len()) {
                let index = (offset + window * required) % terms.len();
                let query = terms[index].as_str().unwrap();
                if seen.insert((source, query.to_lowercase())) {
                    queries.push(json!({"source":source,"query":query,"groupId":group["id"],"groupLabel":group["label"],"weight":group["weight"],"windowIndex":window,"windowDays":role["lookbackDays"][window]}));
                }
            }
        }
    }
    if window == 0 {
        for exception in role["earlyPaperExceptions"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let query = if text(exception, "title").is_empty() {
                text(exception, "doi")
            } else {
                text(exception, "title")
            };
            for source in ["OpenAlex", "Crossref"] {
                if seen.insert((source, query.to_lowercase())) {
                    queries.push(json!({"source":source,"query":query,"groupId":"early-method-reference","groupLabel":"明确配置的早期方法论文例外","weight":1.0,"windowIndex":window,"windowDays":36525,"earlyPaperException":true,"exceptionReason":exception["reason"]}));
                }
            }
        }
    }
    queries
}

fn search_url_snapshot(run: &Value, query: &Value, rows: usize) -> CoreResult<String> {
    let source = text(query, "source");
    let mut url = url::Url::parse(text(&run["sourceEndpoints"], source))
        .map_err(|_| "本次任务保存的来源地址无效".to_string())?;
    let date = chrono::NaiveDate::parse_from_str(text(run, "currentDate"), "%Y-%m-%d")
        .map_err(|_| "本次任务保存的检索日期无效".to_string())?;
    let from = if query["earlyPaperException"] == true {
        date - Duration::days(36525)
    } else {
        workflow::cutoff(
            &run["configSnapshot"],
            date,
            query["windowDays"].as_i64().unwrap_or(365),
        )
    }
    .to_string();
    if source == "OpenAlex" {
        url.query_pairs_mut()
            .append_pair("search", text(query, "query"))
            .append_pair(
                "filter",
                &format!("from_publication_date:{from},to_publication_date:{date}"),
            )
            .append_pair("per-page", &rows.to_string());
    } else {
        url.query_pairs_mut()
            .append_pair("query.bibliographic", text(query, "query"))
            .append_pair(
                "filter",
                &format!("from-pub-date:{from},until-pub-date:{date}"),
            )
            .append_pair("rows", &rows.to_string());
    }
    Ok(url.to_string())
}

pub(super) fn report(run: &Value) -> String {
    let role = &run["configSnapshot"];
    let mut output=format!("# {}文献调研\n\n研究问题：{}\n\n角色配置版本：{}。本次检索于 {} 开始，已执行 {} 次公开来源查询。\n\n",text(role,"name"),text(run,"query"),role["configVersion"],text(run,"startedAt"),run["completedSources"]);
    if run["state"] == "partial" {
        output.push_str("任务状态：本次调研部分完成，章节、推荐核验和覆盖缺口保留。\n\n");
    }
    output.push_str("## 本轮候选\n\n");
    for paper in run["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["selected"] == true)
    {
        output.push_str(&format!(
            "### {}. {}\n\n{}，{}。\n\n推荐依据：{}。\n\n",
            text(paper, "selectionLabel"),
            text(paper, "title"),
            text(paper, "venue"),
            paper["year"],
            text(paper, "screeningReason")
        ));
        if !text(paper, "doi").is_empty() {
            output.push_str(&format!(
                "论文链接：[DOI](https://doi.org/{})\n\n",
                text(paper, "doi")
            ));
        }
        let info = &paper["journalInfo"];
        for (field, label) in [
            ("officialUrl", "期刊官网"),
            ("ablesciUrl", "ablesci期刊信息"),
        ] {
            if !text(info, field).is_empty() {
                output.push_str(&format!("[{label}]({})\n\n", text(info, field)));
            }
        }
        let metric = &paper["ifDecision"];
        if metric["value"].is_number() {
            output.push_str(&format!(
                "JIF：{}（{}年，{}）。\n\n",
                metric["value"],
                metric["year"],
                text(metric, "sourceUrl")
            ));
        } else {
            output.push_str(if metric["verificationStatus"] == "not-applicable" {
                "JIF：不适用于此文献类型。\n\n"
            } else {
                "JIF：尚未核实。\n\n"
            });
        }
    }
    if run["quota"]["selected"] == 0 {
        output.push_str("当前没有通过完整身份核对与角色筛选的新候选。\n\n");
    }
    if run["review"]["status"] == "completed" {
        // Structured model reports are added once by write_outputs before these saved records.
        if !run["review"]["deliverableSections"].is_object() {
            output.push_str("## 模型候选分析\n\n");
            output.push_str(text(&run["review"], "text"));
            output.push_str("\n\n");
        }
        if run["review"]["staleAfterLibraryRefresh"] == true
            || run["review"]["recommendationPolicyErrors"]
                .as_array()
                .is_some_and(|errors| !errors.is_empty())
        {
            output.push_str("推荐和主讲原文仍待库存或身份校验，保留在运行原始记录中，未作为本报告的新推荐。\n\n");
        }
    }
    output.push_str("## 全文阅读\n\n");
    if role["maxReadingTasks"] == 0 && run["reads"].as_array().is_some_and(Vec::is_empty) {
        output.push_str("本次未安排全文阅读。\n\n");
    }
    for read in latest_reads(run) {
        output.push_str(&format!("### {}\n\n", text(read, "title")));
        if !text(read, "noteSaveError").is_empty() {
            output.push_str(&format!("{}\n\n", text(read, "noteSaveError")));
        }
        if read["status"] == "completed" {
            if read["truncated"] == true {
                output.push_str("本次只覆盖了部分正文，尚未读取的页或内容保留为缺口。\n\n");
            }
            output.push_str(text(read, "text"));
            output.push_str("\n\n");
        } else {
            output.push_str(&format!("{}\n\n", text(read, "message")));
            if !text(read, "text").is_empty() {
                output.push_str("以下为该次未完成阅读已返回的部分内容：\n\n");
                output.push_str(text(read, "text"));
                output.push_str("\n\n");
            }
        }
    }
    output.push_str("## 覆盖与待核查\n\n");
    for warning in run["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if run["review"]["status"] == "completed"
            && warning == "模型候选分析未完成，已有检索与筛选结果保留"
        {
            output.push_str("- 历史候选分析记录：此前分析未完成；本次分析已返回，原失败记录保留。\n");
        } else {
            output.push_str(&format!("- {warning}\n"));
        }
    }
    for gap in run["quota"]["missing"].as_array().into_iter().flatten() {
        output.push_str(&format!(
            "- {}目标{}篇，实际{}篇；未以其他轨道或低适配候选补足。\n",
            text(gap, "grade"),
            gap["required"],
            gap["actual"]
        ));
    }
    output.push_str("\n筛选分数来自题名和摘要。全文阅读仅以实际提供并发送的正文为依据；等待全文和失败记录保留。本次结果保存于工作站，没有变更Zotero、原调研资料或暂停的定时任务。\n");
    output
}

impl Core {
    pub(super) fn role_run(&self, args: &Value) -> CoreResult<Value> {
        let run = self.discovery_status(args)?;
        if run["mode"] != "role" {
            return Err("此记录不是角色调研任务".into());
        }
        Ok(run)
    }
    fn claim_role_run(&self, args: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| err("调研任务锁", e))?;
        let (data, state): (String, String) = tx
            .query_row(
                "SELECT data,state FROM discovery_runs WHERE id=?1",
                [text(args, "runId")],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| err("调研任务锁", e))?;
        let mut run: Value = serde_json::from_str(&data).map_err(|e| err("调研任务记录", e))?;
        if run["mode"] != "role" || state != "waiting" {
            return Err("调研任务已取消、结束或正在执行，请等待当前步骤结束".into());
        }
        run["state"] = json!("running");
        run["ownerPid"] = json!(std::process::id());
        tx.execute(
            "UPDATE discovery_runs SET state='running',data=?1,updated_at=?2 WHERE id=?3",
            params![run.to_string(), now(), text(args, "runId")],
        )
        .map_err(|e| err("调研任务锁", e))?;
        tx.commit().map_err(|e| err("调研任务锁", e))?;
        Ok(run)
    }

    pub(super) fn role_bind_generation(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.role_run(args)?;
        if run["generationRequest"].is_object() {
            return Err("这个任务已经固定模型请求参数，请保留原参数继续或新建任务".into());
        }
        let request = &args["generationRequest"];
        if !request.is_object() || !matches!(text(&request["route"], "kind"), "agent" | "provider")
        {
            return Err("请先选择并准备这个阅读步骤的模型路线".into());
        }
        run["generationRequest"] = request.clone();
        run["route"] = request["route"].clone();
        run["generation"] = json!({});
        for key in ["model", "reasoningEffort", "temperature", "maxOutputTokens"] {
            if let Some(value) = request.get(key) {
                run["generation"][key] = value.clone();
            }
        }
        let agent = text(&request["route"], "agentKind");
        let agent = if agent.is_empty() { "codex" } else { agent };
        run["roleGeneration"] = if request["route"]["kind"] == "agent" {
            run["configSnapshot"]["generationByAgent"][agent]
                .as_object()
                .map(|_| run["configSnapshot"]["generationByAgent"][agent].clone())
                .unwrap_or_else(|| {
                    if agent == "codex" {
                        run["configSnapshot"]["generation"].clone()
                    } else {
                        Value::Null
                    }
                })
        } else {
            Value::Null
        };
        run["generationBoundAt"] = json!(now());
        run["generationBoundBy"] = json!("user-requested-reading-follow-up");
        self.save_role_run(&run)?;
        Ok(run)
    }

    pub(super) fn role_run_resume(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.role_run(args)?;
        let pid = run["ownerPid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok());
        let owner_alive = pid.map(crate::discovery::process_alive).unwrap_or(false);
        let pending_model = run["review"]["status"] == "generating"
            || run["reads"]
                .as_array()
                .unwrap()
                .iter()
                .any(|read| read["status"] == "generating");
        if run["state"] == "running" || (pending_model && owner_alive) {
            return Err("原执行步骤尚未确认结束，请先等待或停止；未重复发送模型请求".into());
        }
        if !matches!(text(&run, "state"), "cancelled" | "interrupted" | "waiting") {
            return Err("本次调研已经结束，可以另建任务；原结果保留".into());
        }
        if run["review"]["status"] == "generating" {
            run["review"]["status"] = json!("interrupted");
            run["steps"][3]["status"] = json!("interrupted");
            run["review"]["message"] =
                json!("原进程已退出，模型结果未确认；本次继续不重复发送该候选分析");
            run["next"] = json!("read");
            push_warning(
                &mut run,
                "此前候选模型分析中断，结果未确认，本次没有自动重发",
            );
        }
        for read in run["reads"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .filter(|read| read["status"] == "generating")
        {
            read["status"] = json!("interrupted");
            read["message"] =
                json!("原进程已退出，全文回答未确认；保留尝试记录，需要人工选择才可重试");
        }
        run["state"] = json!("waiting");
        run["ownerPid"] = json!(std::process::id());
        run["resumedAt"] = json!(now());
        self.db
            .lock()
            .map_err(|_| "SQLite锁失效".to_string())?
            .execute(
                "UPDATE discovery_runs SET state='waiting',data=?1,updated_at=?2 WHERE id=?3",
                params![run.to_string(), now(), text(args, "runId")],
            )
            .map_err(|e| err("继续调研任务", e))?;
        Ok(run)
    }

    pub(super) fn role_run_start(&self, args: &Value) -> CoreResult<Value> {
        let mut request = args.clone();
        if text(&request, "runId").is_empty() {
            request["runId"] = json!(id("role-discovery"));
        }
        let args = &request;
        let preview = self.role_run_preview(args)?;
        if preview["canStart"] != true {
            return Err(format!(
                "本次必需调研资料未完整读取，请先修复配置：{}",
                preview["configurationSnapshot"]["missingRequiredInputs"]
            ));
        }
        let expected = text(args, "expectedConfigurationFingerprint");
        if !expected.is_empty()
            && expected != text(&preview["configurationSnapshot"], "fingerprint")
        {
            return Err("调研角色、资料或执行配置在预览后发生变化，请重新预览；未创建任务".into());
        }
        let role = preview["role"].clone();
        let saved_version = preview["configurationSnapshot"]["roleVersion"].clone();
        let run_id = if text(args, "runId").is_empty() {
            id("role-discovery")
        } else {
            crate::discovery::safe_id(text(args, "runId"))?.into()
        };
        let journal_result = self.call("journal.list", json!({}));
        let journals = json!(journal_result
            .as_ref()
            .ok()
            .and_then(|v| v["items"].as_array())
            .cloned()
            .unwrap_or_default());
        let question = if text(args, "question").trim().is_empty() {
            text(&role, "question")
        } else {
            text(args, "question")
        };
        let steps = STAGES
            .iter()
            .map(|name| json!({"label":name,"status":"pending"}))
            .collect::<Vec<_>>();
        let initial_queries = queries_for_window(&role, 0);
        let run = json!({"runId":run_id,"mode":"role","state":"waiting","query":question,"roleId":role["id"],"roleName":role["name"],"configVersion":role["configVersion"],"configSnapshot":role,"savedConfigVersion":saved_version,"temporaryOverrides":args["overrides"].is_object(),"configFingerprint":hash(role.to_string().as_bytes()),"journalRecords":journals,"journalFingerprint":hash(journals.to_string().as_bytes()),"generation":args["generation"],"route":args["route"],"roleGeneration":role["generation"],"ownerPid":std::process::id(),"startedAt":now(),"currentYear":Utc::now().year(),"stage":STAGES[0],"stageIndex":0,"steps":steps,"warnings":[],"items":[],"reads":[],"review":{"status":"pending"},"sources":[],"completedSources":0,"windowIndex":0,"queryIndex":0,"queries":initial_queries,"totalSources":initial_queries.len(),"next":"prepare","partialCoverage":false,"quota":{"selected":0,"targetsMet":false,"missing":[]},"sourceWorkspaceModified":false,"zoteroImported":false,"schedulesChanged":false});
        let mut run = run;
        run["configurationSnapshot"] = preview["configurationSnapshot"].clone();
        let as_of = chrono::NaiveDate::parse_from_str(
            text(&preview["configurationSnapshot"]["window"], "until"),
            "%Y-%m-%d",
        )
        .map_err(|_| "预览检索日期无效".to_string())?;
        run["currentDate"] = json!(as_of.to_string());
        run["currentYear"] = json!(as_of.year());
        run["dateTimeZone"] = json!("UTC");
        run["window"] = preview["configurationSnapshot"]["window"].clone();
        run["plannedOutputDirectory"] = preview["outputDirectory"].clone();
        run["sourceEndpoints"] = json!({"OpenAlex":self.scholarly_url("OpenAlex","works")?.to_string(),"Crossref":self.scholarly_url("Crossref","works")?.to_string()});
        run["journalRead"] = match journal_result {
            Ok(value) if value["items"].is_array() => {
                json!({"status":"completed","count":journals.as_array().unwrap().len()})
            }
            _ => {
                push_warning(
                    &mut run,
                    "本次期刊资料未完整读取，JIF与链接保持待核实；没有将未知指标记为零",
                );
                json!({"status":"unavailable"})
            }
        };
        run["generationRequest"] = args["generationRequest"].clone();
        if args["generationRequest"]["route"].is_object() {
            run["route"] = args["generationRequest"]["route"].clone();
        }
        let agent = text(&run["route"], "agentKind");
        let agent = if agent.is_empty() { "codex" } else { agent };
        run["roleGeneration"] = if run["route"]["kind"] == "agent" {
            if role["generationByAgent"][agent].is_object() {
                role["generationByAgent"][agent].clone()
            } else if agent == "codex" {
                role["generation"].clone()
            } else {
                Value::Null
            }
        } else {
            Value::Null
        };
        self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.execute("INSERT INTO discovery_runs(id,state,data,started_at,updated_at) VALUES(?1,'waiting',?2,?3,?3)",params![run_id,run.to_string(),now()]).map_err(|e|err("创建调研任务（标识不可重复）",e))?;
        Ok(run)
    }

    pub(super) fn role_run_prepare(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.claim_role_run(args)?;
        stage(&mut run, 0, "running");
        self.save_role_run(&run)?;
        let role = run["configSnapshot"].clone();
        self.role_current_library(&mut run);
        run["diarySnapshot"] = diary_snapshot(text(&role, "diaryPath"));
        if run["diarySnapshot"]["available"] != true {
            push_warning(
                &mut run,
                "阅读日记不可读，无法把候选计为已核对的新文献；请检查角色中的路径",
            );
        }
        if run["diarySnapshot"]["unresolvedEntries"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
        {
            push_warning(
                &mut run,
                "阅读日记有条目未能识别标题，已保留条目编号供身份核查",
            );
        }
        run["decisionSnapshot"] =
            decision_snapshot(text(&role, "sourceWorkspace"), text(&role["seed"], "doi"));
        run["historySnapshot"] = match self.role_history_snapshot(&run) {
            Ok(value) => value,
            Err(error) => json!({"complete":false,"items":[],"error":error,"readOnly":true}),
        };
        if run["decisionSnapshot"]["complete"] != true {
            push_warning(
                &mut run,
                "历史用户决定未完整读取，不能将未核对候选计入新文献配额",
            );
        }
        let mut resource_records = Vec::new();
        for resource in role["localResources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let p = Path::new(resource);
            resource_records.push(json!({"path":resource,"exists":p.exists(),"isDirectory":p.is_dir(),"kind":"reference-only","fullTextRead":false}));
        }
        run["resourceSnapshot"] = json!(resource_records);
        if text(&role, "track") == "extension" && run["decisionSnapshot"]["seedReported"].is_null()
        {
            push_warning(
                &mut run,
                "扩展种子论文的历史展示尚未确认，本轮不自动重复列为新候选",
            );
        }
        stage(&mut run, 0, "completed");
        stage(&mut run, 1, "pending");
        run["next"] = json!("search");
        run["state"] = json!("waiting");
        self.save_role_run(&run)?;
        Ok(run)
    }

    pub(super) fn role_run_step(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.claim_role_run(args)?;
        let role = run["configSnapshot"].clone();
        if run["next"] == "screen" {
            stage(&mut run, 2, "running");
            self.save_role_run(&run)?;
            let mut items = run["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| scoring::screen(p, &role, &run))
                .collect::<Vec<_>>();
            run["quota"] = scoring::select(&mut items, &role);
            run["items"] = json!(items);
            stage(&mut run, 2, "completed");
            let window = run["windowIndex"].as_u64().unwrap_or(0) as usize;
            if run["quota"]["targetsMet"] != true
                && window + 1 < role["lookbackDays"].as_array().unwrap().len()
                && run["completedSources"].as_u64().unwrap_or(0)
                    < role["maxSourceRequests"].as_u64().unwrap_or(80)
            {
                let next = queries_for_window(&role, window + 1);
                run["windowIndex"] = json!(window + 1);
                run["queryIndex"] = json!(0);
                run["queries"] = json!(next);
                run["totalSources"] =
                    json!(run["completedSources"].as_u64().unwrap_or(0) + next.len() as u64);
                run["next"] = json!("search");
                stage(&mut run, 1, "pending");
            } else {
                run["next"] = json!("review");
                stage(&mut run, 1, "completed");
            }
            run["state"] = json!("waiting");
            self.save_role_run(&run)?;
            return Ok(run);
        }
        if run["next"] != "search" {
            run["state"] = json!("waiting");
            self.save_role_run(&run)?;
            return Ok(run);
        }
        let index = run["queryIndex"].as_u64().unwrap_or(0) as usize;
        let queries = run["queries"].as_array().unwrap();
        if index >= queries.len()
            || run["completedSources"].as_u64().unwrap_or(0)
                >= role["maxSourceRequests"].as_u64().unwrap_or(80)
        {
            if index < queries.len() {
                push_warning(
                    &mut run,
                    "已达到本次来源查询预算，未执行的主题组与扩窗保留为覆盖缺口",
                );
                run["partialCoverage"] = json!(true);
            }
            run["next"] = json!("screen");
            run["state"] = json!("waiting");
            self.save_role_run(&run)?;
            return Ok(run);
        }
        let query = queries[index].clone();
        stage(&mut run, 1, "running");
        run["activeQuery"] = query["query"].clone();
        run["activeSource"] = query["source"].clone();
        self.save_role_run(&run)?;
        let source = text(&query, "source");
        let url = search_url_snapshot(
            &run,
            &query,
            role["perQuery"].as_u64().unwrap_or(25) as usize,
        )?;
        let result = self.public_get(source, &url, text(&query, "query"), text(&run, "runId"));
        let mut source_record = json!({"source":source,"query":query["query"],"groupId":query["groupId"],"windowDays":query["windowDays"],"requestUrl":url,"earlyPaperException":query["earlyPaperException"],"checkedAt":now(),"status":"failed","count":null});
        let mut items = run["items"].as_array().cloned().unwrap();
        match result {
            Ok(data) => {
                let values = if source == "OpenAlex" {
                    data["results"].as_array()
                } else {
                    data["message"]["items"].as_array()
                };
                if let Some(values) = values {
                    source_record["status"] = json!("ok");
                    source_record["count"] = json!(values.len());
                    self.attempt_count(
                        text(&run, "runId"),
                        source,
                        text(&query, "query"),
                        values.len(),
                    )?;
                    for raw in values {
                        let mut paper = if source == "OpenAlex" {
                            crate::discovery::openalex_paper(raw)
                        } else {
                            crate::discovery::crossref_paper(raw)
                        };
                        if text(&paper, "title").is_empty() {
                            continue;
                        }
                        paper["documentType"] = if source == "OpenAlex" {
                            raw["type"].clone()
                        } else {
                            raw["type"].clone()
                        };
                        paper["publicationDate"] = if source == "OpenAlex" {
                            raw["publication_date"].clone()
                        } else {
                            let parts = raw["published"]["date-parts"][0]
                                .as_array()
                                .or_else(|| raw["issued"]["date-parts"][0].as_array());
                            parts
                                .and_then(|parts| {
                                    parts
                                        .first()
                                        .and_then(Value::as_i64)
                                        .zip(parts.get(1).and_then(Value::as_u64))
                                        .zip(parts.get(2).and_then(Value::as_u64))
                                })
                                .and_then(|((year, month), day)| {
                                    chrono::NaiveDate::from_ymd_opt(
                                        year as i32,
                                        month as u32,
                                        day as u32,
                                    )
                                })
                                .map(|date| json!(date.to_string()))
                                .unwrap_or(Value::Null)
                        };
                        paper["issn"] = if source == "OpenAlex" {
                            raw["primary_location"]["source"]["issn"].clone()
                        } else {
                            raw["ISSN"].clone()
                        };
                        paper["firstAuthorFamily"] = if source == "Crossref" {
                            raw["author"][0]["family"].clone()
                        } else {
                            Value::Null
                        };
                        paper["stableUrl"] = if !text(&paper, "doi").is_empty() {
                            json!(format!(
                                "https://doi.org/{}",
                                normalized_doi(text(&paper, "doi"))
                            ))
                        } else if source == "OpenAlex" {
                            raw["id"].clone()
                        } else {
                            raw["URL"].clone()
                        };
                        let doi = normalized_doi(text(&paper, "doi"));
                        let title_key = scoring::title_key(&paper);
                        if let Some(known) = items.iter_mut().find(|p| {
                            (!doi.is_empty() && normalized_doi(text(p, "doi")) == doi)
                                || (normalized_doi(text(p, "doi")).is_empty()
                                    && scoring::title_key(p) == title_key)
                        }) {
                            if text(known, "abstract").is_empty() {
                                known["abstract"] = paper["abstract"].clone();
                            }
                            let groups = known["queryGroups"].as_array_mut().unwrap();
                            if !groups.contains(&query["groupId"]) {
                                groups.push(query["groupId"].clone());
                            }
                            let sources = known["sourceNames"].as_array_mut().unwrap();
                            if !sources.contains(&json!(source)) {
                                sources.push(json!(source));
                            }
                            known["queryRankingWeight"] = json!(known["queryRankingWeight"]
                                .as_f64()
                                .unwrap_or(1.0)
                                .max(query["weight"].as_f64().unwrap_or(1.0)));
                            continue;
                        }
                        if items.len() >= role["maxCandidates"].as_u64().unwrap_or(400) as usize {
                            run["partialCoverage"] = json!(true);
                            continue;
                        }
                        paper = self.save_paper(paper)?;
                        paper["queryGroups"] = json!([query["groupId"]]);
                        paper["sourceNames"] = json!([source]);
                        paper["queryRankingWeight"] = query["weight"].clone();
                        paper["originWindowDays"] = query["windowDays"].clone();
                        items.push(paper);
                    }
                } else {
                    self.attempt_malformed(
                        text(&run, "runId"),
                        source,
                        text(&query, "query"),
                        "来源缺少结果数组",
                    )?;
                    push_warning(&mut run, format!("{source}本次响应格式无效，未记为零结果"));
                    run["partialCoverage"] = json!(true);
                }
            }
            Err(error) => {
                source_record["error"] = json!(error);
                push_warning(&mut run, format!("{source}查询未完成：{error}"));
                run["partialCoverage"] = json!(true);
            }
        }
        run["items"] = json!(items);
        run["sources"].as_array_mut().unwrap().push(source_record);
        run["completedSources"] = json!(run["completedSources"].as_u64().unwrap_or(0) + 1);
        run["queryIndex"] = json!(index + 1);
        run["state"] = json!("waiting");
        self.save_role_run(&run)?;
        Ok(self.role_run(args)?)
    }

    pub(super) fn role_review_retry(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true {
            return Err("请明确确认重新分析已有候选；原成果与失败记录保留".into());
        }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| err("候选分析重试锁", error))?;
        let (data, state): (String, String) = tx.query_row(
            "SELECT data,state FROM discovery_runs WHERE id=?1", [text(args,"runId")],
            |row| Ok((row.get(0)?,row.get(1)?)))
            .map_err(|error| err("候选分析重试锁",error))?;
        let mut run: Value = serde_json::from_str(&data).map_err(|error|err("调研任务记录",error))?;
        if state != "partial" || !review::retryable(&run) {
            return Err("仅已结束且候选分析失败、未完整生成或已失效的部分完成任务可重试；当前任务或模型仍在执行时不重复发送".into());
        }
        let mut previous_model_ids = HashSet::new();
        for previous in std::iter::once(&run["review"]).chain(run["reviewHistory"].as_array().into_iter().flatten()) {
            let model_id = text(&previous["activity"], "modelRunId");
            if !model_id.is_empty() { previous_model_ids.insert(model_id); }
        }
        let mut model_records = tx.prepare("SELECT id,state FROM model_runs WHERE workspace_id=?1 AND module='research' AND object_id=?2")
            .map_err(|error|err("原任务模型状态核对",error))?
            .query_map(params![crate::workspace_id(&self.root),text(&run,"runId")],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)))
            .map_err(|error|err("原任务模型状态核对",error))?
            .collect::<Result<Vec<_>,_>>().map_err(|error|err("原任务模型状态核对",error))?;
        // Session preparation can fail before a new ModelRun is persisted. Earlier
        // review snapshots retain the exact identity needed to check legacy runs.
        for model_id in previous_model_ids {
            let record = tx.query_row("SELECT id,state FROM model_runs WHERE workspace_id=?1 AND module='research' AND id=?2 AND (object_id='' OR object_id=?3)",
                params![crate::workspace_id(&self.root),model_id,text(&run,"runId")],
                |row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?)))
                .optional().map_err(|error|err("原任务模型状态核对",error))?
                .ok_or("原候选分析缺少可核对的持久化模型运行身份；请先核对原模型记录，未据名称或缺失身份重试")?;
            if !model_records.iter().any(|(id,_)|id==model_id) { model_records.push(record); }
        }
        if model_records.is_empty() && !legacy_help_identity_failure(&run, &crate::workspace_id(&self.root)) {
            return Err("原候选分析缺少可核对的持久化模型运行身份；请先核对原模型记录，未据名称或缺失身份重试".into());
        }
        let active_models = self.active_model_runs.lock().map_err(|_|"模块任务活动锁失效")?;
        if model_records.iter().any(|(id,state)|state=="running" || active_models.contains(id)) {
            return Err("原任务仍有执行中或终态未确认的模型请求，请先核对其结束与保存状态；未重复发送".into());
        }
        drop(active_models);
        if args["expectedUpdatedAt"] != run["updatedAt"]
            || args["expectedConfigFingerprint"] != run["configFingerprint"]
            || args["expectedConfigurationFingerprint"] != run["configurationSnapshot"]["fingerprint"] {
            return Err("原任务记录或配置已变化，请重新打开后核对；未重试候选分析".into());
        }
        if !run["reviewHistory"].is_array() { run["reviewHistory"] = json!([]); }
        let previous = run["review"].clone();
        run["reviewHistory"].as_array_mut().unwrap().push(previous);
        run["review"] = json!({"status":"pending","retryRequestedAt":now(),"retryKind":"explicit-existing-candidates"});
        run["analysisOnly"] = json!(true);
        run["state"] = json!("waiting");
        run["next"] = json!("review");
        run["ownerPid"] = json!(std::process::id());
        run["outputsStale"] = json!(run["outputs"].is_array());
        stage(&mut run,3,"pending");
        run["steps"][5]["status"] = json!("pending");
        tx.execute("UPDATE discovery_runs SET state='waiting',data=?1,updated_at=?2 WHERE id=?3",
            params![run.to_string(),now(),text(&run,"runId")])
            .map_err(|error|err("重试已有候选分析",error))?;
        tx.commit().map_err(|error|err("候选分析重试锁",error))?;
        Ok(run)
    }

    pub(super) fn role_review_prepare(&self, args: &Value) -> CoreResult<Value> {
        if self.role_run(args)?["review"]["status"] == "generating" {
            return Err("当前候选分析尚未确认结束，未重复创建模型请求".into());
        }
        let mut run = self.claim_role_run(args)?;
        if run["next"] != "review" {
            run["state"] = json!("waiting");
            self.save_role_run(&run)?;
            return Err("请先完成检索与筛选".into());
        }
        if !self.role_verify_inventory_version(&mut run) {
            run["state"] = json!("waiting");
            self.save_role_run(&run)?;
            return Err(
                "生成新推荐前的当前库存核验未通过，请先显式重新核验Zotero库存；已有检索结果保留"
                    .into(),
            );
        }
        let candidates = run["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| {
                p["selected"] == true
                    || p["screeningStatus"] == "manual-review"
                    || p["screeningStatus"] == "method-reference"
            })
            .take(15)
            .cloned()
            .collect::<Vec<_>>();
        let (prompt, coverage) = match review::prompt(&run, &candidates) {
            Ok(prepared) => prepared,
            Err(message) => {
                run["state"] = json!("waiting");
                self.save_role_run(&run)?;
                return Err(message);
            }
        };
        stage(&mut run, 3, "running");
        run["review"] = json!({"status":"generating","candidateIds":candidates.iter().map(|p|p["id"].clone()).collect::<Vec<_>>(),"basis":"metadata-abstract","preparedAt":now()});
        run["review"]["selectedCandidateIds"] = json!(candidates
            .iter()
            .filter(|paper| paper["selected"] == true && paper["noveltyVerified"] == true)
            .map(|paper| paper["id"].clone())
            .collect::<Vec<_>>());
        run["review"]["promptCoverage"] = coverage.clone();
        run["state"] = json!("waiting");
        self.save_role_run(&run)?;
        Ok(
            json!({"runId":run["runId"],"prompt":prompt,"promptCoverage":coverage,"purpose":"文献调研 · 候选分析","candidateCount":candidates.len(),"route":run["route"],"generation":run["generation"],"roleGeneration":run["roleGeneration"]}),
        )
    }

    pub(super) fn role_review_finish(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.role_run(args)?;
        if run["review"]["status"] != "generating" {
            return Err("候选分析不处于等待模型结果的状态".into());
        }
        let completed = args["status"] == "completed"
            && args["outputTruncated"] != true
            && !text(args, "text").trim().is_empty();
        let skipped = args["status"] == "skipped";
        run["review"]["status"] = json!(if completed { "completed" } else { "failed" });
        run["review"]["text"] = args["text"].clone();
        run["review"]["deliverableSections"] = workflow::deliverable_sections(text(args, "text"));
        let policy_errors =
            workflow::recommendation_policy_errors(&run, &run["review"]["deliverableSections"]);
        run["review"]["standardOutputsComplete"] = json!(
            completed
                && policy_errors.is_empty()
                && workflow::sections_complete(&run["review"]["deliverableSections"])
        );
        run["review"]["recommendationPolicyErrors"] = json!(policy_errors);
        run["review"]["sectionsValidated"] = run["review"]["standardOutputsComplete"].clone();
        run["review"]["staleAfterLibraryRefresh"] = json!(false);
        run["review"]["message"] = args["message"].clone();
        run["review"]["category"] = args["category"].clone();
        run["review"]["outputTruncated"] = args["outputTruncated"].clone();
        run["review"]["generation"] = args["generation"].clone();
        run["review"]["conversation"] = args["conversation"].clone();
        if let Some(activity) = args.get("activity") {
            run["review"]["activity"] = activity.clone();
        }
        run["review"]["finishedAt"] = json!(now());
        if skipped {
            run["review"]["status"] = json!("skipped");
        }
        stage(
            &mut run,
            3,
            if completed {
                "completed"
            } else if skipped {
                "pending"
            } else {
                "failed"
            },
        );
        run["next"] = json!("read");
        if !completed {
            push_warning(&mut run, "模型候选分析未完成，已有检索与筛选结果保留");
        }
        self.save_role_run(&run)?;
        Ok(run)
    }

    pub(super) fn role_link(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.role_run(args)?;
        let paper_id = text(args, "paperId");
        let source_id = text(args, "sourcePaperId");
        if run["state"] == "running"
            || run["review"]["status"] == "generating"
            || run["reads"]
                .as_array()
                .unwrap()
                .iter()
                .any(|read| read["status"] == "generating")
        {
            return Err("当前模型或检索步骤仍在执行，请等待结束后再关联全文".into());
        }
        if args["identityConfirmed"] != true {
            return Err("请先确认所选PDF/文献就是此候选论文；未建立关联".into());
        }
        let source = self.paper(source_id)?;
        if !source_id.starts_with("local-pdf-") && text(&source, "key").is_empty() {
            return Err("请关联本地PDF或已存在的Zotero文献附件".into());
        }
        let candidate = run["items"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| text(p, "id") == paper_id)
            .ok_or("候选不存在")?;
        let candidate_doi = normalized_doi(text(candidate, "doi"));
        let source_doi = normalized_doi(text(&source, "doi"));
        if !candidate_doi.is_empty() && !source_doi.is_empty() && candidate_doi != source_doi {
            return Err("所选全文的DOI与候选论文不一致，请重新核对来源；未建立关联".into());
        }
        let source_state = self.attachment_state(source_id, text(args, "attachmentKey"))?;
        candidate["readingSource"] = json!({"paperId":source["id"],"attachmentKey":args["attachmentKey"],"contentSha256":source_state["sha256"],"userConfirmed":true,"linkedAt":now()});
        let candidate = candidate.clone();
        if let Some(previous) = run["reads"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|read| read["paperId"] == candidate["id"])
        {
            if !matches_reading_source(previous, &candidate) {
                run["reads"].as_array_mut().unwrap().push(json!({
                    "paperId":candidate["id"],"title":candidate["title"],"sourcePaperId":source_id,
                    "attachmentKey":args["attachmentKey"],"sourceSnapshot":{"contentSha256":source_state["sha256"]},
                    "status":"awaiting-full-text","linkedAt":now(),
                    "message":"已重新关联全文，此版本尚未阅读；此前阅读结果保留在任务历史中。"
                }));
                stage(&mut run, 4, "pending");
            }
        }
        self.save_role_run(&run)?;
        if run["next"] == "done" {
            run = self.role_run_finish(&json!({"runId":run["runId"]}))?;
        }
        Ok(json!({"run":run,"linked":true,"sourcePaperId":source_id}))
    }

    pub(super) fn role_read_prepare(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.role_run(args)?;
        if run["review"]["status"] == "generating" {
            return Err("候选模型分析尚未确认结束，请先等待当前步骤完成".into());
        }
        let role = run["configSnapshot"].clone();
        if run["state"] == "cancelled" {
            return Err("调研任务已取消，保留现有结果".into());
        }
        let paper_id = text(args, "paperId");
        let maximum = role["maxReadingTasks"].as_u64().unwrap_or(2) as usize;
        if paper_id.is_empty() && run["analysisOnly"] == true {
            return Ok(json!({"runId":run["runId"],"status":"no-pending-reading"}));
        }
        let already = run["reads"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| {
                matches!(
                    text(r, "status"),
                    "generating" | "completed" | "failed" | "cancelled" | "interrupted"
                )
            })
            .count();
        if already >= maximum {
            return Ok(json!({"runId":run["runId"],"status":"reading-budget-complete"}));
        }
        let target = run["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| {
                p["selected"] == true
                    || p["readingSource"].is_object()
                    || (p["inLibrary"] == true
                        && p["inRoleLibraryScope"] == true
                        && p["relevanceScore"].as_f64().unwrap_or(0.0) >= 5.0
                        && p["diaryMatch"].is_null()
                        && p["possibleDiaryMatch"].is_null()
                        && p["userSkipMatched"] != true)
            })
            .find(|p| {
                (paper_id.is_empty() || text(p, "id") == paper_id)
                    && !run["reads"].as_array().unwrap().iter().any(|r| {
                        matches_reading_source(r, p)
                            && (r["status"] == "generating"
                                || (r["status"] == "completed"
                                    && (paper_id.is_empty()
                                        || (r["truncated"] != true
                                            && r["outputTruncated"] != true))))
                            || (paper_id.is_empty()
                                && matches_reading_source(r, p)
                                && matches!(
                                    text(r, "status"),
                                    "awaiting-full-text" | "failed" | "cancelled" | "interrupted"
                                ))
                    })
            })
            .cloned();
        let Some(target) = target else {
            return Ok(json!({"runId":run["runId"],"status":"no-pending-reading"}));
        };
        let source_id = target["readingSource"]["paperId"]
            .as_str()
            .or_else(|| target["matchedZoteroPaperId"].as_str())
            .unwrap_or(text(&target, "id"));
        let attachment = target["readingSource"]["attachmentKey"]
            .as_str()
            .unwrap_or("");
        let document=self.context_document_complete(&json!({"paperId":source_id,"attachmentKey":attachment,"includeParts":true,"maxCharacters":role["readingCharacters"]})).unwrap_or_else(|message|json!({"level":"none","reason":message,"characters":0,"totalCharacters":0,"truncated":false,"sections":[]}));
        let mut document = document;
        let chosen_key = document["attachmentKey"].as_str().unwrap_or(attachment);
        let text_index = self.text_index_state(source_id, chosen_key);
        let attachment_state = self
            .attachment_state(source_id, chosen_key)
            .unwrap_or(Value::Null);
        let pages = text_index["pages"].as_u64();
        let page_count = attachment_state["pageCount"].as_u64();
        let page_gap = document["level"] == "fulltext-pdf-text"
            && pages
                .zip(page_count)
                .is_some_and(|(read, total)| read < total);
        let textless_pages = text_index["emptyPages"].as_u64().unwrap_or(0);
        let text_gap = document["level"] == "fulltext-pdf-text" && textless_pages > 0;
        document["pageCoverage"] = json!({"indexedPages":pages,"pageCount":page_count,"textlessPages":textless_pages,"partial":page_gap || text_gap});
        if page_gap {
            document["truncated"] = json!(true);
            document["coverageNote"] = json!(format!(
                "PDF文本索引只覆盖{}／{}页，尚有页面未读取",
                pages.unwrap_or(0),
                page_count.unwrap_or(0)
            ));
        }
        if text_gap {
            document["truncated"] = json!(true);
            let notice = format!("有{textless_pages}页未提取到文字，这些页面的正文覆盖尚未确认");
            document["coverageNote"] = json!(if page_gap {
                format!("{}；{notice}", text(&document, "coverageNote"))
            } else {
                notice
            });
        }
        let full = text(&document, "level").starts_with("fulltext");
        let mut record = json!({"paperId":target["id"],"title":target["title"],"sourcePaperId":source_id,"attachmentKey":document["attachmentKey"],"status":if full{"generating"}else{"awaiting-full-text"},"level":document["level"],"truncated":document["truncated"],"characters":document["characters"],"totalCharacters":document["totalCharacters"],"sourceSnapshot":document["sourceSnapshot"],"preparedAt":now(),"countsAsNewCandidate":target["selected"]==true,"message":if full{""}else{"尚无可读全文。可关联本地PDF或已存在的Zotero论文附件后继续精读。"}});
        let mut parts = Vec::new();
        let mut n = 0;
        for section in document["sections"].as_array().into_iter().flatten() {
            for part in section["parts"].as_array().into_iter().flatten() {
                n += 1;
                parts.push(json!({"reference":format!("E{n}"),"paperId":source_id,"paperTitle":target["title"],"attachmentKey":document["attachmentKey"],"quote":part["text"],"page":part["page"],"pageStatus":part["pageStatus"],"pageLinkable":part["pageLinkable"],"section":section["heading"],"source":document["level"],"sourceSnapshot":document["sourceSnapshot"]}));
            }
        }
        let context = json!({"scope":{"kind":"papers","items":[source_id]},"question":"按正文解释这篇论文的方法、公式、实验结果及研究适配","items":parts,"sources":[{"paperId":source_id,"title":target["title"],"attachmentKey":document["attachmentKey"],"level":document["level"],"snapshot":document["sourceSnapshot"]}],"sourceSnapshots":[document["sourceSnapshot"]],"partialCoverage":document["truncated"],"coverage":{"fullText":if full{1}else{0},"abstractOnly":if full{0}else{1},"passages":parts.len()},"characterBudget":role["readingCharacters"],"totalCharacters":document["characters"],"retrievalMethod":"complete-indexed-document"});
        let mut context = context;
        context["sources"][0]["index"] = document["index"].clone();
        context["pageCoverage"] = document["pageCoverage"].clone();
        record["pageCoverage"] = document["pageCoverage"].clone();
        if !full && !text(&document, "reason").is_empty() {
            record["message"] = json!(format!(
                "当前全文未能准备：{}。可关联已核对的本地PDF或Zotero附件后继续。",
                text(&document, "reason")
            ));
        }
        record["context"] = context.clone();
        run["reads"].as_array_mut().unwrap().push(record.clone());
        stage(&mut run, 4, if full { "running" } else { "pending" });
        run["state"] = json!("waiting");
        self.save_role_run(&run)?;
        let mut prompt = include_str!("../../../../prompts/academic-reading.md").to_string();
        prompt.push_str(&format!("\n\n本次研究背景：{}\n分析重点：{}\n阅读覆盖：实际提供{}字正文，共{}字；{}。请依据发送的全文部分生成笔记，并在适当位置具体说明尚未获得的关键内容，不输出内部字段或自检。",text(&role,"background"),text(&role,"analysisFocus"),document["characters"],document["totalCharacters"],if document["truncated"]==true{"本次预算未覆盖全部正文"}else{"已覆盖本次所选正文范围"}));
        if page_gap || text_gap {
            prompt.push_str(&format!(
                "\n\n实际页面覆盖：{}。不能将已索引部分称为整篇完整阅读。",
                text(&document, "coverageNote")
            ));
        }
        prompt.push_str(&workflow::context_text(&run));
        prompt.push_str("\n推荐与主讲段必须保留本次已选择候选的原题名与DOI，以便关联核验。");
        Ok(
            json!({"runId":run["runId"],"paperId":target["id"],"status":record["status"],"record":record,"prompt":if full{json!(prompt)}else{Value::Null},"context":if full{context}else{Value::Null},"purpose":"文献调研 · 全文精读","route":run["route"],"generation":run["generation"],"roleGeneration":run["roleGeneration"]}),
        )
    }

    pub(super) fn role_read_finish(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.role_run(args)?;
        let read = run["reads"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|r| r["paperId"] == args["paperId"] && r["status"] == "generating")
            .ok_or("没有等待结果的全文阅读步骤")?;
        let completed = args["status"] == "completed"
            && args["outputTruncated"] != true
            && !text(args, "text").trim().is_empty();
        read["status"] = json!(if completed { "completed" } else { "failed" });
        read["text"] = args["text"].clone();
        read["message"] = args["message"].clone();
        read["category"] = args["category"].clone();
        read["outputTruncated"] = args["outputTruncated"].clone();
        if args["outputTruncated"] == true && text(read, "message").is_empty() {
            read["message"] = json!("模型回答未完整返回，保留本次已收到的部分内容");
        }
        if args["status"] == "cancelled" {
            read["status"] = json!("cancelled");
        }
        read["generation"] = args["generation"].clone();
        read["conversation"] = args["conversation"].clone();
        if let Some(activity) = args.get("activity") {
            read["activity"] = activity.clone();
        }
        read["finishedAt"] = json!(now());
        if completed && read["truncated"] == true {
            read["message"] = json!("已完成本次提供正文的阅读，字符预算之外的内容未读");
        }
        self.save_role_run(&run)?;
        if completed
            && run["reads"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .find(|read| read["paperId"] == args["paperId"])
                .is_some_and(|read| read["truncated"] != true)
        {
            let source_id = run["reads"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .find(|read| read["paperId"] == args["paperId"])
                .and_then(|read| read["sourcePaperId"].as_str())
                .unwrap_or(text(args, "paperId"))
                .to_string();
            let target_id = if self.paper(text(args, "paperId")).is_ok() {
                text(args, "paperId").to_string()
            } else {
                source_id
            };
            let title = run["reads"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .find(|read| read["paperId"] == args["paperId"])
                .map(|read| text(read, "title").chars().take(160).collect::<String>())
                .unwrap_or_default();
            match self.call("notes.save",json!({"paperId":target_id,"title":format!("AI精读 · {title}"),"content":args["text"]})) {
                Ok(saved)=>{
                    if let Some(read)=run["reads"].as_array_mut().unwrap().iter_mut().rev().find(|read|read["paperId"]==args["paperId"] && read["status"]=="completed"){
                        read["noteId"]=saved["note"]["id"].clone();
                        read["notePaperId"]=json!(target_id);
                        read["noteProjection"]=saved["projection"].clone();
                        if saved["localSaved"] != true || !saved["note"]["id"].is_string() {
                            read["noteSaveError"]=json!("未取得独立笔记保存确认，模型正文仍保留在调研记录中");
                        } else if saved["projection"]["status"] == "failed" {
                            read["noteSaveError"]=json!("笔记已在工作站保存，Markdown文件尚未写入成功");
                        }
                    }
                },
                Err(error)=>{if let Some(read)=run["reads"].as_array_mut().unwrap().iter_mut().rev().find(|read|read["paperId"]==args["paperId"]){read["noteSaveError"]=json!(error);}push_warning(&mut run,"独立工作站阅读笔记未保存成功，模型正文仍保留在本次调研记录中");}
            }
            self.save_role_run(&run)?;
        }
        Ok(run)
    }

    pub(super) fn role_run_finish(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.role_run(args)?;
        if run["state"] == "running"
            || run["review"]["status"] == "generating"
            || run["reads"]
                .as_array()
                .unwrap()
                .iter()
                .any(|read| read["status"] == "generating")
        {
            return Err("当前调研步骤仍在执行，请等待完成或取消".into());
        }
        self.role_verify_inventory_version(&mut run);
        let reading_complete = run["configSnapshot"]["maxReadingTasks"] == 0
            || (!latest_reads(&run).is_empty()
                && latest_reads(&run).iter().all(|r| {
                    r["status"] == "completed"
                        && r["truncated"] != true
                        && r["outputTruncated"] != true
                        && text(r, "noteSaveError").is_empty()
                }));
        stage(
            &mut run,
            4,
            if reading_complete {
                "completed"
            } else {
                "pending"
            },
        );
        stage(&mut run, 5, "running");
        run["finishedAt"] = json!(now());
        run["next"] = json!("done");
        stage(&mut run, 5, "completed");
        let failed_source = run["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["status"] != "ok");
        let incomplete = failed_source
            || run["quota"]["targetsMet"] != true
            || run["review"]["status"] == "failed"
            || run["review"]["status"] == "interrupted"
            || latest_reads(&run).iter().any(|read| {
                matches!(
                    text(read, "status"),
                    "failed" | "cancelled" | "interrupted" | "generating" | "awaiting-full-text"
                ) || read["truncated"] == true
                    || read["outputTruncated"] == true
                    || !text(read, "noteSaveError").is_empty()
            })
            || (run["review"]["status"] == "completed" && !reading_complete)
            || run["librarySnapshot"]["complete"] != true
            || run["review"]["status"] != "completed"
            || run["review"]["standardOutputsComplete"] != true
            || run["review"]["staleAfterLibraryRefresh"] == true
            || !workflow::sections_complete(&run["review"]["deliverableSections"]);
        run["partialCoverage"] = json!(incomplete || run["partialCoverage"] == true);
        run["state"] = json!(if run["state"] == "cancelled" {
            "cancelled"
        } else if incomplete {
            "partial"
        } else {
            "completed"
        });
        run["stopCondition"] = json!("已完成本次角色设置的手动调研；待全文和未达到的配额保留");
        if let Err(error) = workflow::write_outputs(self, &mut run) {
            run["outputSaveError"] = json!(error);
            run["standardOutputs"]["complete"] = json!(false);
            run["outputFileSetComplete"] = json!(false);
            run["state"] = json!("partial");
            stage(&mut run, 5, "failed");
            self.save_role_run(&run)?;
            return Err("调研成果未完整保存，已保留本次运行数据和失败原因，可重新保存成果".into());
        }
        if let Some(fields) = run.as_object_mut() {
            fields.remove("outputSaveError");
        }
        run["outputFileSetComplete"] = json!(true);
        self.save_role_run(&run)?;
        Ok(run)
    }
}
