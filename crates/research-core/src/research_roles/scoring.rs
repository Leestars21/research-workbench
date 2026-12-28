use crate::{normalized_title, text};
use serde_json::{json, Value};

pub(super) const POLICY_ERROR: &str = "This role requires an explicit configured research-fit policy. Historical records are retained; create or select an explicitly configured role for new scoring.";

pub(super) fn configured_policy(role: &Value) -> bool {
    let policy = &role["researchFitPolicy"];
    policy.is_object() && policy["mode"] == "configured"
        && policy.get("schemaVersion").is_none_or(|version| version.as_u64() == Some(1))
}

fn contains_any(body: &str, terms: &Value) -> bool {
    terms
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|term| body.contains(&term.to_lowercase()))
}
fn round(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}
pub(super) fn normalized_doi(value: &str) -> String {
    let mut value = value.trim().trim_matches(['<', '>']).to_lowercase();
    if let Some(rest) = value.strip_prefix("doi:") {
        value = rest.trim().to_string();
    }
    for prefix in [
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
        "doi.org/",
        "dx.doi.org/",
    ] {
        if let Some(rest) = value.strip_prefix(prefix) {
            value = rest.to_string();
            break;
        }
    }
    value = value.trim().trim_end_matches(['.', ',', ';']).to_string();
    while value.ends_with(')')
        && value.chars().filter(|c| *c == ')').count() > value.chars().filter(|c| *c == '(').count()
    {
        value.pop();
    }
    value
}

fn definite_identity(left: &Value, right: &Value) -> bool {
    let a = normalized_doi(text(left, "doi"));
    let b = normalized_doi(text(right, "doi"));
    if !a.is_empty() && !b.is_empty() {
        return a == b;
    }
    let title = normalized_title(text(left, "title"));
    if title.is_empty() || title != normalized_title(text(right, "title")) {
        return false;
    }
    let author_a = first_author(left);
    let author_b = first_author(right);
    let conflict = (!author_a.is_empty() && !author_b.is_empty() && author_a != author_b)
        || left["year"]
            .as_i64()
            .zip(right["year"].as_i64())
            .is_some_and(|(a, b)| a != b);
    !conflict
}

fn related_doi(value: &Value, doi: &str) -> bool {
    if doi.is_empty() {
        return false;
    }
    match value {
        Value::String(value) => normalized_doi(value) == doi,
        Value::Array(values) => values.iter().any(|value| related_doi(value, doi)),
        Value::Object(values) => values.values().any(|value| related_doi(value, doi)),
        _ => false,
    }
}

fn suspected_identity(left: &Value, right: &Value) -> bool {
    if definite_identity(left, right) {
        return false;
    }
    let a = normalized_title(text(left, "title"));
    let b = normalized_title(text(right, "title"));
    (!a.is_empty() && a == b)
        || similar_title(text(left, "title"), text(right, "title"))
        || related_doi(&left["relations"], &normalized_doi(text(right, "doi")))
        || related_doi(&right["relations"], &normalized_doi(text(left, "doi")))
}

