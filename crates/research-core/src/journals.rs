//! Workspace journal facts. Numeric JIF values always carry the source's year and URL.
use crate::{err, hash, normalized_title, now, text, Core, CoreResult};
use regex::Regex;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{collections::HashSet, time::{Duration, Instant}};

pub(crate) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS journal_records(id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);";

#[derive(Default)]
pub(crate) struct RefreshState {
    in_flight: HashSet<String>,
    next_request_at: Option<Instant>,
}

impl RefreshState {
    fn request_delay(&mut self, instant: Instant) -> Duration {
        let scheduled = self.next_request_at.unwrap_or(instant).max(instant);
        self.next_request_at = Some(scheduled + Duration::from_secs(1));
        scheduled.saturating_duration_since(instant)
    }
}

struct RefreshLease<'a> {
    state: &'a std::sync::Mutex<RefreshState>,
    journal_id: String,
}

impl Drop for RefreshLease<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() { state.in_flight.remove(&self.journal_id); }
    }
}

fn needs_refresh(record: &Value) -> bool {
    if record["impactFactorStatus"] == "not-applicable" { return false; }
    let age = chrono::DateTime::parse_from_rfc3339(text(record, "checkedAt")).ok()
        .map(|date| chrono::Utc::now().signed_duration_since(date));
    // A failed missing-metric lookup is not repeated by every paper in the same journal.
    if !record["updateError"].is_null() && age.is_some_and(|age| age >= chrono::Duration::zero() && age < chrono::Duration::minutes(30)) { return false; }
    let metric = &record["impactFactor"];
    let known = metric["value"].as_f64().is_some_and(|value| value.is_finite() && value >= 0.0)
        && metric["year"].as_u64().is_some_and(|year| (1900..=2100).contains(&year));
    !known || !age.is_some_and(|age| age >= chrono::Duration::zero() && age < chrono::Duration::days(30))
}

fn same_journal(left: &Value, right: &Value) -> bool {
    if left["id"] == right["id"] { return true; }
    let left_issns = issns(&left["issns"]);
    let right_issns = issns(&right["issns"]);
    left_issns.iter().any(|id| right_issns.contains(id))
        || (left_issns.is_empty() || right_issns.is_empty()) && same_title(text(left, "name"), text(right, "name"))
}

fn group_journals(records: Vec<Value>) -> Vec<Value> {
    let mut groups: Vec<Value> = Vec::new();
    for mut record in records {
        let mut index = 0;
        while index < groups.len() {
            if !same_journal(&record, &groups[index]) { index += 1; continue; }
            let previous = groups.remove(index);
            let mut identifiers = issns(&record["issns"]);
            for identifier in issns(&previous["issns"]) {
                if !identifiers.contains(&identifier) { identifiers.push(identifier); }
            }
            if text(&record, "updatedAt").is_empty() && !text(&previous, "updatedAt").is_empty() { record = previous; }
            record["issns"] = json!(identifiers);
            // The merged print/electronic identifiers can connect an earlier group.
            index = 0;
        }
        groups.push(record);
    }
    groups
}

fn issns(value: &Value) -> Vec<String> {
    let mut result = Vec::new();
    let pattern = Regex::new(r"(?i)[0-9]{4}-?[0-9]{3}[0-9X]").unwrap();
    let input = value.to_string();
    for found in pattern.find_iter(&input) {
        if input[..found.start()].chars().next_back().is_some_and(|character|character.is_ascii_digit())
            || input[found.end()..].chars().next().is_some_and(|character|character.is_ascii_digit()) {continue;}
        let raw = found.as_str().replace('-', "").to_uppercase();
        let formatted = format!("{}-{}", &raw[..4], &raw[4..]);
        if !result.contains(&formatted) { result.push(formatted); }
    }
    result
}

fn journal_args(paper: &Value) -> Value {
    let name = ["venue", "publicationTitle", "journal", "containerTitle"]
        .iter().find_map(|key| paper[*key].as_str().filter(|s| !s.trim().is_empty())).unwrap_or("");
    json!({"name":name,"issns":issns(&json!([paper["ISSN"],paper["issn"],paper["issns"],paper["eISSN"],paper["eissn"],paper["metadata"]["ISSN"],paper["metadata"]["eISSN"]]))})
}