fn configured_fit(paper: &Value, role: &Value) -> Value {
    let body = format!("{} {}", text(paper, "title"), text(paper, "abstract")).to_lowercase();
    let mut hits = Vec::new();
    let mut score: f64 = 0.0;
    for group in role["queryGroups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|group| group["enabled"] == true)
    {
        for term in group["terms"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let words = term
                .split(|c: char| !c.is_alphanumeric())
                .map(str::to_lowercase)
                .filter(|word| {
                    word.chars().count() > 2
                        && ![
                            "and", "the", "with", "for", "from", "using", "based", "paper",
                            "review",
                        ]
                        .contains(&word.as_str())
                })
                .collect::<Vec<_>>();
            if words.is_empty() {
                continue;
            }
            let matched = words
                .iter()
                .filter(|word| body.contains(word.as_str()))
                .count();
            let ratio = matched as f64 / words.len() as f64;
            if matched >= 2 && ratio >= 0.5 || body.contains(&term.to_lowercase()) {
                hits.push(json!({"group":group["id"],"query":term,"matchedWords":matched,"queryWords":words.len()}));
                score = score.max((6.0 + ratio * 3.0).min(9.0));
            }
        }
    }
    let deferred = contains_any(&body, &role["deferredTopics"]);
    let scope = if deferred {
        "future_extension"
    } else if score > 0.0 {
        "current_core"
    } else {
        "outside_research_scope"
    };
    if deferred {
        score = score.min(5.5);
    }
    if text(paper, "abstract").is_empty() {
        score = score.min(6.5);
    }
    json!({"scope":scope,"score":round(score),"primaryStageFit":false,"stages":[],"purposes":["依据本角色检索组取得主题线索；方法身份、公式与验证终点须由实际证据审核"],"signals":hits,"policy":"configured","evidenceLevel":if text(paper,"abstract").is_empty(){"title-only"}else{"title-and-abstract"},"fullTextVerified":false})
}
fn similar_title(left: &str, right: &str) -> bool {
    let a = normalized_title(left).chars().collect::<Vec<_>>();
    let b = normalized_title(right).chars().collect::<Vec<_>>();
    if a.len().min(b.len()) <= 35 || a.len().abs_diff(b.len()) > a.len().max(b.len()) / 20 {
        return false;
    }
    let mut previous = (0..=b.len()).collect::<Vec<_>>();
    for (i, x) in a.iter().enumerate() {
        let mut current = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            current.push(
                (current[j] + 1)
                    .min(previous[j + 1] + 1)
                    .min(previous[j] + usize::from(x != y)),
            );
        }
        previous = current;
    }
    previous[b.len()] as f64 / a.len().max(b.len()) as f64 <= 0.05
}

pub(super) fn first_author(paper: &Value) -> String {
    let named = text(paper, "firstAuthorFamily");
    if !named.is_empty() {
        return normalized_title(named);
    }
    let first = paper["authors"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .unwrap_or("");
    let surname = if let Some((family, _)) = first.split_once(',') {
        family
    } else {
        first.split_whitespace().last().unwrap_or("")
    };
    normalized_title(surname)
}
pub(super) fn title_key(paper: &Value) -> String {
    format!(
        "{}|{}|{}",
        normalized_title(text(paper, "title")),
        first_author(paper),
        paper["year"]
    )
}

pub(super) fn journal_record<'a>(paper: &Value, records: &'a Value) -> Option<&'a Value> {
    let venue = normalized_title(text(paper, "venue"));
    let issn = paper["issn"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|s| s.to_lowercase().replace('-', ""))
        .collect::<Vec<_>>();
    let items = records.as_array()?;
    let chosen = [
        paper["journalRecordId"].as_str(),
        paper["journalId"].as_str(),
        paper["journalInfo"]["id"].as_str(),
    ]
    .into_iter()
    .flatten()
    .find(|id| !id.is_empty());
    if let Some(chosen) = chosen {
        if let Some(record) = items.iter().find(|record| text(record, "id") == chosen) {
            return Some(record);
        }
    }
    let exact = items
        .iter()
        .filter(|record| {
            ["issn", "eissn"].iter().any(|key| {
                record[*key]
                    .as_str()
                    .is_some_and(|s| issn.contains(&s.to_lowercase().replace('-', "")))
            }) || record["issns"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .any(|s| issn.contains(&s.to_lowercase().replace('-', "")))
        })
        .collect::<Vec<_>>();
    if exact.len() == 1 {
        return exact.first().copied();
    }
    if exact.len() > 1 {
        return None;
    }
    let named = items
        .iter()
        .filter(|record| {
            ["name", "title", "journal"]
                .iter()
                .filter_map(|key| record[*key].as_str())
                .any(|s| !venue.is_empty() && normalized_title(s) == venue)
        })
        .collect::<Vec<_>>();
    if named.len() == 1 {
        named.first().copied()
    } else {
        None
    }
}