fn public_url(value: &str) -> Option<String> {
    let parsed = url::Url::parse(value.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none()
        || !parsed.username().is_empty() || parsed.password().is_some() { return None; }
    Some(parsed.to_string())
}

fn search_url(name: &str, identifiers: &[String]) -> String {
    let mut url = url::Url::parse("https://www.ablesci.com/journal/index").unwrap();
    url.query_pairs_mut().append_pair("keywords", identifiers.first().map(String::as_str).unwrap_or(name));
    url.to_string()
}

fn blank(args: &Value) -> CoreResult<Value> {
    let name = text(args, "name").trim();
    if name.len() > 300 || name.chars().any(char::is_control) { return Err("期刊名称无效".into()); }
    let identifiers = issns(&args["issns"]);
    let record_id = if let Some(first) = identifiers.first() { format!("journal-{}", first.replace('-', "")) }
        else { format!("journal-{}", &hash(normalized_title(name).as_bytes())[..20]) };
    Ok(json!({"id":record_id,"name":name,"issns":identifiers,"impactFactor":null,"impactFactorStatus":"unknown","officialUrl":"","ablesciUrl":search_url(name,&identifiers),"ablesciLinkKind":"search","updatedAt":null,"checkedAt":null,"updateError":null}))
}

fn merge_known_issns(record: &Value, base: &Value) -> Value {
    let mut result = record.clone();
    let mut identifiers = issns(&record["issns"]);
    identifiers.extend(issns(&base["issns"]));
    identifiers.sort(); identifiers.dedup();
    if !identifiers.is_empty() {
        result["issns"] = json!(identifiers);
        if result["ablesciLinkKind"] != "exact" {
            result["ablesciUrl"] = json!(search_url(text(&result, "name"), &identifiers));
        }
    }
    result
}

fn cells(row: &str) -> Vec<String> {
    Regex::new(r"(?is)<t[dh]\b[^>]*>(.*?)</t[dh]>").unwrap().captures_iter(row)
        .map(|cap| cap[1].to_string()).collect()
}

fn content_text(html: &str) -> String { crate::html_notes::note_from_html(html).text.trim().to_string() }

fn rows(html: &str) -> Vec<Vec<String>> {
    Regex::new(r"(?is)<tr\b[^>]*>(.*?)</tr>").unwrap().captures_iter(html)
        .map(|cap| cells(&cap[1])).filter(|cells| !cells.is_empty()).collect()
}

fn first_href(html: &str) -> Option<String> {
    let captures = Regex::new(r#"(?is)href\s*=\s*["']([^"']+)["']"#).unwrap().captures(html)?;
    Some(crate::html_notes::decode_entities(&captures[1]))
}

fn same_title(value: &str, expected: &str) -> bool {
    let value = normalized_title(value);
    let expected = normalized_title(expected);
    !expected.is_empty() && value == expected
}

fn search_candidates(html: &str, record: &Value) -> CoreResult<Vec<Value>> {
    let expected_issns = issns(&record["issns"]);
    let mut matches = Vec::new();
    for row in rows(html) {
        if row.len() < 2 { continue; }
        let identifiers = issns(&json!(content_text(&row[1])));
        let break_at = Regex::new(r"(?is)<br\b[^>]*>").unwrap().find(&row[0]).map(|found| found.start()).unwrap_or(row[0].len());
        let full_name = content_text(&row[0][..break_at]);
        let identified = if expected_issns.is_empty() { same_title(&full_name, text(record,"name")) }
            else { identifiers.iter().any(|issn| expected_issns.contains(issn)) };
        if !identified { continue; }
        if let Some(href) = first_href(&row[0]) {
            let absolute = url::Url::parse("https://www.ablesci.com/").unwrap().join(&href).map_err(|e|err("期刊链接",e))?;
            if absolute.host_str() == Some("www.ablesci.com") && absolute.path() == "/journal/detail" { matches.push(json!({"name":full_name,"issns":identifiers,"sourceUrl":absolute.to_string()})); }
        }
    }
    matches.sort_by(|a,b| text(a,"sourceUrl").cmp(text(b,"sourceUrl"))); matches.dedup_by(|a,b| a["sourceUrl"]==b["sourceUrl"]);
    Ok(matches)
}
fn resolve_search(html: &str, record: &Value) -> CoreResult<String> {
    let mut matches = search_candidates(html, record)?;
    if matches.len() != 1 { return Err("未能按 ISSN 或完整期刊名确认唯一期刊页，原有信息已保留。可使用科研通搜索或在期刊信息中填写精确页。".into()); }
    Ok(text(&matches.remove(0), "sourceUrl").to_string())
}

fn parse_detail(html: &str, source_url: &str, record: &Value) -> CoreResult<Value> {
    let expected_issns = issns(&record["issns"]);
    let actual_issns = rows(html).iter().filter(|row|row.len()>1&&content_text(&row[0]).contains("ISSN"))
        .flat_map(|row|issns(&json!(content_text(&row[1])))).collect::<Vec<_>>();
    let heading = rows(html).iter().find(|row| row.len() > 1 && content_text(&row[0]) == "期刊全称")
        .map(|row| content_text(&row[1])).unwrap_or_else(|| crate::html_notes::note_from_html(html).title);
    if !expected_issns.is_empty() && !actual_issns.iter().any(|issn| expected_issns.contains(issn))
        || expected_issns.is_empty() && !same_title(&heading, text(record,"name")) {
        return Err("期刊详情的 ISSN / 名称与当前期刊不符，原有信息已保留。".into());
    }
    let mut facts = json!({"ablesciUrl":source_url,"ablesciLinkKind":"exact","issns":actual_issns});
    let year_pattern = Regex::new(r"(20[0-9]{2})").unwrap();
    let number_pattern = Regex::new(r"^\s*(\d+(?:\.\d+)?)").unwrap();
    for row in rows(html) {
        if row.len() < 2 { continue; }
        let label = content_text(&row[0]);
        let value = content_text(&row[1]);
        if label.contains("最新影响因子") && !label.contains("历年") {
            if let (Some(year),Some(number)) = (year_pattern.captures(&label),number_pattern.captures(&value)) {
                let value: f64 = number[1].parse().map_err(|e|err("期刊影响因子",e))?;
                let year: u64 = year[1].parse().map_err(|e|err("期刊指标年份",e))?;
                if value.is_finite() && value >= 0.0 {
                    facts["impactFactor"] = json!({"value":value,"year":year,"yearKind":"source-label","sourceLabel":"科研通期刊信息","sourceUrl":source_url,"userEntered":false,"verifiedAt":now()});
                    facts["impactFactorStatus"] = json!("known");
                }
            }
        }
        if label.contains("期刊主页") {
            let href = first_href(&row[1]).or_else(|| public_url(value.trim_matches(['<','>'])));
            if let Some(url) = href.and_then(|href| public_url(&href)) { facts["officialUrl"] = json!(url); facts["officialSourceUrl"] = json!(source_url); }
        }
    }
    if facts["impactFactor"].is_null() && facts["officialUrl"].is_null() { return Err("期刊页未提供可确认的影响因子或官网信息，原有记录已保留。".into()); }
    Ok(facts)
}

impl Core {
    pub(crate) fn journal_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "journal.info" => self.journal_info(args),
            "journal.list" => self.journal_list(),
            "journal.save" => self.journal_save(args),
            "journal.update" => self.journal_update(args),
            "journal.bulk-update" => self.journal_bulk_update(args),
            "journal.refresh-papers" => self.journal_refresh_papers(args),
            _ => return None,
        })
    }

    pub(crate) fn journal_info(&self, args: &Value) -> CoreResult<Value> {
        let args = if !text(args,"paperId").is_empty() { journal_args(&self.paper(text(args,"paperId"))?) } else { args.clone() };
        let base = blank(&args)?;
        let db = self.db.lock().map_err(|_|"SQLite锁失效")?;
        let mut statement = db.prepare("SELECT data FROM journal_records ORDER BY updated_at DESC").map_err(|e|err("期刊信息",e))?;
        let records = statement.query_map([],|row|row.get::<_,String>(0)).map_err(|e|err("期刊信息",e))?
            .collect::<Result<Vec<_>,_>>().map_err(|e|err("期刊信息",e))?
            .iter().map(|data|serde_json::from_str::<Value>(data).map_err(|e|err("期刊信息",e))).collect::<CoreResult<Vec<_>>>()?;
        if !text(&args,"id").is_empty() {
            if let Some(record)=records.iter().find(|record|record["id"]==args["id"]) {return Ok(merge_known_issns(record, &base));}
        }
        if let Some(record)=records.iter().find(|record|record["id"]==base["id"]) {return Ok(merge_known_issns(record, &base));}
        let identifiers = issns(&base["issns"]);
        if !identifiers.is_empty() {
            if let Some(record)=records.iter().find(|record|issns(&record["issns"]).iter().any(|issn|identifiers.contains(issn))) {return Ok(merge_known_issns(record, &base));}
        }
        let named:Vec<&Value>=records.iter().filter(|record|same_title(text(record,"name"),text(&base,"name"))
            && (identifiers.is_empty() || issns(&record["issns"]).is_empty())).collect();
        if named.len()==1 {return Ok(merge_known_issns(named[0], &base));}
        Ok(base)
    }

    fn journal_list(&self) -> CoreResult<Value> {
        let stored = self.json_records("SELECT data FROM journal_records WHERE ?1='' ORDER BY updated_at DESC","")?;
        let mut items = stored["items"].as_array().cloned().unwrap_or_default();
        let papers = self.cached_papers(&json!({"limit":10000}))?;
        for paper in papers["items"].as_array().into_iter().flatten() {
            let args = journal_args(paper);
            if text(&args,"name").is_empty() { continue; }
            let record = self.journal_info(&args)?;
            if !items.iter().any(|value|value["id"]==record["id"]) { items.push(record); }
        }
        items.sort_by_key(|value| text(value,"name").to_lowercase());
        Ok(json!({"items":items,"staleDays":30}))
    }

    fn store_journal(&self, mut record: Value, expected: Option<&str>) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_|"SQLite锁失效")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("期刊信息保存",e))?;
        if let Some(expected) = expected {
            let actual: Option<String> = tx.query_row("SELECT updated_at FROM journal_records WHERE id=?1",[text(&record,"id")],|row|row.get(0)).optional().map_err(|e|err("期刊信息版本",e))?;
            if actual.as_deref().unwrap_or("") != expected { return Err("期刊信息已在另一窗口更新，请重新读取后再保存。".into()); }
        }
        record["updatedAt"] = json!(now());
        tx.execute("INSERT INTO journal_records(id,data,updated_at) VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",params![text(&record,"id"),record.to_string(),text(&record,"updatedAt")]).map_err(|e|err("期刊信息保存",e))?;
        tx.commit().map_err(|e|err("期刊信息保存",e))?;
        Ok(record)
    }

    fn journal_save(&self, args: &Value) -> CoreResult<Value> {
        let mut record = self.journal_info(args)?;
        let previous_name = record["name"].clone();
        let previous_issns = record["issns"].clone();
        if args.get("name").is_some() {
            let checked = blank(args)?;
            record["name"] = checked["name"].clone();
        }
        if text(&record,"name").is_empty() { return Err("请填写期刊名称。".into()); }
        if args.get("issns").is_some() {record["issns"]=json!(issns(&args["issns"]));}
        if record["name"] != previous_name || record["issns"] != previous_issns {
            record["candidates"] = json!([]);
            record["matchStatus"] = json!("unknown");
        }
        for key in ["officialUrl","ablesciUrl"] {
            if let Some(value) = args[key].as_str() {
                record[key] = json!(if value.trim().is_empty() { String::new() } else { public_url(value).ok_or("期刊网址应为不含登录信息的 http(s) 地址。")? });
            }
        }
        if args.get("impactFactor").is_some() {
            let input = &args["impactFactor"];
            if input.is_null() { record["impactFactor"]=Value::Null; record["impactFactorStatus"]=json!(if args["notApplicable"]==true {"not-applicable"}else{"unknown"}); }
            else {
                let value = input["value"].as_f64().filter(|v|v.is_finite()&&*v>=0.0&&*v<=1000.0).ok_or("影响因子须为有效非负数；未知时请留空。")?;
                let year = input["year"].as_u64().filter(|year|(1900..=2100).contains(year)).ok_or("请填写该影响因子的指标年份。")?;
                let source_url = public_url(text(input,"sourceUrl")).ok_or("请填写影响因子的来源网址，不能由模型猜测。")?;
                record["impactFactor"] = json!({"value":value,"year":year,"yearKind":input["yearKind"].as_str().unwrap_or("metric-year"),"sourceLabel":input["sourceLabel"].as_str().unwrap_or("用户填写"),"sourceUrl":source_url,"userEntered":true,"verifiedAt":now()});
                record["impactFactorStatus"] = json!("known");
            }
        }
        let exact = url::Url::parse(text(&record,"ablesciUrl")).ok().is_some_and(|url|url.host_str()==Some("www.ablesci.com")&&url.path()=="/journal/detail");
        record["ablesciLinkKind"]=json!(if exact {"exact"}else{"search"});
        record["updateError"]=Value::Null;
        let saved = self.store_journal(record,args.get("expectedUpdatedAt").map(|v|v.as_str().unwrap_or("")))?;
        Ok(json!({"record":saved,"status":"saved","message":"期刊信息已保存到当前工作区。"}))
    }

    fn journal_fetch(&self, address: &str) -> CoreResult<String> {
        let url = url::Url::parse(address).map_err(|e|err("科研通网址",e))?;
        if url.host_str()!=Some("www.ablesci.com") || !matches!(url.path(),"/journal/index"|"/journal/detail") { return Err("自动更新仅读取科研通公开期刊页，请填写正确的期刊详情页。".into()); }
        let response = self.http.get(url).timeout(std::time::Duration::from_secs(20)).header("User-Agent","ResearchWorkbench/0.1.5 (journal information)").send().map_err(|e|err("期刊信息更新",e))?;
        if !response.status().is_success() { return Err(format!("期刊信息来源返回 HTTP {}，旧值已保留。",response.status().as_u16())); }
        if response.content_length().is_some_and(|size|size>5*1024*1024) { return Err("期刊页超过读取上限，旧值已保留。".into()); }
        let bytes = response.bytes().map_err(|e|err("期刊页读取",e))?;
        if bytes.len()>5*1024*1024 { return Err("期刊页超过读取上限，旧值已保留。".into()); }
        String::from_utf8(bytes.to_vec()).map_err(|e|err("期刊页编码",e))
    }

    fn journal_update(&self, args: &Value) -> CoreResult<Value> {
        self.journal_update_with(args, |address| self.journal_fetch(address))
    }

    fn journal_update_with(&self, args: &Value, mut fetch: impl FnMut(&str) -> CoreResult<String>) -> CoreResult<Value> {
        let mut record = self.journal_info(args)?;
        if text(&record,"name").is_empty() { return Err("当前文献没有可确认的期刊名称。".into()); }
        let original_updated = text(&record,"updatedAt").to_string();
        let mut candidates = Vec::new();
        let updated = (|| {
            let exact = if record["ablesciLinkKind"]=="exact" { text(&record,"ablesciUrl").to_string() }
                else {
                    let html = fetch(&search_url(text(&record,"name"),&issns(&record["issns"])))?;
                    candidates = search_candidates(&html, &record)?;
                    if !text(args,"selectedUrl").is_empty() {
                        candidates.iter().find(|candidate| candidate["sourceUrl"] == args["selectedUrl"]).map(|candidate|text(candidate,"sourceUrl").to_string()).ok_or("所选期刊已不在本次可确认的搜索结果中，请重新选择。")?
                    } else { resolve_search(&html,&record)? }
                };
            parse_detail(&fetch(&exact)?,&exact,&record)
        })();
        record["checkedAt"]=json!(now());
        match updated {
            Ok(facts) => {
                let previous = record["impactFactor"].clone();
                let manual_official = !text(&record,"officialUrl").is_empty() && text(&record,"officialSourceUrl").is_empty();
                for (key,value) in facts.as_object().unwrap() {
                    if key=="impactFactor" && previous["userEntered"]==true && args["replaceManual"]!=true { record["onlineImpactFactor"]=value.clone(); continue; }
                    if manual_official && args["replaceManual"]!=true && matches!(key.as_str(),"officialUrl"|"officialSourceUrl") {
                        record[if key=="officialUrl" {"onlineOfficialUrl"} else {"onlineOfficialSourceUrl"}]=value.clone(); continue;
                    }
                    record[key]=value.clone();
                }
                if previous.is_object() && previous!=record["impactFactor"] {
                    let mut history = record["history"].as_array().cloned().unwrap_or_default();
                    history.push(previous); if history.len()>20 {history.remove(0);} record["history"]=json!(history);
                }
                record["updateError"]=Value::Null;
                record["candidates"]=json!([]);
                record["matchStatus"]=json!("confirmed");
                let saved=self.store_journal(record,Some(&original_updated))?;
                Ok(json!({"record":saved,"status":"updated","message":"已核对期刊来源并更新本地记录。用户填写的指标默认保留。"}))
            },
            Err(message) => {
                let needs_selection = candidates.len() > 1 && text(args,"selectedUrl").is_empty();
                record["updateError"]=json!(message);
                if needs_selection {
                    record["candidates"]=json!(candidates);
                    record["matchStatus"]=json!("needs-selection");
                }
                // Failure does not change the value's original update timestamp.
                let mut db=self.db.lock().map_err(|_|"SQLite锁失效")?;
                let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("期刊更新记录",e))?;
                let actual:Option<String>=tx.query_row("SELECT updated_at FROM journal_records WHERE id=?1",[text(&record,"id")],|row|row.get(0)).optional().map_err(|e|err("期刊更新版本",e))?;
                if actual.as_deref().unwrap_or("")!=original_updated {return Err("期刊信息已在另一窗口更新。本次失败回执未覆盖最新数值或来源，请重新读取。".into());}
                tx.execute("INSERT INTO journal_records(id,data,updated_at) VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET data=excluded.data",params![text(&record,"id"),record.to_string(),original_updated]).map_err(|e|err("期刊更新记录",e))?;
                tx.commit().map_err(|e|err("期刊更新记录",e))?;
                Ok(json!({"record":record,"status":if needs_selection {"needs-selection"} else {"failed"},"message":message,"candidates":candidates,"previousValuePreserved":true}))
            }
        }
    }

    fn journal_refresh_papers(&self, args: &Value) -> CoreResult<Value> {
        self.journal_refresh_papers_with(args, |address| {
            let wait = {
                let mut state = self.journal_refresh.lock().map_err(|_| "期刊后台任务锁失效")?;
                state.request_delay(Instant::now())
            };
            if !wait.is_zero() { std::thread::sleep(wait); }
            self.journal_fetch(address)
        })
    }

    fn journal_refresh_papers_with(&self, args: &Value, mut fetch: impl FnMut(&str) -> CoreResult<String>) -> CoreResult<Value> {
        let paper_ids = args["paperIds"].as_array().ok_or("期刊后台核对缺少文献范围。")?;
        let mut records = Vec::new();
        let mut errors = Vec::new();
        for paper_id in paper_ids.iter().filter_map(Value::as_str).collect::<HashSet<_>>() {
            match self.paper(paper_id) {
                Ok(paper) if paper["zoteroStatus"] != "deleted" => {
                    let journal = journal_args(&paper);
                    if text(&journal, "name").is_empty() { continue; }
                    match self.journal_info(&journal) {
                        Ok(record) => records.push(record),
                        Err(reason) => errors.push(json!({"paperId":paper_id,"status":"failed","message":reason})),
                    }
                },
                Ok(_) => {},
                Err(reason) => errors.push(json!({"paperId":paper_id,"status":"failed","message":reason})),
            }
        }
        let groups = group_journals(records);
        let considered = groups.len();
        let mut results = Vec::new();
        let mut skipped = 0;
        for record in groups {
            // Re-read after another refresh may have completed while this task was queued.
            let current = match self.journal_info(&record) {
                Ok(current) => current,
                Err(reason) => { results.push(json!({"id":record["id"],"status":"failed","message":reason,"previousValuePreserved":true})); continue; },
            };
            if !needs_refresh(&current) { skipped += 1; continue; }
            let journal_id = text(&current, "id").to_string();
            {
                let mut state = self.journal_refresh.lock().map_err(|_| "期刊后台任务锁失效")?;
                if !state.in_flight.insert(journal_id.clone()) { skipped += 1; continue; }
            }
            let _lease = RefreshLease { state: &self.journal_refresh, journal_id: journal_id.clone() };
            let current = match self.journal_info(&current) {
                Ok(current) => current,
                Err(reason) => { results.push(json!({"id":journal_id,"status":"failed","message":reason,"previousValuePreserved":true})); continue; },
            };
            if !needs_refresh(&current) {
                skipped += 1;
                continue;
            }
            let result = self.journal_update_with(&current, &mut fetch);
            results.push(match result {
                Ok(result) => result,
                Err(reason) => json!({"id":journal_id,"status":"failed","message":reason,"previousValuePreserved":true}),
            });
        }
        let updated = results.iter().filter(|result| result["status"] == "updated").count();
        let failed = results.len() - updated + errors.len();
        results.extend(errors);
        Ok(json!({"status":if failed>0 {"partial"} else {"completed"},"considered":considered,"updated":updated,"failed":failed,"skipped":skipped,"results":results,"zoteroModified":false}))
    }

    fn journal_bulk_update(&self, args:&Value) -> CoreResult<Value> {
        let mut results=Vec::new();
        let days=args["staleDays"].as_i64().unwrap_or(30).clamp(1,365);
        let limit=args["limit"].as_u64().unwrap_or(20).clamp(1,100) as usize;
        for record in self.journal_list()?["items"].as_array().into_iter().flatten() {
            let fresh=chrono::DateTime::parse_from_rfc3339(text(record,"checkedAt")).ok().is_some_and(|date| (chrono::Utc::now()-date.with_timezone(&chrono::Utc)).num_days()<days);
            if fresh {continue;}
            if results.len()>=limit {break;}
            results.push(self.journal_update(record)?);
        }
        let updated=results.iter().filter(|result|result["status"]=="updated").count();
        Ok(json!({"status":"completed","updated":updated,"failed":results.len()-updated,"results":results}))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn full_name_search_excludes_the_abbreviation_and_preserves_exact_matching() {
        let name = "Computer Methods in Applied Mechanics and Engineering";
        let record = blank(&json!({"name":name})).unwrap();
        let row = r#"<tr><td><a href="https://www.ablesci.com/journal/detail?id=test"><span class="journal-fullname"><span>Computer</span> Methods in Applied Mechanics and Engineering</span><br><span class="journal-abbrname">Comput. Methods Appl. Mech. Eng.</span></a></td><td>0045-7825</td></tr>"#;
        assert_eq!(resolve_search(row, &record).unwrap(), "https://www.ablesci.com/journal/detail?id=test");
        assert!(resolve_search(row, &blank(&json!({"name":"Computer Methods in Applied Mechanics"})).unwrap()).is_err());
        assert!(resolve_search(&format!("{row}{}", row.replace("id=test", "id=other")), &record).is_err());
        let known = blank(&json!({"name":name,"issns":["1111-1111"]})).unwrap();
        assert!(resolve_search(row, &known).is_err());
    }

    #[test]
    fn known_issn_survives_a_previously_cached_name_record() {
        let dir = tempfile::tempdir().unwrap(); let core = Core::open(dir.path()).unwrap();
        let saved = core.call("journal.save", json!({"name":"Test Journal"})).unwrap();
        let args = json!({"name":"Test Journal","id":saved["id"],"issns":["0045-7825"]});
        let result = core.call("journal.info", args).unwrap();
        assert_eq!(result["issns"], json!(["0045-7825"]));
        assert!(text(&result, "ablesciUrl").contains("0045-7825"));
    }
    use super::*;
    #[test]
    fn exact_issn_avoids_partial_title_matches_and_preserves_source_year() {
        let record=blank(&json!({"name":"Science","issns":["0036-8075"]})).unwrap();
        let search=r#"<table><tr><td><a href="/journal/detail?id=wrong">iScience</a></td><td>2589-0042</td></tr><tr><td><a href="/journal/detail?id=right">Science SCIENCE</a></td><td>0036-8075</td></tr></table>"#;
        assert!(resolve_search(search,&record).unwrap().ends_with("id=right"));
        let detail=r#"<h1>Science</h1><table><tr><td>期刊ISSN</td><td>0036-8075 / 1095-9203</td></tr><tr><td>2026最新影响因子 (2026年6月17日发布)</td><td>47.3↑ 1.5</td></tr><tr><td>期刊主页</td><td><a href="https://www.science.org/journal/science">网站</a></td></tr></table>"#;
        let parsed=parse_detail(detail,"https://www.ablesci.com/journal/detail?id=right",&record).unwrap();
        assert_eq!(parsed["impactFactor"]["value"],47.3); assert_eq!(parsed["impactFactor"]["year"],2026);
        assert_eq!(parsed["impactFactor"]["yearKind"],"source-label");
        assert!(parse_detail(&detail.replace("0036-8075","1111-1111"),"https://www.ablesci.com/journal/detail?id=right",&record).is_err());
    }
    #[test]
    fn unknown_is_not_zero_and_manual_records_are_persistent() {
        let dir=tempfile::tempdir().unwrap(); let core=Core::open(dir.path()).unwrap();
        let record=core.call("journal.info",json!({"name":"Test Journal"})).unwrap(); assert!(record["impactFactor"].is_null());
        assert!(core.call("journal.save",json!({"name":"Test Journal","impactFactor":{"value":3.5,"year":2025}})).is_err());
        core.call("journal.save",json!({"name":"Test Journal","impactFactor":{"value":3.5,"year":2025,"sourceUrl":"https://example.org/journal-metrics"},"officialUrl":"https://example.org/journal"})).unwrap();
        drop(core); let core=Core::open(dir.path()).unwrap(); let saved=core.call("journal.info",json!({"name":"Test Journal"})).unwrap();
        assert_eq!(saved["impactFactor"]["value"],3.5); assert_eq!(saved["impactFactor"]["userEntered"],true);
        assert_eq!(saved["officialUrl"],"https://example.org/journal");
    }

    #[test]
    fn refresh_requires_missing_or_expired_metric_and_respects_failure_cooldown() {
        let mut record = blank(&json!({"name":"Science","issns":["0036-8075"]})).unwrap();
        assert!(needs_refresh(&record));
        record["impactFactor"] = json!({"value":47.3,"year":2026});
        record["checkedAt"] = json!(now());
        assert!(!needs_refresh(&record));
        record["checkedAt"] = json!((chrono::Utc::now() - chrono::Duration::days(31)).to_rfc3339());
        assert!(needs_refresh(&record));
        record["impactFactor"] = Value::Null;
        record["checkedAt"] = json!(now());
        assert!(needs_refresh(&record));
        record["updateError"] = json!("HTTP 503");
        assert!(!needs_refresh(&record));
        record["checkedAt"] = json!((chrono::Utc::now() - chrono::Duration::minutes(31)).to_rfc3339());
        assert!(needs_refresh(&record));
        record["impactFactorStatus"] = json!("not-applicable");
        assert!(!needs_refresh(&record));
    }

    #[test]
    fn automatic_request_slots_are_one_second_apart_across_tasks() {
        let mut state=RefreshState::default();let instant=Instant::now();
        assert_eq!(state.request_delay(instant),Duration::ZERO);
        assert_eq!(state.request_delay(instant),Duration::from_secs(1));
        assert_eq!(state.request_delay(instant+Duration::from_millis(250)),Duration::from_millis(1750));
        assert_eq!(state.request_delay(instant+Duration::from_secs(10)),Duration::ZERO);
    }

    #[test]
    fn journal_grouping_joins_print_electronic_aliases_without_partial_titles() {
        let print = blank(&json!({"name":"Science","issns":["0036-8075"]})).unwrap();
        let electronic = blank(&json!({"name":"SCIENCE","issns":["1095-9203"]})).unwrap();
        let both = blank(&json!({"name":"Science","issns":["00368075","1095-9203"]})).unwrap();
        let other = blank(&json!({"name":"iScience","issns":["2589-0042"]})).unwrap();
        let groups = group_journals(vec![print,electronic,other,both]);
        assert_eq!(groups.len(),2);
        let science=groups.iter().find(|record|same_title(text(record,"name"),"Science")).unwrap();
        assert_eq!(issns(&science["issns"]).len(),2);
    }

    fn science_paper(core: &Core, key: &str, title: &str, identifiers: &str) -> String {
        text(&core.save_paper(json!({"key":key,"title":title,"venue":"Science","issn":identifiers,"source":"synthetic"})).unwrap(),"id").to_string()
    }

    fn science_page() -> String {
        r#"<h1>Science</h1><table><tr><td>期刊ISSN</td><td>0036-8075 / 1095-9203</td></tr><tr><td>2026最新影响因子</td><td>47.3</td></tr><tr><td>期刊主页</td><td><a href="https://www.science.org/journal/science">官网</a></td></tr></table>"#.into()
    }

    #[test]
    fn conflict_is_persistent_cooled_and_explicit_selection_remains_available() {
        let dir=tempfile::tempdir().unwrap();let core=Core::open(dir.path()).unwrap();
        let paper=science_paper(&core,"PAPER055","Conflict paper","0036-8075");
        let args=json!({"paperIds":[paper]});
        let search=r#"<table><tr><td><a href="/journal/detail?id=a">Science A</a></td><td>0036-8075</td></tr><tr><td><a href="/journal/detail?id=b">Science B</a></td><td>0036-8075</td></tr></table>"#;
        let mut requests=Vec::new();
        let first=core.journal_refresh_papers_with(&args,|url|{requests.push(url.to_string());Ok(search.into())}).unwrap();
        assert_eq!(requests.len(),1);assert_eq!(first["results"][0]["status"],"needs-selection");
        let repeated=core.journal_refresh_papers_with(&args,|_|panic!("conflict cooldown must prevent another search")).unwrap();
        assert_eq!(repeated["skipped"],1);
        drop(core);let core=Core::open(dir.path()).unwrap();
        let record=core.journal_info(&json!({"paperId":paper})).unwrap();
        assert_eq!(record["candidates"].as_array().unwrap().len(),2);assert_eq!(record["matchStatus"],"needs-selection");
        let mut manual=Vec::new();
        let result=core.journal_update_with(&json!({"id":record["id"],"name":record["name"],"issns":record["issns"],"selectedUrl":"https://www.ablesci.com/journal/detail?id=a"}),|url|{manual.push(url.to_string());Ok(if url.contains("/journal/index"){search.into()}else{science_page()})}).unwrap();
        assert_eq!(result["status"],"updated");assert_eq!(manual.len(),2);assert_eq!(result["record"]["candidates"],json!([]));
        let mut pending=result["record"].clone();pending["candidates"]=json!([{"sourceUrl":"https://www.ablesci.com/journal/detail?id=old"}]);pending["matchStatus"]=json!("needs-selection");
        let pending=core.store_journal(pending,None).unwrap();
        let corrected=core.journal_save(&json!({"id":pending["id"],"name":"Corrected Science"})).unwrap();
        assert_eq!(corrected["record"]["candidates"],json!([]));assert_eq!(corrected["record"]["impactFactor"],pending["impactFactor"]);
        println!("055 conflict: initial_search=1 initial_detail=0 cooled_queries=0 manual_search=1 manual_detail=1");
    }

    #[test]
    fn electronic_issn_and_corrected_name_keep_identity_and_manual_metrics_on_reopen() {
        let dir=tempfile::tempdir().unwrap();let core=Core::open(dir.path()).unwrap();
        let paper=core.save_paper(json!({"key":"EISSN055","title":"Electronic paper","venue":"Science","eISSN":"1095-9203","source":"synthetic"})).unwrap();
        let info=core.journal_info(&json!({"paperId":paper["id"]})).unwrap();
        assert_eq!(info["issns"],json!(["1095-9203"]));
        let saved=core.journal_save(&json!({"name":"Science","issns":["1095-9203"],"impactFactor":{"value":3.5,"year":2024,"sourceUrl":"https://example.org/synthetic"}})).unwrap();
        let id=saved["record"]["id"].clone();
        let corrected=core.journal_save(&json!({"id":id,"name":"Corrected Synthetic Science"})).unwrap();
        assert_eq!(corrected["record"]["id"],id);assert_eq!(corrected["record"]["name"],"Corrected Synthetic Science");
        drop(core);let core=Core::open(dir.path()).unwrap();
        let read=core.journal_info(&json!({"id":id,"name":"Corrected Synthetic Science"})).unwrap();
        assert_eq!(read["name"],"Corrected Synthetic Science");assert_eq!(read["impactFactor"]["value"],3.5);assert_eq!(read["impactFactor"]["year"],2024);assert_eq!(read["impactFactor"]["userEntered"],true);
    }

    #[test]
    fn refresh_queries_each_changed_journal_once_and_reuses_completed_checks() {
        let dir=tempfile::tempdir().unwrap();let core=Core::open(dir.path()).unwrap();
        let one=science_paper(&core,"PAPER001","First paper","0036-8075");
        let two=science_paper(&core,"PAPER002","Second paper","00368075 / 1095-9203");
        let args=json!({"paperIds":[one,two,one]});
        let mut requests=Vec::new();
        let result=core.journal_refresh_papers_with(&args,|address| {
            requests.push(address.to_string());
            if address.contains("/journal/index") { Ok(r#"<table><tr><td><a href="/journal/detail?id=science">Science</a></td><td>0036-8075</td></tr></table>"#.into()) }
            else { Ok(science_page()) }
        }).unwrap();
        assert_eq!(result["considered"],1);assert_eq!(result["updated"],1);assert_eq!(result["failed"],0);
        assert_eq!(requests.len(),2); // One search and one exact detail, shared by both papers.
        let repeated=core.journal_refresh_papers_with(&args,|_|panic!("fresh journal must not be fetched again")).unwrap();
        assert_eq!(repeated["updated"],0);assert_eq!(repeated["skipped"],1);
    }

    #[test]
    fn background_failure_preserves_manual_value_year_and_original_timestamp_on_reopen() {
        let dir=tempfile::tempdir().unwrap();let core=Core::open(dir.path()).unwrap();
        let paper=science_paper(&core,"PAPER001","Manual journal paper","0036-8075");
        let mut record=core.journal_info(&json!({"paperId":paper})).unwrap();
        record["impactFactor"]=json!({"value":3.5,"year":2024,"sourceUrl":"https://example.org/metrics","userEntered":true});
        record["checkedAt"]=json!((chrono::Utc::now()-chrono::Duration::days(31)).to_rfc3339());
        let record=core.store_journal(record,None).unwrap();
        let before=record["impactFactor"].clone();let updated_at=record["updatedAt"].clone();
        let result=core.journal_refresh_papers_with(&json!({"paperIds":[paper]}),|_|Err("科研通返回 HTTP 503".into())).unwrap();
        assert_eq!(result["status"],"partial");assert_eq!(result["failed"],1);assert_eq!(result["zoteroModified"],false);
        assert_eq!(result["results"][0]["record"]["impactFactor"],before);
        assert_eq!(result["results"][0]["record"]["updatedAt"],updated_at);
        drop(core);let core=Core::open(dir.path()).unwrap();
        let reopened=core.journal_info(&json!({"paperId":paper})).unwrap();
        assert_eq!(reopened["impactFactor"],before);assert_eq!(reopened["updatedAt"],updated_at);
        assert!(!reopened["updateError"].is_null());
    }

    #[test]
    fn successful_background_lookup_keeps_manual_metric_and_ignores_concurrent_duplicate() {
        let dir=tempfile::tempdir().unwrap();let core=Core::open(dir.path()).unwrap();
        let paper=science_paper(&core,"PAPER001","Protected journal paper","0036-8075");
        let mut record=core.journal_info(&json!({"paperId":paper})).unwrap();
        record["impactFactor"]=json!({"value":3.5,"year":2024,"userEntered":true});
        record["officialUrl"]=json!("https://example.org/manually-confirmed-journal");
        record["ablesciUrl"]=json!("https://www.ablesci.com/journal/detail?id=science");record["ablesciLinkKind"]=json!("exact");
        let before=record["impactFactor"].clone();core.store_journal(record,None).unwrap();
        let args=json!({"paperIds":[paper]});
        let result=core.journal_refresh_papers_with(&args,|_| {
            let duplicate=core.journal_refresh_papers_with(&args,|_|panic!("in-flight duplicate fetched")).unwrap();
            assert_eq!(duplicate["skipped"],1);
            Ok(science_page())
        }).unwrap();
        assert_eq!(result["updated"],1);
        let saved=&result["results"][0]["record"];
        assert_eq!(saved["impactFactor"],before);assert_eq!(saved["onlineImpactFactor"]["value"],47.3);
        assert_eq!(saved["onlineImpactFactor"]["year"],2026);
        assert_eq!(saved["officialUrl"],"https://example.org/manually-confirmed-journal");
        assert_eq!(saved["onlineOfficialUrl"],"https://www.science.org/journal/science");
    }
}