fn impact_factor(paper: &Value, role: &Value, records: &Value) -> Value {
    let kind = text(paper, "documentType");
    let not_journal = matches!(
        kind,
        "preprint"
            | "proceedings-article"
            | "conference-paper"
            | "conference"
            | "posted-content"
            | "book"
            | "book-chapter"
            | "dataset"
    );
    let record = journal_record(paper, records);
    let metric = record.map(|r| &r["impactFactor"]);
    let known = metric.filter(|m| {
        m["value"]
            .as_f64()
            .is_some_and(|v| v.is_finite() && v >= 0.0)
            && m["year"].as_u64().is_some()
            && !text(m, "sourceUrl").is_empty()
    });
    let policy = &role["impactFactorPolicy"];
    let mode = text(policy, "mode");
    let minimum = policy["minimum"].as_f64();
    let eligible = not_journal
        || mode != "strict"
        || match known {
            Some(m) => m["value"].as_f64().unwrap() >= minimum.unwrap_or(0.0),
            None => text(policy, "unknownAction") == "keep",
        };
    json!({"mode":mode,"eligible":eligible,"value":if not_journal {Value::Null}else{known.map(|m|m["value"].clone()).unwrap_or(Value::Null)},"year":known.map(|m|m["year"].clone()),"sourceUrl":known.map(|m|m["sourceUrl"].clone()),"userEntered":known.map(|m|m["userEntered"].clone()),"verificationStatus":if not_journal{"not-applicable"}else if known.is_some(){"recorded-with-source"}else{"unknown"},"journalRecord":record,"threshold":minimum})
}

fn journal_bonus(paper: &Value, role: &Value) -> f64 {
    let venue = normalized_title(text(paper, "venue"));
    for (tier, points) in [("high", 1.5), ("medium", 1.0), ("additional", 0.5)] {
        if role["journalPreferences"][tier]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|name| !venue.is_empty() && normalized_title(name) == venue)
        {
            return points;
        }
    }
    0.0
}

pub(super) fn research_fit(paper: &Value, role: &Value) -> Value {
    if !configured_policy(role) {
        return json!({"policy":"unavailable","error":POLICY_ERROR});
    }
    configured_fit(paper, role)
}

fn main_scores(paper: &Value, role: &Value) -> (f64, f64, Value, f64) {
    let fit = configured_fit(paper, role);
    let score = fit["score"].as_f64().unwrap_or(0.0);
    let reading = (score + journal_bonus(paper, role)).min(10.0);
    let weights = &role["weights"];
    let total = round(
        weights["keyword"].as_f64().unwrap_or(0.2) * score
            + weights["reading_value"].as_f64().unwrap_or(0.2) * reading
            + weights["research_fit"].as_f64().unwrap_or(0.6) * score,
    );
    (score, reading, fit, total)
}

fn main_domain(paper: &Value, _role: &Value, _fit: &Value) -> (&'static str, String) {
    if text(paper, "abstract").is_empty() {
        ("manual", "缺少摘要，专项方法与材料身份待核实".into())
    } else {
        (
            "include",
            "按本角色检索组取得专项主题线索，尚须实际证据审核".into(),
        )
    }
}

pub(super) fn screen(paper: &Value, role: &Value, run: &Value) -> Value {
    if !configured_policy(role) {
        return json!({"id":paper["id"],"screeningStatus":"blocked-policy","screeningReason":POLICY_ERROR,"selected":false});
    }
    let extension = text(role, "track") == "extension";
    let (keyword, reading, fit, total) = main_scores(paper, role);
    let (score, details, mut grade, domain) =
        (
            total,
            Value::Null,
            format!(
                "{}{}",
                if extension { "X" } else { "" },
                if total >= 7.0 {
                    "A"
                } else if total >= 5.0 {
                    "B"
                } else if total >= 3.0 {
                    "C"
                } else {
                    "D"
                }
            ),
            main_domain(paper, role, &fit),
        );
    let doi = normalized_doi(text(paper, "doi"));
    let library = run["librarySnapshot"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| definite_identity(paper, item));
    let possible_library = run["librarySnapshot"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| suspected_identity(paper, item));
    let decision = run["decisionSnapshot"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["label"] == "skip" && definite_identity(paper, item));
    let diary = run["diarySnapshot"]["records"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| definite_identity(paper, entry));
    let possible_diary = if diary.is_none() {
        run["diarySnapshot"]["records"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| suspected_identity(paper, entry))
    } else {
        None
    };
    let history_matches = run["historySnapshot"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| definite_identity(paper, entry))
        .collect::<Vec<_>>();
    let possible_history = run["historySnapshot"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| suspected_identity(paper, entry));
    let previously_recommended = history_matches
        .iter()
        .any(|entry| entry["historyState"] == "previously-recommended");
    let previously_read = history_matches
        .iter()
        .any(|entry| entry["readPreviously"] == true);
    let user_excluded = paper["userDecision"]["action"] == "exclude" || decision.is_some()
        || history_matches
            .iter()
            .any(|entry| entry["explicitUserExcluded"] == true);
    let inventory_verified = run["librarySnapshot"]["complete"] == true
        && run["librarySnapshot"]["libraryVersion"].as_i64().is_some()
        && run["librarySnapshot"]["inventoryVerified"] != false;
    let early_exception = role["earlyPaperExceptions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|exception| definite_identity(paper, exception));
    let if_decision = impact_factor(paper, role, &run["journalRecords"]);
    let body = format!("{} {}", text(paper, "title"), text(paper, "abstract")).to_lowercase();
    let mut status = if matches!(grade.as_str(), "D" | "XD") {
        "archived"
    } else {
        "included"
    };
    let mut reason = domain.1.clone();
    let current_year = run["currentYear"].as_i64().unwrap_or(2026);
    let publication = paper["year"].as_i64();
    let current_date = chrono::NaiveDate::parse_from_str(text(run, "currentDate"), "%Y-%m-%d").ok();
    let publication_date = chrono::NaiveDate::parse_from_str(
        text(paper, "publicationDate")
            .split('T')
            .next()
            .unwrap_or(""),
        "%Y-%m-%d",
    )
    .ok();
    let future = current_date
        .zip(publication_date)
        .is_some_and(|(today, published)| published > today)
        || publication.is_some_and(|year| year > current_year);
    let days = role["lookbackDays"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .max()
        .unwrap_or(1825);
    let cutoff = current_date.map(|today| super::workflow::cutoff(role, today, days));
    let out_of_window = match cutoff.zip(publication_date) {
        Some((from, published)) => published < from,
        None => publication.is_some_and(|year| {
            year < cutoff
                .map(|date| chrono::Datelike::year(&date) as i64)
                .unwrap_or(current_year - (days + 365) / 366)
        }),
    };
    if out_of_window && early_exception.is_none() {
        status = "excluded";
        reason = "超过本角色实际检索日期范围".into();
    } else if future {
        status = "manual-review";
        reason = "发表日期晚于本次检索日期，需核对预发表与正式出版信息；暂不计入新候选配额".into();
    } else if contains_any(&body, &role["excludedTerms"]) {
        status = "excluded";
        reason = "命中角色排除词".into();
    } else if role["requiredTerms"]
        .as_array()
        .is_some_and(|items| !items.is_empty())
        && !contains_any(&body, &role["requiredTerms"])
    {
        status = "excluded";
        reason = "未命中角色纳入词".into();
    } else if !extension && domain.0 == "exclude" {
        status = "excluded";
    } else if library.is_some() {
        status = if extension {
            "already-in-library"
        } else {
            "excluded"
        };
        reason = "已存在于本次实时核对的Zotero库".into();
        if extension {
            grade = "XZ".into();
        }
    } else if possible_library.is_some() {
        status = "manual-review";
        reason = "当前Zotero库有近似题名或相关版本，默认不作为新推荐；请核对身份".into();
    } else if user_excluded {
        status = "excluded";
        reason = "命中此前用户明确跳过的决定".into();
    } else if doi.is_empty() && text(paper, "stableUrl").is_empty() {
        status = if extension && score >= 3.0 {
            "manual-review"
        } else {
            "excluded"
        };
        reason = "缺少DOI或稳定文献链接".into();
    } else if diary.is_some() {
        status = "excluded";
        reason = "已记录在阅读日记中；记录不等于完成全文阅读".into();
    } else if possible_diary.is_some() {
        status = "manual-review";
        reason = "阅读日记有近似标题，需人工核对身份；不计新候选配额".into();
    } else if previously_recommended || previously_read {
        status = "excluded";
        reason = "已有历史推荐或阅读记录，不重复计为本次新推荐".into();
    } else if possible_history.is_some() {
        status = "manual-review";
        reason = "历史调研有疑似同篇或版本记录，默认不计新推荐".into();
    } else if early_exception.is_some() {
        status = "method-reference";
        reason = format!(
            "明确配置的早期方法论文例外，不占新核心配额：{}",
            text(early_exception.unwrap(), "reason")
        );
    } else if if_decision["eligible"] == false {
        status = "excluded";
        reason = "未达到本角色明确设置的JIF规则".into();
    } else if domain.0 == "manual" {
        status = "manual-review";
    } else if extension && domain.0 == "exclude" {
        status = "archived";
    } else if !role["includeConferences"].as_bool().unwrap_or(true)
        && matches!(
            text(paper, "documentType"),
            "proceedings-article" | "conference-paper" | "conference"
        )
    {
        status = "excluded";
        reason = "本角色不纳入会议论文".into();
    } else if !role["includePreprints"].as_bool().unwrap_or(true)
        && matches!(text(paper, "documentType"), "preprint" | "posted-content")
    {
        status = "excluded";
        reason = "本角色不纳入预印本".into();
    } else if !extension && paper["authors"].as_array().is_none_or(Vec::is_empty) {
        status = "manual-review";
        reason = "作者信息缺失，需要核对发表身份".into();
    } else if !extension && fit["scope"] == "method_reference" {
        status = "method-reference";
        reason = "可迁移统计方法，不占新核心A配额".into();
    } else if !extension
        && matches!(
            text(&fit, "scope"),
            "future_extension" | "outside_research_scope"
        )
    {
        status = "deferred";
        reason = "当前阶段暂缓，保留方法储备".into();
    }
    if extension && !doi.is_empty() && doi == normalized_doi(text(&role["seed"], "doi")) {
        status = seed_screening_status(&run["decisionSnapshot"]["seedReported"]);
        grade = "XS".into();
        reason = "用户指定的一次性方法种子，不计入新XA/XB配额".into();
    }
    if status == "included"
        && (!inventory_verified
            || (!text(role, "diaryPath").is_empty() && run["diarySnapshot"]["available"] != true)
            || run["decisionSnapshot"]["complete"] != true
            || run["historySnapshot"]["complete"] == false)
    {
        status = "identity-pending";
        reason = "库、阅读日记或历史决定未完整核对，暂不计入新候选配额".into();
    }
    let mut output = paper.clone();
    for (key,value) in json!({"roleGrade":grade,"screeningStatus":status,"screeningReason":reason,"relevanceScore":score,"keywordScore":keyword,"readingValueScore":reading,"researchFit":fit,"extensionSignals":details,"ifDecision":if_decision,"journalInfo":if_decision["journalRecord"],"inLibrary":library.is_some(),"matchedZoteroKey":library.map(|p|p["key"].clone()),"matchedZoteroPaperId":library.map(|p|p["id"].clone()),"diaryMatch":diary,"userSkipMatched":decision.is_some(),"evidenceLevel":if text(paper,"abstract").is_empty(){"title-only"}else{"metadata-abstract"},"fullTextRead":false,"selected":false}).as_object().unwrap() {output[key]=value.clone();}
    output["possibleDiaryMatch"] = possible_diary.cloned().unwrap_or(Value::Null);
    output["possibleLibraryMatch"] = possible_library.cloned().unwrap_or(Value::Null);
    output["historyMatches"] = json!(history_matches);
    output["possibleHistoryMatch"] = possible_history.cloned().unwrap_or(Value::Null);
    let mut states = Vec::new();
    for (condition, state) in [
        (library.is_some(), "already-in-library"),
        (diary.is_some(), "diary-recorded"),
        (previously_read, "already-read"),
        (previously_recommended, "previously-recommended"),
        (user_excluded, "user-excluded"),
        (
            possible_library.is_some() || possible_diary.is_some() || possible_history.is_some(),
            "suspected-duplicate",
        ),
        (!inventory_verified, "inventory-unverified"),
        (
            inventory_verified && library.is_none() && possible_library.is_none(),
            "confirmed-not-in-library",
        ),
    ] {
        if condition {
            states.push(state);
        }
    }
    output["literatureStates"] = json!(states);
    output["inventoryVerified"] = json!(inventory_verified);
    output["noveltyVerified"] = json!(
        inventory_verified
            && library.is_none()
            && possible_library.is_none()
            && !user_excluded
            && diary.is_none()
            && possible_diary.is_none()
            && !previously_read
            && !previously_recommended
            && possible_history.is_none()
            && run["historySnapshot"]["complete"] != false
            && run["decisionSnapshot"]["complete"] == true
            && (text(role, "diaryPath").is_empty() || run["diarySnapshot"]["available"] == true)
    );
    output["earlyPaperException"] = early_exception.cloned().unwrap_or(Value::Null);
    output["fullTextRead"] = json!(run["reads"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|read| read["paperId"] == paper["id"])
        .is_some_and(|read| read["status"] == "completed"
            && read["truncated"] != true
            && read["outputTruncated"] != true));
    output["inRoleLibraryScope"] = json!(library.is_some_and(|paper| paper["inRoleScope"] == true));
    output["publicationDateStatus"] = json!(if publication_date.is_some() {
        "exact-date"
    } else if publication.is_some() {
        "year-only"
    } else {
        "unconfirmed"
    });
    output
}

pub(super) fn select(items: &mut [Value], role: &Value) -> Value {
    if !configured_policy(role) {
        return json!({"selected":0,"blockedPolicy":true,"error":POLICY_ERROR});
    }
    for paper in items.iter_mut() {
        paper["selected"] = json!(false);
        if let Some(fields) = paper.as_object_mut() {
            fields.remove("selectionLabel");
        }
    }
    let extension = text(role, "track") == "extension";
    items.sort_by(|a, b| {
        let high_if = if text(&role["impactFactorPolicy"], "mode") == "prefer-high" {
            b["ifDecision"]["value"]
                .as_f64()
                .unwrap_or(-1.0)
                .total_cmp(&a["ifDecision"]["value"].as_f64().unwrap_or(-1.0))
        } else {
            std::cmp::Ordering::Equal
        };
        let ordering = if extension {
            high_if
                .then_with(|| {
                    b["relevanceScore"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .total_cmp(&a["relevanceScore"].as_f64().unwrap_or(0.0))
                })
                .then_with(|| {
                    b["extensionSignals"]["transferHits"]
                        .as_array()
                        .map(Vec::len)
                        .cmp(
                            &a["extensionSignals"]["transferHits"]
                                .as_array()
                                .map(Vec::len),
                        )
                })
        } else {
            high_if
                .then_with(|| {
                    b["researchFit"]["primaryStageFit"]
                        .as_bool()
                        .cmp(&a["researchFit"]["primaryStageFit"].as_bool())
                })
                .then_with(|| {
                    b["researchFit"]["score"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .total_cmp(&a["researchFit"]["score"].as_f64().unwrap_or(0.0))
                })
                .then_with(|| {
                    b["readingValueScore"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .total_cmp(&a["readingValueScore"].as_f64().unwrap_or(0.0))
                })
                .then_with(|| {
                    b["relevanceScore"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .total_cmp(&a["relevanceScore"].as_f64().unwrap_or(0.0))
                })
        };
        ordering
            .then_with(|| b["year"].as_i64().cmp(&a["year"].as_i64()))
            .then_with(|| text(a, "title").cmp(text(b, "title")))
    });
    let grades = if extension {
        vec!["XA", "XB", "XC"]
    } else {
        vec!["A", "B", "C"]
    };
    let mut total = 0;
    let maximum = role["maximumTotalDisplay"].as_u64().unwrap_or(6) as usize;
    let mut counts = serde_json::Map::new();
    for grade in &grades {
        let cap = role["maximumDisplay"][*grade].as_u64().unwrap_or(0) as usize;
        let mut count = 0;
        for paper in items.iter_mut().filter(|p| {
            p["roleGrade"] == *grade
                && p["screeningStatus"] == "included"
                && p["noveltyVerified"] == true
                && !matches!(text(&p["userDecision"], "action"), "ignore" | "pending" | "exclude")
        }) {
            if count >= cap || total >= maximum {
                continue;
            }
            count += 1;
            total += 1;
            paper["selected"] = json!(true);
            paper["selectionLabel"] = json!(format!("{grade}{count}"));
        }
        counts.insert((*grade).into(), json!(count));
    }
    let missing=role["minimumTargets"].as_object().into_iter().flatten().filter_map(|(grade,min)| {
        let required=min.as_u64().unwrap_or(0);let actual=counts.get(grade).and_then(Value::as_u64).unwrap_or(0);
        (actual<required).then(||json!({"grade":grade,"required":required,"actual":actual,"missing":required-actual}))
    }).collect::<Vec<_>>();
    json!({"selected":total,"counts":counts,"missing":missing,"targetsMet":missing.is_empty(),"rule":"independent-track-no-quota-padding"})
}

fn seed_screening_status(reported: &Value) -> &'static str {
    match reported.as_bool() {
        Some(false) => "seed-reference",
        Some(true) => "seed-already-reported",
        None => "identity-pending",
    }
}
