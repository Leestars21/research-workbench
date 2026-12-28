//! Module tasks keep their own provenance and results without extending reading sessions.
use crate::{err, hash, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Map, Value};

mod pending;
mod artifacts;

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS model_runs(id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,module TEXT NOT NULL,object_id TEXT NOT NULL DEFAULT '',project_id TEXT NOT NULL DEFAULT '',state TEXT NOT NULL,revision INTEGER NOT NULL DEFAULT 1,request_fingerprint TEXT NOT NULL,data TEXT NOT NULL,started_at TEXT NOT NULL,updated_at TEXT NOT NULL,completed_at TEXT);
CREATE INDEX IF NOT EXISTS model_runs_origin ON model_runs(module,object_id,updated_at,id);
CREATE INDEX IF NOT EXISTS model_runs_project ON model_runs(project_id,updated_at,id);
CREATE TABLE IF NOT EXISTS native_agent_turns(run_id TEXT PRIMARY KEY,revoked INTEGER NOT NULL DEFAULT 0,data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS native_agent_attempts(attempt_id TEXT PRIMARY KEY NOT NULL,run_id TEXT NOT NULL REFERENCES model_runs(id),workspace_id TEXT NOT NULL,turn_index INTEGER NOT NULL CHECK(turn_index>=0),state TEXT NOT NULL CHECK(state IN ('reserved','consumed','response','unknown','tool-ready','completed')),revision INTEGER NOT NULL DEFAULT 1 CHECK(revision>0),run_revision INTEGER NOT NULL,request_fingerprint TEXT NOT NULL,route TEXT NOT NULL,created_at TEXT NOT NULL,consumed_at TEXT,settled_at TEXT,response_calls TEXT NOT NULL DEFAULT '[]');
CREATE UNIQUE INDEX IF NOT EXISTS native_agent_attempt_turn ON native_agent_attempts(run_id,turn_index);
CREATE UNIQUE INDEX IF NOT EXISTS native_agent_attempt_active ON native_agent_attempts(run_id) WHERE state IN ('reserved','consumed','response','unknown');
"#;

const MAX_RECORD_BYTES: usize = 5 * 1024 * 1024;

pub(crate) fn schema_complete(db: &Connection) -> CoreResult<bool> {
    let kind: Option<String> = db.query_row("SELECT type FROM sqlite_master WHERE name='native_agent_attempts'", [], |row| row.get(0)).optional().map_err(|e|err("原生尝试结构检查",e))?;
    if kind.as_deref()!=Some("table") { return Ok(false); }
    let table_sql:String=db.query_row("SELECT sql FROM sqlite_master WHERE name='native_agent_attempts'",[],|row|row.get(0)).map_err(|e|err("原生尝试定义检查",e))?;
    let expected_table=SCHEMA.lines().find(|line|line.starts_with("CREATE TABLE IF NOT EXISTS native_agent_attempts(")).ok_or("原生尝试定义缺失。")?;
    // SQLite stores our controlled DDL without IF NOT EXISTS or the final semicolon.
    // Keep quoted state/default literals exact; SQL-keyword normalization would weaken them.
    if table_sql!=expected_table.replace(" IF NOT EXISTS","").trim_end_matches(';') {return Ok(false);}
    for (name,kind,required) in [("attempt_id","TEXT",1),("run_id","TEXT",1),("workspace_id","TEXT",1),("turn_index","INTEGER",1),("state","TEXT",1),("revision","INTEGER",1),("run_revision","INTEGER",1),("request_fingerprint","TEXT",1),("route","TEXT",1),("created_at","TEXT",1),("consumed_at","TEXT",0),("settled_at","TEXT",0),("response_calls","TEXT",1)] {
        let column: Option<(String,i64,i64)> = db.query_row("SELECT type,\"notnull\",pk FROM pragma_table_info('native_agent_attempts') WHERE name=?1",[name],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional().map_err(|e|err("原生尝试字段检查",e))?;
        if column.as_ref().is_none_or(|(actual,not_null,pk)|actual!=kind||*not_null!=required||*pk!=(if name=="attempt_id"{1}else{0})) { return Ok(false); }
    }
    for (index,columns,partial) in [("native_agent_attempt_turn",vec!["run_id","turn_index"],0),("native_agent_attempt_active",vec!["run_id"],1)] {
        let flags: Option<(i64,i64)> = db.query_row("SELECT \"unique\",partial FROM pragma_index_list('native_agent_attempts') WHERE name=?1",[index],|row|Ok((row.get(0)?,row.get(1)?))).optional().map_err(|e|err("原生尝试唯一索引检查",e))?;
        if flags!=Some((1,partial)) { return Ok(false); }
        let mut statement=db.prepare("SELECT name FROM pragma_index_info(?1) ORDER BY seqno").map_err(|e|err("原生尝试索引字段检查",e))?;
        let actual=statement.query_map([index],|row|row.get::<_,String>(0)).map_err(|e|err("原生尝试索引字段检查",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("原生尝试索引字段检查",e))?;
        if actual!=columns { return Ok(false); }
    }
    let active_sql:String=db.query_row("SELECT sql FROM sqlite_master WHERE name='native_agent_attempt_active'",[],|row|row.get(0)).map_err(|e|err("原生尝试活动索引检查",e))?;
    let expected_active=SCHEMA.lines().find(|line|line.starts_with("CREATE UNIQUE INDEX IF NOT EXISTS native_agent_attempt_active ")).ok_or("原生尝试活动索引定义缺失。")?;
    if active_sql!=expected_active.replace(" IF NOT EXISTS","").trim_end_matches(';') { return Ok(false); }
    for column in ["id","workspace_id","module","object_id","project_id","state","revision","request_fingerprint","data","started_at","updated_at","completed_at"] {
        if !crate::has_column(db,"model_runs",column)? { return Ok(false); }
    }
    for (index, columns) in [("model_runs_origin",vec!["module","object_id","updated_at","id"]),("model_runs_project",vec!["project_id","updated_at","id"])] {
        let mut statement=db.prepare("SELECT name FROM pragma_index_info(?1) ORDER BY seqno").map_err(|error|err("任务记录索引检查",error))?;
        let actual=statement.query_map([index],|row|row.get::<_,String>(0)).map_err(|error|err("任务记录索引检查",error))?.collect::<Result<Vec<_>,_>>().map_err(|error|err("任务记录索引检查",error))?;
        if actual!=columns { return Ok(false); }
    }
    Ok(true)
}

fn record_size(value: &Value) -> CoreResult<()> {
    if value.to_string().len() > MAX_RECORD_BYTES { return Err("任务记录超过 5MB；原历史已保留，请缩小本次资料。".into()); }
    Ok(())
}

pub(super) fn evidence_receipt(value: &Value) -> CoreResult<Value> {
    const COUNTS: &[&str] = &["items", "linkedPages", "withoutPageLink", "abstractOnly", "evidenceCharacters", "equationLinkedPages", "partLinkedPages"];
    const BUDGET_COUNTS: &[&str] = &["limitCharacters", "scientificCharacters", "omittedPassages", "omittedCharacters", "serializedCharacters", "serializedLimitCharacters", "promptCharacters", "promptLimitCharacters", "readingRecordSentCharacters", "readingRecordOmittedCharacters", "candidateOmittedCount"];
    const REFERENCES: &[&str] = &["providedReferences", "omittedReferences", "omittedPassageReferences"];
    let fields = value.as_object().ok_or("实际资料回执必须为对象。")?;
    if value.to_string().len() > 256 * 1024 { return Err("实际资料回执超过 256KB，原结果保留。".into()); }
    let count = |value: &Value| value.as_u64().is_some_and(|number| number <= 9_007_199_254_740_991);
    for (key, value) in fields {
        if COUNTS.contains(&key.as_str()) {
            if !count(value) { return Err(format!("实际资料回执 {key} 必须为非负整数。")); }
        } else if key == "readingBudget" {
            let budget = value.as_object().ok_or("实际资料覆盖回执必须为对象。")?;
            for (key, value) in budget {
                if BUDGET_COUNTS.contains(&key.as_str()) {
                    if !count(value) { return Err(format!("实际资料覆盖 {key} 必须为非负整数。")); }
                } else if REFERENCES.contains(&key.as_str()) {
                    let references = value.as_array().ok_or("实际资料引用回执必须为数组。")?;
                    if references.len() > 4096 || references.iter().any(|reference| !reference.as_str().is_some_and(|reference| !reference.is_empty() && reference.len() <= 256 && !reference.chars().any(char::is_control))) {
                        return Err("实际资料引用回执格式或数量无效，原结果保留。".into());
                    }
                } else { return Err("实际资料覆盖回执含有未支持的原始字段。".into()); }
            }
        } else { return Err("实际资料回执含有未支持的原始字段。".into()); }
    }
    Ok(value.clone())
}

fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut names: Vec<_> = object.keys().collect();
            names.sort();
            let mut sorted = Map::new();
            for name in names { sorted.insert(name.clone(), canonical(&object[name])); }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        _ => value.clone(),
    }
}

pub(crate) fn fingerprint(value: &Value) -> String { hash(canonical(value).to_string().as_bytes()) }

fn cwd_audit(value: &Value) -> CoreResult<Value> {
    if !value.is_object() { return Err("任务工作目录审计必须为对象。".into()); }
    let mut audit=Map::new();
    for key in ["requestedCwd","cwd"] {
        if let Some(value)=value.get(key) { audit.insert(key.into(),crate::agent_identity::working_directory(value)?); }
    }
    if let Some(value)=value.get("cwdConfirmed") {
        if !value.is_null() && !value.is_boolean() {return Err("任务工作目录确认状态必须为布尔值或未知。".into());}
        audit.insert("cwdConfirmed".into(),value.clone());
    }
    if let Some(value)=value.get("cwdSource") {
        let source=value.as_str().filter(|source|!source.is_empty()&&source.len()<=64&&!source.chars().any(char::is_control)).ok_or("任务工作目录来源无效。")?;
        audit.insert("cwdSource".into(),json!(source));
    }
    Ok(Value::Object(audit))
}

fn required_id<'a>(args: &'a Value, key: &str) -> CoreResult<&'a str> {
    let value = text(args, key);
    if !crate::reading::valid_id(value) { return Err(format!("任务记录：{key} 标识无效。")); }
    Ok(value)
}

fn optional_id(value: &Value) -> CoreResult<Value> {
    if value.is_null() || value.as_str() == Some("") { return Ok(Value::Null); }
    let value = value.as_str().filter(|value| crate::reading::valid_id(value)).ok_or("任务来源标识无效。")?;
    Ok(json!(value))
}

fn project(value: &Value, keys: &[&str]) -> Value {
    let mut object = Map::new();
    for key in keys { if let Some(value) = value.get(*key) { object.insert((*key).into(), value.clone()); } }
    Value::Object(object)
}

fn row(db: &Connection, run_id: &str) -> CoreResult<Option<Value>> {
    let raw: Option<(String, String, i64, String, String, String, String, String)> = db.query_row("SELECT data,state,revision,request_fingerprint,workspace_id,module,object_id,project_id FROM model_runs WHERE id=?1", [run_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?, row.get(7)?))).optional().map_err(|error| err("任务记录读取", error))?;
    raw.map(|(raw, state, revision, request_fingerprint, workspace_id, module, object_id, project_id)| {
        let run: Value = serde_json::from_str(&raw).map_err(|error| err("任务记录损坏，原记录已保留", error))?;
        if run["version"] != 1 || run["id"] != run_id || run["state"] != state || !matches!(state.as_str(),"running"|"completed"|"failed"|"cancelled") || revision<1 || run["revision"].as_i64() != Some(revision) || run["requestFingerprint"] != request_fingerprint || text(&run,"workspaceId")!=workspace_id || text(&run["origin"],"module")!=module || text(&run["origin"],"objectId")!=object_id || text(&run["origin"],"projectId")!=project_id {
            return Err("任务记录版本或身份不一致；未覆盖原记录。".into());
        }
        if !run["target"].is_null() && run["target"]["beforeFingerprint"]!=fingerprint(&run["target"]["before"]) {return Err("任务原内容快照损坏；未覆盖原记录。".into());}
        if run["proposal"].is_object() {
            let original=project(&run["proposal"],&["kind","mode","after","explanation","before"]);
            if run["proposal"]["fingerprint"]!=fingerprint(&original) || run["proposal"]["before"]!=run["target"]["before"] {return Err("任务建议内容指纹不一致；未应用或覆盖原记录。".into());}
        }
        crate::business_tools::validate_trace(&run)?;
        artifacts::validate_reviews(&run)?;
        record_size(&run)?;
        if let Some(receipt) = run["result"].get("evidenceReceipt").filter(|value| !value.is_null()) { evidence_receipt(receipt)?; }
        native_cancellation_revision(&run)?;
        Ok(run)
    }).transpose()
}

pub(crate) fn reading_budget_run(db: &Connection, run_id: &str) -> CoreResult<Value> {
    row(db, run_id)?.ok_or_else(|| "执行预算：关联的模型运行不存在，读取历史未覆盖。".into())
}

pub(crate) fn validate_records(db:&Connection) -> CoreResult<()> {
    let mut statement=db.prepare("SELECT id FROM model_runs").map_err(|error|err("恢复任务记录核验",error))?;
    let ids=statement.query_map([],|row|row.get::<_,String>(0)).map_err(|error|err("恢复任务记录核验",error))?.collect::<Result<Vec<_>,_>>().map_err(|error|err("恢复任务记录核验",error))?;
    for run_id in ids {row(db,&run_id)?.ok_or("恢复任务记录失效。")?;}
    Ok(())
}

fn store(db: &Connection, run: &Value) -> CoreResult<()> {
    record_size(run)?;
    db.execute("INSERT INTO model_runs(id,workspace_id,module,object_id,project_id,state,revision,request_fingerprint,data,started_at,updated_at,completed_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) ON CONFLICT(id) DO UPDATE SET state=excluded.state,revision=excluded.revision,data=excluded.data,updated_at=excluded.updated_at,completed_at=excluded.completed_at",
        params![text(run,"id"),text(run,"workspaceId"),text(&run["origin"],"module"),text(&run["origin"],"objectId"),text(&run["origin"],"projectId"),text(run,"state"),run["revision"].as_i64(),text(run,"requestFingerprint"),run.to_string(),text(run,"startedAt"),text(run,"updatedAt"),run["completedAt"].as_str()]).map_err(|error| err("任务记录保存", error))?;
    Ok(())
}

fn native_attempt_run(db:&Connection,expected:&Value)->CoreResult<Value> {
    let run_id=required_id(expected,"id")?;
    let run=row(db,run_id)?.ok_or("原生尝试缺少原运行，未发送。")?;
    if run["workspaceId"]!=expected["workspaceId"]||run["state"]!="running"||run["request"]["nativeAuthorization"]!=true
        ||run["revision"]!=expected["revision"]||run["requestFingerprint"]!=expected["requestFingerprint"]
        ||run["request"]["route"]["kind"]!="native"||run["request"]["route"]!=expected["request"]["route"] {
        return Err("原生尝试的运行身份、授权或固定目标已变化，未发送。".into());
    }
    let revoked:Option<i64>=db.query_row("SELECT revoked FROM native_agent_turns WHERE run_id=?1",[run_id],|row|row.get(0)).optional().map_err(|e|err("原生尝试撤回检查",e))?;
    if revoked!=Some(0) {return Err("原生运行缺少独占登记或授权已撤回，未发送。".into());}
    Ok(run)
}

fn native_target_record(db:&Connection,provider_id:&str)->CoreResult<Option<Value>> {
    let raw:Option<String>=db.query_row("SELECT value FROM settings WHERE key='apiProviders'",[],|row|row.get(0)).optional().map_err(|e|err("原生目标快照读取",e))?;
    let all:Value=raw.map(|raw|serde_json::from_str(&raw)).transpose().map_err(|e|err("原生目标快照解析",e))?.unwrap_or(Value::Null);
    Ok(all.as_array().into_iter().flatten().find(|provider|text(provider,"id")==provider_id).cloned())
}

fn native_target_matches(record:Option<&Value>,frozen:&Value)->bool {
    let builtin=frozen["builtin"]==true;
    if (record.is_none()&&!builtin)||record.is_some_and(|record|record["id"]!=frozen["id"]||record["enabled"]==false) {return false;}
    // Mirror the immutable builtin fields that provider() excludes from stored overrides.
    let mut effective=json!({"id":frozen["id"],"defaultBaseUrl":frozen["defaultBaseUrl"]});
    for key in ["type","baseUrl","defaultModel","fallbackModel","timeoutSeconds","appId","email","capabilities","authMode"] {
        effective[key]=if builtin&&matches!(key,"type"|"capabilities"){frozen[key].clone()}else{record.map(|record|record[key].clone()).unwrap_or(Value::Null)};
    }
    let revision=record.and_then(|record|record.get("revision")).cloned().unwrap_or(json!("legacy"));
    revision==frozen["revision"]&&record.map(|record|record["credentialRef"].clone()).unwrap_or(Value::Null)==frozen["credentialRef"]
        &&crate::providers::configuration_fingerprint(&effective)==crate::providers::configuration_fingerprint(frozen)
}

fn note(db: &Connection, note_id: &str) -> CoreResult<Value> {
    db.query_row("SELECT id,paper_id,title,content,updated_at FROM notes WHERE id=?1", [note_id], |row| Ok(json!({"id":row.get::<_,String>(0)?,"paperId":row.get::<_,String>(1)?,"title":row.get::<_,String>(2)?,"content":row.get::<_,String>(3)?,"updatedAt":row.get::<_,String>(4)?}))).optional().map_err(|error| err("任务笔记读取", error))?.ok_or_else(|| "要修改的笔记不存在。".into())
}

fn independent_note(db: &Connection, note_id: &str) -> CoreResult<()> {
    let managed: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM reading_notes WHERE note_id=?1)", [note_id], |row| row.get(0)).map_err(|error| err("笔记绑定检查", error))?;
    if managed { return Err("这份笔记由阅读会话管理；请使用会话笔记的人工补充或管理块编辑，不能整体覆盖。".into()); }
    Ok(())
}

fn target_before(db: &Connection, target: &Value, origin: &Value) -> CoreResult<Value> {
    if target.is_null() { return Ok(Value::Null); }
    if !target.is_object() { return Err("修改目标必须为对象。".into()); }
    let kind = text(target,"kind");
    let mode = text(target,"mode");
    if kind == "note" && mode == "create" {
        let paper_id = optional_id(&target["paperId"])?;
        if let Some(paper_id) = paper_id.as_str() {
            let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM papers WHERE id=?1)", [paper_id], |row| row.get(0)).map_err(|error| err("新笔记来源检查", error))?;
            if !exists { return Err("新笔记关联的文献不存在。".into()); }
        }
        return Ok(json!({"kind":"note","mode":"create","paperId":paper_id,"before":null,"beforeFingerprint":fingerprint(&Value::Null)}));
    }
    if mode != "update" || !matches!(kind,"note"|"project") { return Err("此修改目标尚未支持审核保存。".into()); }
    let object_id = required_id(target,"id")?;
    if origin["objectId"].is_string() && origin["objectId"] != object_id { return Err("修改目标与当前业务对象不同。".into()); }
    if crate::local_lifecycle::deleted(db,kind,object_id)? { return Err("修改目标已移入回收站，请恢复后重新读取。".into()); }
    let before = if kind == "note" {
        independent_note(db,object_id)?;
        note(db,object_id)?
    } else {
        let raw: String = db.query_row("SELECT data FROM projects WHERE id=?1", [object_id], |row| row.get(0)).optional().map_err(|error| err("任务项目读取", error))?.ok_or("要修改的科研项目不存在。")?;
        let before: Value = serde_json::from_str(&raw).map_err(|error| err("原项目无效，未覆盖", error))?;
        if !before.is_object() { return Err("原项目记录无效。".into()); }
        before
    };
    if text(target,"expectedUpdatedAt").is_empty() || text(target,"expectedUpdatedAt") != text(&before,"updatedAt") { return Err("修改目标已更新，请重新读取后生成建议。".into()); }
    if kind == "note" && !text(target,"contentFingerprint").is_empty() && text(target,"contentFingerprint") != hash(text(&before,"content").as_bytes()) { return Err("原笔记正文已改变，请重新读取。".into()); }
    Ok(json!({"kind":kind,"mode":mode,"id":object_id,"before":before,"beforeFingerprint":fingerprint(&before),"lifecycle":crate::local_lifecycle::epoch(db,kind,object_id)?}))
}

pub(crate) fn proposal(value: &Value, target: &Value) -> CoreResult<Value> {
    if value.is_null() { return Ok(Value::Null); }
    if target.is_null() || !value.is_object() || value["kind"] != target["kind"] || value["mode"] != target["mode"] { return Err("修改建议与已保存的目标不一致。".into()); }
    let after = value["after"].as_object().ok_or("修改建议缺少 after 对象。")?;
    if target["kind"]=="skill" || crate::config_targets::supported(text(target,"kind")) {
        if target["kind"]=="skill" { crate::skills::validate_proposal(value,target)?; }
        else { crate::config_targets::validate_proposal(value,target)?; }
        let mut saved=project(value,&["kind","mode","after","explanation"]);
        saved["before"]=target["before"].clone();
        saved["fingerprint"]=json!(fingerprint(&saved));
        saved["applied"]=json!(false);
        return Ok(saved);
    }
    let allowed: &[&str] = if target["kind"] == "note" { &["title","content"] } else { &["name","description","question","conclusions","workingDirectory"] };
    if after.is_empty() || after.keys().any(|key| !allowed.contains(&key.as_str())) { return Err("修改建议包含未支持的字段。".into()); }
    for (key,value) in after {
        if key == "workingDirectory" { crate::agent_identity::working_directory(value)?; }
        else if !value.is_string() { return Err(format!("修改字段 {key} 必须是文本。")); }
        if key == "conclusions" && value.as_str().is_some_and(|text|text.chars().count()>100_000) {return Err("研究结论超过 100000 字符。".into());}
    }
    if target["kind"] == "note" && !value["after"]["content"].is_string() { return Err("笔记修改建议缺少完整正文。".into()); }
    if target["mode"] == "create" && text(&value["after"],"title").trim().is_empty() { return Err("新笔记需要标题。".into()); }
    let mut saved = project(value,&["kind","mode","after","explanation"]);
    saved["before"] = target["before"].clone();
    saved["fingerprint"] = json!(fingerprint(&saved));
    saved["applied"] = json!(false);
    Ok(saved)
}

fn bound_activity(value:&Value,run:&Value)->CoreResult<Value> {
    if value.get("modelRunId").is_some_and(|id|id!=&run["id"]) {
        return Err("执行过程：活动不属于该模型运行。".into());
    }
    if value.get("execution").is_some_and(|summary| summary["requestId"]!=run["id"]) {
        return Err("执行汇总：请求标识不属于该模型运行。".into());
    }
    for meter in [value.get("contextMeter"), value.get("execution").and_then(|summary| summary.get("contextMeter"))].into_iter().flatten() {
        if meter.get("budget").is_some_and(|budget| budget["workspaceId"] != run["workspaceId"] || budget["attemptId"] != run["id"]) {
            return Err("执行预算：回执不属于已登记的工作区与模型attempt。".into());
        }
    }
    let route=&run["request"]["route"];
    let validate_native_target = |entry: &Value| -> CoreResult<()> {
        for field in ["selected", "sent"] {
            if let Some(observed) = entry["execution"].get(field).and_then(|config| config.get("route")) {
                if observed["kind"] == "native" && route["kind"] != "native" { return Err("执行汇总：原生目标与已登记的执行路线不同。".into()); }
                if route["kind"] == "native" {
                    for key in ["kind", "providerId", "model", "revision", "configurationFingerprint", "protocol"] {
                        if observed.get(key).is_some_and(|selected| selected != &route[key]) { return Err(format!("执行汇总：原生目标 {key} 与已登记的执行路线不同。")); }
                    }
                }
            }
        }
        Ok(())
    };
    validate_native_target(value)?;
    let validate_backend=|entry:&Value|->CoreResult<()> {
        if let Some(adapter)=entry.get("adapter") {
            if route["kind"]!="agent" || (!route["adapter"].is_null() && adapter!=&route["adapter"]) {
                return Err("执行过程：活动与已登记的执行后端不同。".into());
            }
        }
        Ok(())
    };
    validate_backend(value)?;
    if let Some(operations)=value.get("operations").and_then(Value::as_array) {
        for operation in operations {validate_backend(operation)?;validate_native_target(operation)?;}
    }
    if value.get("backendInstance").is_some_and(|backend|backend!=&route["backendInstance"]) {
        return Err("执行过程：活动与已登记的后端实例不同。".into());
    }
    let mut clean=crate::reading::model_activity(value)?;
    // Older pending packets lack this envelope; bind them to their validated Core record.
    clean["modelRunId"]=run["id"].clone();
    if let Some(backend)=route.get("backendInstance").filter(|value|!value.is_null()) {clean["backendInstance"]=backend.clone();}
    Ok(clean)
}

pub(super) fn validate_result_status(packet:&Value)->CoreResult<()> {
    let result=&packet["result"];
    let Some(status)=result.get("status") else {
        return if result.get("message").is_some() {Err("原生诊断缺少对应结果状态；原包已保留。".into())} else {Ok(())};
    };
    if !matches!(status.as_str(),Some("completed"|"failed"|"cancelled")) || status!=&packet["state"] {
        return Err("原生结果状态与任务结束状态不一致；原包已保留。".into());
    }
    if result["route"]!="native" || !result["nativeReceipt"].is_object()
        || result["nativeReceipt"]["completed"]!=json!(status=="completed") {
        return Err("原生结果状态缺少一致的原生回执；原包已保留。".into());
    }
    if let Some(message)=result.get("message") {
        if status=="completed" || message.as_str().is_none_or(|text|text.chars().count()>1800) {
            return Err("原生诊断与结果状态不符或超过文本预算；原包已保留。".into());
        }
    }
    Ok(())
}

fn terminal(args:&Value,run:&Value)->CoreResult<Value> {
    let state=text(args,"state");
    if !matches!(state,"completed"|"failed"|"cancelled") {return Err("任务结束状态无效。".into());}
    if !args["result"].is_null()&&!args["result"].is_object() {return Err("任务结果必须为对象。".into());}
    if !args["error"].is_null()&&!args["error"].is_object() {return Err("任务错误回执必须为对象。".into());}
    if args["result"].get("nativeReceipt").is_some() && run["request"]["route"]["kind"]!="native" {return Err("原生发送回执不属于已登记的执行路线。".into());}
    validate_result_status(args)?;
    if args["result"].get("status").is_some() {
        let route=&run["request"]["route"];let receipt=&run["nativeReceipt"];
        if route["kind"]!="native" || run["request"]["nativeAuthorization"]!=true {
            return Err("原生结果状态不属于已授权的原生运行；原包已保留。".into());
        }
        if receipt["backend"]!="workbench-native" || &receipt["target"]!=route
            || receipt["completed"]!=json!(args["result"]["status"]=="completed") {
            return Err("原生结果状态缺少匹配的Core发送回执；原包已保留。".into());
        }
    }
    let mut result=if args["result"].is_null() {Value::Null} else {project(&args["result"],&["text","route","model","providerId","truncated","usage","elapsedMs","generation","cwdAudit","proposalError"])};
    if run["request"]["route"]["kind"]=="native" && state=="completed" && (!args["result"]["nativeReceipt"].is_object() || run["nativeReceipt"]["completed"]!=true) {return Err("原生请求缺少真实完成回执，不能保存为成功。".into());}
    if run["request"]["route"]["kind"]=="native" && args["result"]["nativeReceipt"].is_object() {
        if args["result"]["nativeReceipt"]!=run["nativeReceipt"] {return Err("原生发送回执与Core持久化记录不一致。".into());}
        if state=="completed" && run["nativeReceipt"]["completed"]!=true {return Err("原生请求未完成，不能保存为成功。".into());}
        result["nativeReceipt"]=run["nativeReceipt"].clone();
    }
    for key in ["artifactError","toolMode"] {if let Some(value)=args["result"].get(key){if !value.is_string(){return Err("业务成果错误或工具方式必须为文本。".into());}result[key]=value.clone();}}
    if let Some(trace)=args["result"].get("toolTrace") {
        if !trace.is_array()||trace!=run.get("toolTrace").unwrap_or(&json!([])){return Err("模型结果工具记录与Core真实执行记录不一致。".into());}
        result["toolTrace"]=trace.clone();
    } else if run["toolTrace"].is_array(){result["toolTrace"]=run["toolTrace"].clone();}
    if let Some(artifacts)=args["result"].get("artifacts") {
        let items=artifacts.as_array().ok_or("业务成果必须为列表。")?;
        if items.len()>100{return Err("业务成果超过保存预算。".into());}
        let normalized=items.iter().map(|artifact|crate::business_tools::normalize_artifact(artifact,run)).collect::<CoreResult<Vec<_>>>()?;
        result["artifacts"]=json!(normalized);
    }
    if let Some(receipt) = args["result"].get("evidenceReceipt").filter(|value| !value.is_null()) { result["evidenceReceipt"] = evidence_receipt(receipt)?; }
    if state=="completed"&&!result["text"].is_string() {return Err("完成任务缺少回答正文。".into());}
    if !args["result"]["conversation"].is_null() {
        result["conversation"]=crate::agent_identity::conversation(&args["result"]["conversation"]).ok_or("返回的会话身份无效，未伪造历史会话。")?;
    }
    if let Some(activity)=args["result"].get("activity").filter(|value|!value.is_null()) {result["activity"]=bound_activity(activity,run)?;}
    let saved_proposal=if state=="completed" {
        match proposal(&args["proposal"],&run["target"]) {
            Ok(value)=>value,
            Err(message)=>{result["proposalError"]=json!(message);Value::Null},
        }
    }else{Value::Null};
    let mut error=if args["error"].is_null() {Value::Null} else {project(&args["error"],&["category","message","retryable"])};
    if let Some(activity)=args["error"].get("activity").filter(|value|!value.is_null()) {error["activity"]=bound_activity(activity,run)?;}
    Ok(json!({"state":state,"result":result,"error":error,"proposal":saved_proposal,"inferenceStarted":args["inferenceStarted"].as_bool().unwrap_or(false)}))
}

fn packet_matches_run(packet:&Value,run:&Value)->CoreResult<Value> {
    if packet["id"]!=run["id"]||packet["workspaceId"]!=run["workspaceId"] {return Err("待保存结果与原运行身份不同；原件已保留。".into());}
    if let Some(revision)=native_cancellation_revision(run)? {
        if packet["state"]!="cancelled" || packet["expectedRevision"].as_u64()!=Some(revision) {
            return Err("原生取消已提交，迟到结果没有覆盖它；原包保留供核对。".into());
        }
        // Acknowledge the original execution's cancellation without adopting its late output.
        pending::validate(&json!({"formatVersion":1,"packet":packet,"queuedAt":now()}),text(run,"id"))?;
        if !packet["proposal"].is_null() {return Err("取消确认不能包含待采用成果。".into());}
        if let Some(receipt)=packet["result"].get("nativeReceipt") {
            if receipt["backend"]!="workbench-native" || receipt["target"]!=run["request"]["route"] || receipt["completed"]!=false {
                return Err("取消确认的原生回执与固定目标不一致。".into());
            }
        }
        return Ok(project(run,&["state","result","error","proposal","inferenceStarted"]));
    }
    let terminal=terminal(packet,run)?;
    if run["state"]=="running" {
        if run["revision"].as_u64()!=packet["expectedRevision"].as_u64() {return Err("任务版本已变化，请重读本地记录后重试保存。".into());}
    }else if run["terminalFingerprint"]!=fingerprint(&terminal) {
        return Err("任务已有结束回执，迟到结果没有覆盖它。".into());
    }
    Ok(terminal)
}

fn native_cancellation_revision(run:&Value)->CoreResult<Option<u64>> {
    let Some(marker)=run.get("nativeCancellation") else {return Ok(None);};
    let revision=marker["fromRevision"].as_u64().filter(|revision|*revision>0);
    if marker["formatVersion"]!=1 || run["state"]!="cancelled" || run["request"]["route"]["kind"]!="native"
        || run["request"]["nativeAuthorization"]!=true || revision.and_then(|revision|revision.checked_add(1))!=run["revision"].as_u64()
        || marker["cancelledAt"].as_str().is_none_or(str::is_empty) || marker["cancelledAt"]!=run["completedAt"]
        || marker["cancelledAt"]!=run["updatedAt"] || !run["result"].is_null() || !run["proposal"].is_null()
        || run["error"]["category"]!="cancelled" || run["error"]["retryable"]!=false || !run["inferenceStarted"].is_boolean()
        || run["terminalFingerprint"]!=fingerprint(&project(run,&["state","result","error","proposal","inferenceStarted"])) {
        return Err("原生持久取消记录不一致，原件保留供核对。".into());
    }
    Ok(revision)
}

// Old native role runs retained the submitted tool proposal but parsed only the final prose.
// Derive a review DTO without changing their terminal packet, revision, or stored result.
fn recover_role_tool_proposal(mut run:Value)->CoreResult<Value> {
    if run["state"]!="completed" || !run["proposal"].is_null() || run["target"]["kind"]!="research-role"
        || run["result"]["toolMode"]!="native" || run["result"]["truncated"]==true || !run["applyReceipt"].is_null() {return Ok(run);}
    let trace=run["toolTrace"].as_array().ok_or("原生角色提案缺少工具记录。")?;
    if !trace.iter().any(|receipt|receipt["toolId"]=="business.proposal.submit"&&receipt["state"]=="completed") {return Ok(run);}
    if text(&run["target"],"id").is_empty() || run["origin"]["objectId"]!=run["target"]["id"] || run["origin"]["module"]!="discovery"
        || run["result"]["toolTrace"]!=run["toolTrace"] {return Err("原生角色提案目标或结果工具记录不一致。".into());}
    let scope=&run["request"]["businessTools"];
    crate::business_tools::validate_scope(scope,text(&run,"workspaceId"),&run["origin"])?;
    crate::business_tools::validate_trace(&run)?;
    let claims=run["toolClaims"].as_array().ok_or("原生角色提案缺少工具调用登记。")?;
    if claims.len()>scope["maxCalls"].as_u64().unwrap() as usize || trace.len()!=claims.len() {return Err("原生角色提案工具调用登记或预算不一致。".into());}
    let allowed=scope["toolIds"].as_array().unwrap();
    let mut ids=std::collections::BTreeSet::new();
    for claim in claims {
        let call_id=text(claim,"callId");
        if call_id.is_empty() || call_id.len()>100 || !call_id.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'))
            || !ids.insert(call_id) || !allowed.contains(&claim["toolId"]) || !claim["arguments"].is_object() {return Err("原生角色提案工具调用身份无效。".into());}
    }
    let mut recovered=None;
    for receipt in trace {
        if receipt["formatVersion"]!=1 || !matches!(text(receipt,"state"),"completed"|"failed") || !allowed.contains(&receipt["toolId"])
            || !claims.iter().any(|claim|claim["callId"]==receipt["callId"]&&claim["toolId"]==receipt["toolId"]&&claim["arguments"]==receipt["arguments"]) {
            return Err("原生角色提案回执与工具调用登记不一致。".into());
        }
        if receipt["toolId"]!="business.proposal.submit" || receipt["state"]!="completed" {continue;}
        if !receipt["arguments"].as_object().is_some_and(|fields|fields.len()==1&&fields.contains_key("proposal"))
            || !receipt["arguments"]["proposal"].as_object().is_some_and(|fields|fields.keys().all(|key|["kind","mode","after","explanation"].contains(&key.as_str()))) {
            return Err("原生角色提案工具参数包含未支持的字段。".into());
        }
        let saved=proposal(&receipt["arguments"]["proposal"],&run["target"])?;
        if !saved.is_object() || receipt["result"]["reviewRequired"]!=true || receipt["result"]["applied"]!=false || receipt["result"]["proposal"]!=saved {
            return Err("原生角色提案内容与已校验工具回执不一致。".into());
        }
        recovered=Some((saved,json!({"source":"business.proposal.submit","callId":receipt["callId"],"receiptFingerprint":receipt["fingerprint"],"originalProposalError":run["result"]["proposalError"]})));
    }
    if let Some((proposal,source))=recovered {run["proposal"]=proposal;run["proposalRecovery"]=source;}
    Ok(run)
}

impl Core {
    /// Cancellation and finish compete for the same SQLite write transaction.
    pub(crate) fn model_native_revoke(&self,args:&Value)->CoreResult<Value> {
        self.model_workspace(args)?;
        let run_id=required_id(args,"runId")?;
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("原生取消事务",error))?;
        let mut run=row(&tx,run_id)?.ok_or("原生任务尚未登记。")?;
        if run["workspaceId"]!=args["workspaceId"] || run["request"]["route"]["kind"]!="native" || run["request"]["nativeAuthorization"]!=true {
            return Err("原生取消与已登记的工作区或授权不同。".into());
        }
        native_cancellation_revision(&run)?;
        if run["state"]!="running" {return Ok(json!({"revoked":false,"runId":run_id,"run":run}));}
        let timestamp=now();
        let terminal=json!({"state":"cancelled","result":null,"error":{"category":"cancelled","message":"本次原生授权已持久撤回。","retryable":false},"proposal":null,"inferenceStarted":run["inferenceStarted"].as_bool().unwrap_or(false)});
        run["nativeCancellation"]=json!({"formatVersion":1,"fromRevision":run["revision"],"cancelledAt":timestamp});
        for key in ["state","result","error","proposal","inferenceStarted"] {run[key]=terminal[key].clone();}
        run["terminalFingerprint"]=json!(fingerprint(&terminal));
        run["revision"]=json!(run["revision"].as_u64().and_then(|revision|revision.checked_add(1)).ok_or("原生取消版本无效。")?);
        run["updatedAt"]=json!(timestamp);run["completedAt"]=run["updatedAt"].clone();
        // Keep existing sending/receipt evidence; a pre-claim tombstone prevents later claims.
        tx.execute("INSERT INTO native_agent_turns(run_id,revoked,data) VALUES(?1,1,?2) ON CONFLICT(run_id) DO UPDATE SET revoked=1",params![run_id,json!({"status":"revoked","revokedAt":timestamp}).to_string()]).map_err(|error|err("原生撤回登记",error))?;
        store(&tx,&run)?;
        tx.commit().map_err(|error|err("原生取消提交",error))?;
        Ok(json!({"revoked":true,"runId":run_id,"run":run}))
    }

    /// Save only while the original execution still owns a running, unrevoked run.
    pub(crate) fn model_native_terminal_save(&self,expected:&Value,result:&Value)->CoreResult<Value> {
        let run_id=required_id(expected,"id")?;
        self.model_workspace(expected)?;record_size(result)?;
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("原生终端回执事务",error))?;
        let mut run=row(&tx,run_id)?.ok_or("原生任务尚未登记，回执未保存。")?;
        if run["workspaceId"]!=expected["workspaceId"] || run["requestFingerprint"]!=expected["requestFingerprint"]
            || run["request"]["route"]!=expected["request"]["route"] || run["request"]["route"]["kind"]!="native"
            || run["request"]["nativeAuthorization"]!=true {return Err("原生终端回执的身份、授权或固定目标已变化。".into());}
        if native_cancellation_revision(&run)?.is_some() {
            // Late response evidence is returned as cancelled, never written as a success.
            let mut cancelled=result.clone();
            cancelled["status"]=json!("cancelled");cancelled["text"]=json!("");cancelled["truncated"]=json!(true);
            cancelled["nativeReceipt"]["completed"]=json!(false);cancelled["message"]=run["error"]["message"].clone();
            cancelled["toolTrace"]=run.get("toolTrace").cloned().unwrap_or(json!([]));
            drop(tx);drop(db);
            self.model_activity_release(run_id)?;
            return Ok(cancelled);
        }
        if run["state"]!="running" || run["revision"]!=expected["revision"] {return Err("原生任务已有结束回执，迟到回执未覆盖它。".into());}
        native_attempt_run(&tx,expected)?;
        let receipt=&result["nativeReceipt"];
        validate_result_status(&json!({"state":result["status"],"result":result}))?;
        if receipt["backend"]!="workbench-native" || receipt["target"]!=run["request"]["route"] {return Err("原生终端回执与固定目标不同。".into());}
        if let Some(saved)=run.get("nativeReceipt") {
            return if saved==receipt {Ok(result.clone())} else {Err("原生终端回执已保存，未覆盖原件。".into())};
        }
        let changed=tx.execute("UPDATE native_agent_turns SET data=?1 WHERE run_id=?2 AND revoked=0",params![receipt.to_string(),run_id]).map_err(|error|err("原生终端回执登记",error))?;
        if changed!=1 {return Err("原生终端回执没有唯一未撤回登记。".into());}
        run["nativeReceipt"]=receipt.clone();store(&tx,&run)?;
        tx.commit().map_err(|error|err("原生终端回执提交",error))?;
        Ok(result.clone())
    }

    pub(crate) fn model_native_attempt_register(&self,expected:&Value,turn:usize)->CoreResult<String> {
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("原生尝试登记事务",e))?;
        let run=native_attempt_run(&tx,expected)?;let run_id=text(&run,"id");
        let maximum=run["request"]["businessTools"]["maxCalls"].as_u64().unwrap_or(0).min(12) as usize;
        if turn>maximum {return Err("原生尝试超过原工具回合预算，未发送。".into());}
        let count:i64=tx.query_row("SELECT count(*) FROM native_agent_attempts WHERE run_id=?1",[run_id],|row|row.get(0)).map_err(|e|err("原生尝试历史读取",e))?;
        if count!=turn as i64 {return Err("原生尝试已登记或回合顺序不同，仅对账，未再次发送。".into());}
        if turn>0 {
            let ready:Option<String>=tx.query_row("SELECT state FROM native_agent_attempts WHERE run_id=?1 AND turn_index=?2",params![run_id,turn as i64-1],|row|row.get(0)).optional().map_err(|e|err("原生工具续轮检查",e))?;
            if ready.as_deref()!=Some("tool-ready") {return Err("前序尝试或工具回执尚未对账，未开启新回合。".into());}
        }
        let attempt_id=format!("native-attempt-{}",fingerprint(&json!([run_id,turn])));
        let inserted=tx.execute("INSERT INTO native_agent_attempts(attempt_id,run_id,workspace_id,turn_index,state,run_revision,request_fingerprint,route,created_at) VALUES(?1,?2,?3,?4,'reserved',?5,?6,?7,?8)",
            params![attempt_id,run_id,text(&run,"workspaceId"),turn as i64,run["revision"].as_i64(),text(&run,"requestFingerprint"),run["request"]["route"].to_string(),now()]).map_err(|e|err("原生尝试唯一登记",e))?;
        if inserted!=1 {return Err("原生尝试未唯一登记，未发送。".into());}
        tx.commit().map_err(|e|err("原生尝试登记提交",e))?;
        Ok(attempt_id)
    }

    pub(crate) fn model_native_attempt_consume(&self,expected:&Value,attempt_id:&str,provider:&Value,sending:&Value)->CoreResult<()> {
        // Preserve provider_mutation -> DB ordering. Compare the same target record
        // around provider normalization and inside the transaction across Core instances.
        let _provider_guard=self.provider_mutation.lock().map_err(|_|"凭据锁失效")?;
        let before={let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;native_target_record(&db,text(provider,"id"))?};
        let route=&expected["request"]["route"];
        if !native_target_matches(before.as_ref(),provider)||route["providerId"]!=provider["id"]||route["revision"]!=provider["revision"]
            ||route["configurationFingerprint"]!=crate::providers::configuration_fingerprint(provider)
            ||provider["enabled"]==false||!self.provider_snapshot_matches(provider) {
            return Err("原生尝试固定目标或凭据代次已变化，未发送。".into());
        }
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("原生尝试消费事务",e))?;
        let run=native_attempt_run(&tx,expected)?;
        let current=native_target_record(&tx,text(provider,"id"))?;
        if current!=before||current.as_ref().is_some_and(|record|record["enabled"]==false) {return Err("原生目标消费前已变化，未发送。".into());}
        let changed=tx.execute("UPDATE native_agent_attempts SET state='consumed',revision=revision+1,consumed_at=?1 WHERE attempt_id=?2 AND run_id=?3 AND workspace_id=?4 AND state='reserved' AND revision=1 AND run_revision=?5 AND request_fingerprint=?6 AND route=?7",
            params![now(),attempt_id,text(&run,"id"),text(&run,"workspaceId"),run["revision"].as_i64(),text(&run,"requestFingerprint"),run["request"]["route"].to_string()]).map_err(|e|err("原生尝试消费写入",e))?;
        if changed!=1 {return Err("原生尝试已消费或身份不同，仅对账，未再次发送。".into());}
        let changed=tx.execute("UPDATE native_agent_turns SET data=?1 WHERE run_id=?2 AND revoked=0",params![sending.to_string(),text(&run,"id")]).map_err(|e|err("原生发送登记",e))?;
        if changed!=1 {return Err("原生授权已撤回，未发送。".into());}
        tx.commit().map_err(|e|err("原生尝试消费提交",e))?;
        Ok(())
    }

    pub(crate) fn model_native_attempt_response(&self,expected:&Value,attempt_id:&str,calls:&Value)->CoreResult<()> {
        record_size(calls)?;
        let calls_array=calls.as_array().ok_or("原生协议结果缺少工具数组。")?;
        let mut ids=std::collections::HashSet::new();
        if calls_array.iter().any(|call|text(call,"id").is_empty()||text(call,"name").is_empty()||!call["arguments"].is_object()||!ids.insert(text(call,"id"))) {return Err("原生协议工具身份或参数无效。".into());}
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("原生协议结果事务",e))?;
        let run=native_attempt_run(&tx,expected)?;
        let mut statement=tx.prepare("SELECT response_calls FROM native_agent_attempts WHERE run_id=?1 AND attempt_id!=?2").map_err(|e|err("原生工具历史读取",e))?;
        let prior=statement.query_map(params![text(&run,"id"),attempt_id],|row|row.get::<_,String>(0)).map_err(|e|err("原生工具历史读取",e))?.collect::<Result<Vec<_>,_>>().map_err(|e|err("原生工具历史读取",e))?;
        drop(statement);
        for prior in prior {
            let prior:Value=serde_json::from_str(&prior).map_err(|e|err("原生工具历史解析",e))?;
            if prior.as_array().into_iter().flatten().any(|call|ids.contains(text(call,"id"))) {return Err("原生工具ID已用于前序尝试，未开启新回合。".into());}
        }
        let changed=tx.execute("UPDATE native_agent_attempts SET state='response',revision=revision+1,response_calls=?1 WHERE attempt_id=?2 AND run_id=?3 AND workspace_id=?4 AND state='consumed' AND run_revision=?5 AND request_fingerprint=?6 AND route=?7",
            params![calls.to_string(),attempt_id,text(&run,"id"),text(&run,"workspaceId"),run["revision"].as_i64(),text(&run,"requestFingerprint"),run["request"]["route"].to_string()]).map_err(|e|err("原生协议结果保存",e))?;
        if changed!=1 {return Err("原生尝试没有本次消费记录，仅对账。".into());}
        tx.commit().map_err(|e|err("原生协议结果提交",e))?;Ok(())
    }

    pub(crate) fn model_native_attempt_settle(&self,expected:&Value,attempt_id:&str)->CoreResult<()> {
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("原生尝试对账事务",e))?;
        let run=native_attempt_run(&tx,expected)?;
        let calls:Option<String>=tx.query_row("SELECT response_calls FROM native_agent_attempts WHERE attempt_id=?1 AND run_id=?2 AND workspace_id=?3 AND state='response' AND run_revision=?4 AND request_fingerprint=?5 AND route=?6",
            params![attempt_id,text(&run,"id"),text(&run,"workspaceId"),run["revision"].as_i64(),text(&run,"requestFingerprint"),run["request"]["route"].to_string()],|row|row.get(0)).optional().map_err(|e|err("原生尝试对账读取",e))?;
        let calls:Value=serde_json::from_str(&calls.ok_or("原生尝试缺少本次完整协议结果，仅对账。")?).map_err(|e|err("原生尝试工具记录解析",e))?;
        let calls=calls.as_array().ok_or("原生尝试工具记录无效。")?;
        for call in calls {
            let matched=run["toolTrace"].as_array().into_iter().flatten().any(|receipt|
                receipt["runId"]==run["id"]&&receipt["workspaceId"]==run["workspaceId"]&&receipt["callId"]==call["id"]
                &&receipt["toolId"]==call["name"]&&receipt["arguments"]==call["arguments"]&&matches!(text(receipt,"state"),"completed"|"failed"));
            if !matched {return Err("本次原生工具回执尚未完整持久化，未开启新回合。".into());}
        }
        let state=if calls.is_empty(){"completed"}else{"tool-ready"};
        let changed=tx.execute("UPDATE native_agent_attempts SET state=?1,revision=revision+1,settled_at=?2 WHERE attempt_id=?3 AND state='response'",params![state,now(),attempt_id]).map_err(|e|err("原生尝试对账保存",e))?;
        if changed!=1 {return Err("原生尝试对账身份已变化。".into());}
        tx.commit().map_err(|e|err("原生尝试对账提交",e))?;Ok(())
    }

    pub(crate) fn model_native_attempt_unknown(&self,expected:&Value,attempt_id:&str)->CoreResult<()> {
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("原生尝试未知状态事务",e))?;
        tx.execute("UPDATE native_agent_attempts SET state='unknown',revision=revision+1,settled_at=?1 WHERE attempt_id=?2 AND run_id=?3 AND workspace_id=?4 AND state IN ('consumed','response') AND run_revision=?5 AND request_fingerprint=?6 AND route=?7",
            params![now(),attempt_id,text(expected,"id"),text(expected,"workspaceId"),expected["revision"].as_i64(),text(expected,"requestFingerprint"),expected["request"]["route"].to_string()]).map_err(|e|err("原生尝试未知状态保存",e))?;
        tx.commit().map_err(|e|err("原生尝试未知状态提交",e))?;Ok(())
    }

    /// Validate the current saved run and acquire its existing one-shot native claim.
    pub(crate) fn model_native_claim(&self, expected: &Value, data: &Value) -> CoreResult<()> {
        let run_id = required_id(expected, "id")?;
        let mut db = self.db.lock().map_err(|_| "SQLite 锁失效")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error| err("原生运行登记事务", error))?;
        let run = row(&tx, run_id)?.ok_or("原生任务尚未登记，未发送。")?;
        if run["workspaceId"] != expected["workspaceId"] || run["state"] != "running"
            || run["request"]["route"]["kind"] != "native" || run["request"]["nativeAuthorization"] != true
            || run["revision"] != expected["revision"] || run["requestFingerprint"] != expected["requestFingerprint"]
            || run["request"]["route"] != expected["request"]["route"] {
            return Err("原生任务身份、授权或固定目标已变化，未发送。".into());
        }
        let inserted = tx.execute("INSERT INTO native_agent_turns(run_id,revoked,data) VALUES(?1,0,?2)", params![run_id, data.to_string()])
            .map_err(|error| match &error {
                rusqlite::Error::SqliteFailure(code, _) if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY => "原生运行已登记，未重复发送。".into(),
                _ => err("原生运行登记", error),
            })?;
        if inserted != 1 { return Err("原生运行未唯一登记，未发送。".into()); }
        tx.commit().map_err(|error| err("原生运行登记提交", error))?;
        Ok(())
    }

    fn model_activity_path(&self, run_id: &str) -> std::path::PathBuf {
        self.paths.vault_dir.join("model-runs/activity").join(format!("{}.lock", hash(run_id.as_bytes())))
    }

    fn model_activity_claim(&self, run_id: &str) -> CoreResult<std::fs::File> {
        let path = self.model_activity_path(run_id);
        let directory = path.parent().ok_or("模型活动目录无效。")?;
        crate::managed_files::reject_reparse(&path)?;
        std::fs::create_dir_all(directory).map_err(|error| err("模型活动目录", error))?;
        crate::managed_files::reject_reparse(&path)?;
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)
            .map_err(|error| err("模型活动记录", error))?;
        file.try_lock().map_err(|error| err("另一个进程仍持有本模型任务或活动状态未知", error))?;
        Ok(file)
    }

    fn model_activity_check(&self, run: &Value) -> CoreResult<bool> {
        if self.active_model_runs.lock().map_err(|_| "模块任务活动锁失效")?.contains(text(run, "id")) { return Ok(true); }
        if run["origin"]["module"] != "journal-club" { return Ok(false); }
        if run["executionOwner"]["formatVersion"] != 1 {
            return if run["state"] == "running" { Err("历史任务缺少跨进程活动归属，结果待核对。".into()) } else { Ok(false) };
        }
        let path = self.model_activity_path(text(run, "id"));
        crate::managed_files::reject_reparse(&path)?;
        let file = match std::fs::OpenOptions::new().read(true).write(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && run["state"] != "running" => return Ok(false),
            Err(error) => return Err(err("模型活动状态待核对", error)),
        };
        match file.try_lock() {
            Ok(()) => Ok(false),
            Err(std::fs::TryLockError::WouldBlock) => Ok(true),
            Err(error) => Err(err("模型活动状态待核对", error)),
        }
    }

    fn model_activity_release(&self, run_id: &str) -> CoreResult<()> {
        self.active_model_runs.lock().map_err(|_| "模块任务活动锁失效")?.remove(run_id);
        self.model_activity_locks.lock().map_err(|_| "模型活动归属锁失效")?.remove(run_id);
        Ok(())
    }

    pub(crate) fn journal_activity_guard(&self, db: &Connection) -> CoreResult<()> {
        let mut query = db.prepare("SELECT id FROM model_runs WHERE module='journal-club' AND state='running'")
            .map_err(|error| err("组会活动归属检查", error))?;
        let ids = query.query_map([], |row| row.get::<_, String>(0)).map_err(|error| err("组会活动归属检查", error))?
            .collect::<Result<Vec<_>, _>>().map_err(|error| err("组会活动归属检查", error))?;
        for run_id in ids {
            let run = row(db, &run_id)?.ok_or("组会活动记录已变化，请重新核对。")?;
            if self.model_activity_check(&run)? { return Err("仍有组会模型任务由独立进程执行，工作区没有替换或恢复。".into()); }
        }
        Ok(())
    }

    fn model_activity_finish_guard(&self, run: &Value) -> CoreResult<()> {
        if run["origin"]["module"] != "journal-club" || run["state"] != "running"
            || self.active_model_runs.lock().map_err(|_| "模块任务活动锁失效")?.contains(text(run, "id")) { return Ok(()); }
        if self.model_activity_check(run)? { return Err("原模型任务仍由另一个进程执行，本次没有接管或保存其结果。".into()); }
        Ok(())
    }

    fn model_public_run(&self,run:Value)->CoreResult<Value> {
        let mut run=recover_role_tool_proposal(run)?;
        match self.model_activity_check(&run) {
            Ok(active) => { run["active"] = json!(active); },
            Err(message) => { run["active"] = Value::Null; run["activityError"] = json!(message); },
        }
        if run["origin"]["module"] == "journal-club" { run["activityScope"] = json!("workspace-file-lock"); }
        Ok(run)
    }

    pub(crate) fn model_run_ops(&self, op: &str, args: &Value) -> Option<CoreResult<Value>> {
        Some(match op {
            "model.runs.begin" => self.model_run_begin(args),
            "model.runs.finish" => self.model_run_finish(args),
            "model.runs.finish.recover" => self.model_run_finish_recover(args),
            "model.runs.finish.handoff" => self.model_run_handoff(args),
            "model.runs.pending.list" => self.model_run_pending_list(args),
            "model.runs.get" => self.model_run_get(args),
            "model.runs.list" => self.model_run_list(args),
            "model.runs.proposal.apply" => self.model_run_apply(args),
            "model.runs.proposal.review" => self.model_run_review(args),
            "model.runs.artifact.review" => self.model_artifact_review(args),
            "skills.proposals.preview" => self.skill_model_proposal_preview(args),
            _ => return None,
        })
    }

    fn model_workspace(&self, args: &Value) -> CoreResult<()> {
        if text(args,"workspaceId") != crate::workspace_id(&self.root) { return Err("任务属于另一工作区；当前工作区没有写入它。".into()); }
        Ok(())
    }

    fn model_run_begin(&self, args: &Value) -> CoreResult<Value> {
        record_size(args)?;
        self.model_workspace(args)?;
        let run_id = required_id(args,"id")?;
        let module = text(&args["origin"],"module");
        if module.is_empty() || module.len()>64 || !module.bytes().all(|value|value.is_ascii_alphanumeric()||matches!(value,b'-'|b'_')) { return Err("任务缺少有效的模块来源。".into()); }
        if text(args,"purpose").trim().is_empty() || text(args,"purpose").chars().count()>200 { return Err("任务用途需要 1 至 200 个字符。".into()); }
        let origin=json!({"module":module,"objectId":optional_id(&args["origin"]["objectId"])? ,"projectId":optional_id(&args["origin"]["projectId"])? ,"cwd":crate::agent_identity::working_directory(&args["origin"]["cwd"])?});
        let source_request=&args["request"];
        if !source_request.is_object() || text(source_request,"prompt").trim().is_empty() || !matches!(text(&source_request["route"],"kind"),"agent"|"provider"|"native") { return Err("任务请求缺少内容或有效执行路线。".into()); }
        let mut request=project(source_request,&["prompt","generation","configurationSource","conversation","context","contextQuestion","userQuestion","contextRecord","taskSession","businessTools","artifactType","skillExecution"]);
        if !request["businessTools"].is_null() {crate::business_tools::validate_scope(&request["businessTools"],text(args,"workspaceId"),&origin)?;}
        if let Some(kind)=request["artifactType"].as_str(){if !["skill-discovery","deep-research","report","literature-qa","literature-review","evidence-matrix","research-graph","journal-club","project-report"].contains(&kind){return Err("未知业务成果类型。".into());}}
        for key in ["contextQuestion","userQuestion"] {
            if source_request.get(key).is_some_and(|value|!value.is_string()) { return Err(format!("任务 {key} 必须为文本。")); }
        }
        if let Some(value)=source_request.get("cwd") {request["cwd"]=crate::agent_identity::working_directory(value)?;}
        if let Some(value)=source_request.get("cwdAudit") {request["cwdAudit"]=cwd_audit(value)?;}
        request["route"]=project(&source_request["route"],&["kind","agentKind","adapter","backendInstance","providerId","model","revision","configurationFingerprint","protocol"]);
        if request["route"]["kind"]=="native" {request["nativeAuthorization"]=json!(source_request["nativeAuthorization"]==true);}
        if !request["conversation"].is_null() {
            let value=&source_request["conversation"];
            request["conversation"]=if value["mode"].is_string() {
                if !matches!(text(value,"mode"),"fresh"|"current") {return Err("任务会话模式无效。".into());}
                let mut public=json!({"mode":value["mode"]});
                if !value["taskSession"].is_null() {public["taskSession"]=crate::agent_identity::conversation(&value["taskSession"]).ok_or("任务会话身份无效。")?;}
                public
            }else{crate::agent_identity::conversation(value).ok_or("任务会话身份无效。")?};
        }
        if !request["taskSession"].is_null() {request["taskSession"]=crate::agent_identity::conversation(&source_request["taskSession"]).ok_or("任务会话身份无效。")?;}
        for key in ["context","contextRecord"] { if request.get(key).is_some_and(|value|!value.is_null()&&!value.is_object()) { return Err(format!("任务 {key} 必须为结构化对象。")); } }
        let input=json!({"workspaceId":args["workspaceId"],"origin":origin,"purpose":args["purpose"],"request":request,"target":args.get("target").cloned().unwrap_or(Value::Null)});
        let request_fingerprint=fingerprint(&input);
        if request["context"]["bundleKind"]=="context-analysis" {
            {
                let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
                if let Some(run)=row(&db,run_id)? {
                    if run["workspaceId"]!=args["workspaceId"] || run["requestFingerprint"]!=request_fingerprint {return Err("该分析模型 ID 已属于另一请求；原结果未覆盖。".into());}
                    return Ok(json!({"run":self.model_public_run(run)?,"reused":true,"inferenceAllowed":false}));
                }
            }
            self.context_analysis_verify_model(args,&request,&origin)?;
        }
        if request["context"]["bundleKind"]=="project" {
            // Historic retries reuse the original record even after its sources change.
            // Verification reads Core state, so it must run outside the SQLite mutex.
            {
                let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
                if let Some(run)=row(&db,run_id)? {
                    if run["workspaceId"]!=args["workspaceId"] || run["requestFingerprint"]!=request_fingerprint { return Err("该任务标识已属于另一请求；没有再次调用模型。".into()); }
                    return Ok(json!({"run":self.model_public_run(run)?,"reused":true,"inferenceAllowed":false}));
                }
            }
            if origin["projectId"].is_null() || origin["projectId"]!=request["context"]["projectId"] { return Err("任务来源项目与本次项目资料不同。".into()); }
            if module=="projects" && !origin["objectId"].is_null() && origin["objectId"]!=origin["projectId"] { return Err("项目任务对象与本次项目资料不同。".into()); }
            if text(&request,"contextQuestion").trim().is_empty() { return Err("新项目任务需要保存实际检索问题。".into()); }
            self.context_project_verify(&json!({"bundle":request["context"],"question":request["contextQuestion"]}))?;
        }
        if request["context"]["bundleKind"]=="paper-reading" {
            self.context_paper_verify(&json!({"bundle":request["context"],"question":request["contextQuestion"]}))?;
            let scope=&request["businessTools"];
            if scope["readingSelection"]!=request["context"]["readingSelection"]||scope["readingFingerprint"]!=request["context"]["snapshot"]["bundleFingerprint"] {return Err("论文任务工具范围缺少原目录绑定。".into());}
        }
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("任务登记事务",error))?;
        if let Some(run)=row(&tx,run_id)? {
            if run["workspaceId"]!=args["workspaceId"] || run["requestFingerprint"]!=request_fingerprint { return Err("该任务标识已属于另一请求；没有再次调用模型。".into()); }
            return Ok(json!({"run":self.model_public_run(run)?,"reused":true,"inferenceAllowed":false}));
        }
        self.model_pending_guard()?;
        crate::skills::validate_execution_request(&tx, &self.paths.vault_dir, &request, &origin)?;
        if request["context"]["bundleKind"]=="context-analysis" {crate::context_analysis::validate_begin(&tx,args,&request,&origin)?;}
        if let Some(project_id)=origin["projectId"].as_str() { let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",[project_id],|row|row.get(0)).map_err(|error|err("任务项目来源",error))?; if !exists{return Err("任务关联的科研项目不存在。".into());} }
        let target=if input["target"]["kind"]=="skill" {self.skill_target_before(&tx,&input["target"],&origin)?}
            else if crate::config_targets::supported(text(&input["target"],"kind")) {crate::config_targets::target_before(self,&tx,&input["target"],&origin)?}
            else{target_before(&tx,&input["target"],&origin)?};
        let origin=if (target["kind"]=="skill" || crate::config_targets::supported(text(&target,"kind")))&&target["mode"]=="create" {
            let mut linked=origin;
            linked["objectId"]=target["id"].clone();
            linked
        }else{origin};
        if request["businessTools"].is_object(){request["businessTools"]["origin"]=origin.clone();}
        let timestamp=now();
        let activity_lock = if module == "journal-club" { Some(self.model_activity_claim(run_id)?) } else { None };
        let mut run=json!({"version":1,"id":run_id,"workspaceId":args["workspaceId"],"origin":origin,"purpose":args["purpose"],"request":request,"target":target,"state":"running","revision":1,"requestFingerprint":request_fingerprint,"startedAt":timestamp,"updatedAt":timestamp,"completedAt":null});
        if activity_lock.is_some() { run["executionOwner"] = json!({"formatVersion":1,"kind":"workspace-file-lock","processId":std::process::id()}); }
        store(&tx,&run)?;
        tx.commit().map_err(|error|err("任务登记提交",error))?;
        if let Some(file) = activity_lock { self.model_activity_locks.lock().map_err(|_| "模型活动归属锁失效")?.insert(run_id.to_string(), file); }
        self.active_model_runs.lock().map_err(|_|"模块任务活动锁失效")?.insert(run_id.to_string());
        Ok(json!({"run":self.model_public_run(run)?,"reused":false,"inferenceAllowed":true}))
    }

    fn model_run_finish(&self, args: &Value) -> CoreResult<Value> {
        self.model_run_finish_packet(args, None)
    }

    fn model_run_finish_recover(&self, args: &Value) -> CoreResult<Value> {
        if args["confirmed"] != true || args["executionEndedConfirmed"] != true
            || args.as_object().is_none_or(|fields| fields.keys().any(|key| !["id", "workspaceId", "expectedRevision", "confirmed", "executionEndedConfirmed", "pending"].contains(&key.as_str()))) {
            return Err("恢复原结果保存需要明确确认原执行已结束；未知活动记录和原包保留。".into());
        }
        if args.to_string().len() > MAX_RECORD_BYTES + 2048 { return Err("保存恢复封套超过预算，原结果保留。".into()); }
        self.model_workspace(args)?;
        let run_id = required_id(args, "id")?;
        let entry = pending::validate(&args["pending"], run_id)?;
        let packet = &entry["packet"];
        if packet["workspaceId"] != args["workspaceId"] || packet["expectedRevision"] != args["expectedRevision"] {
            return Err("保存恢复确认与原结果包的工作区或版本不同，原包保留。".into());
        }
        self.model_run_finish_packet(packet, Some(&entry))
    }

    fn model_run_finish_packet(&self, args: &Value, recovery: Option<&Value>) -> CoreResult<Value> {
        record_size(args)?;
        self.model_workspace(args)?;
        let run_id=required_id(args,"id")?;
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("任务结果事务",error))?;
        let mut run=row(&tx,run_id)?.ok_or("任务尚未登记，结果没有覆盖其他历史。")?;
        let activity_lock = if recovery.is_some() {
            if run["origin"]["module"] != "journal-club" { return Err("原结果保存恢复只适用于组会任务。".into()); }
            if self.active_model_runs.lock().map_err(|_| "模块任务活动锁失效")?.contains(run_id) {
                return Err("原组会模型任务仍在执行，本次没有恢复保存。".into());
            }
            Some(self.model_activity_claim(run_id)?)
        } else { self.model_activity_finish_guard(&run)?; None };
        let terminal=packet_matches_run(args,&run)?;
        let terminal_fingerprint=fingerprint(&terminal);
        if native_cancellation_revision(&run)?.is_some() {
            let original=pending::read(&self.paths.vault_dir,run_id)?;
            // Hold the write lock so another Core cannot replace the checked packet before cleanup.
            let cleanup_error=if original.as_ref().is_some_and(|entry|entry["packetFingerprint"]==fingerprint(args)) {
                pending::cleanup(&self.paths.vault_dir,run_id).err()
            }else{None};
            tx.commit().map_err(|error|err("原生取消确认",error))?;
            drop(db);drop(activity_lock);
            self.model_activity_release(run_id)?;
            let mut receipt=json!({"run":self.model_public_run(run)?,"reused":true,"nativeCancellationAcknowledged":true});
            if let Some(message)=cleanup_error {receipt["pendingCleanupError"]=json!(message);}
            if let Some(entry)=original {
                if entry["packetFingerprint"]!=fingerprint(args) {
                    receipt["pendingPreserved"]=json!(true);
                    receipt["pendingConflict"]=json!("原待保存包与持久取消事实不同，原件保留供核对。");
                }
            }
            return Ok(receipt);
        }
        if let Some(entry)=pending::read(&self.paths.vault_dir,run_id)? {
            if entry["packetFingerprint"]!=fingerprint(args) {return Err("本次结果与已接管的待保存包不同；两份原件均未覆盖。".into());}
        }
        if run["state"]!="running" {
            drop(activity_lock);
            self.model_activity_release(run_id)?;
            let mut receipt=json!({"run":self.model_public_run(run)?,"reused":true});
            if let Err(message)=pending::cleanup(&self.paths.vault_dir,run_id) {receipt["pendingCleanupError"]=json!(message);}
            return Ok(receipt);
        }
        if let Some(entry) = recovery {
            pending::persist(&self.paths.vault_dir, entry)?;
            let saved = pending::read(&self.paths.vault_dir, run_id)?.ok_or("原结果包尚未可靠保存，恢复没有继续。")?;
            if saved["packetFingerprint"] != entry["packetFingerprint"] { return Err("原结果包读回指纹不同，恢复没有覆盖原件。".into()); }
            run["saveRecovery"] = json!({"formatVersion":1,"kind":"explicit-ended-save","confirmedAt":now(),"packetFingerprint":entry["packetFingerprint"],"fromRevision":run["revision"],"originalExecutionOwner":run.get("executionOwner").cloned().unwrap_or(Value::Null)});
        }
        let timestamp=now();
        for key in ["state","result","error","proposal","inferenceStarted"] {run[key]=terminal[key].clone();}
        run["terminalFingerprint"]=json!(terminal_fingerprint);
        run["revision"]=json!(run["revision"].as_u64().unwrap()+1);
        run["updatedAt"]=json!(timestamp);
        run["completedAt"]=run["updatedAt"].clone();
        store(&tx,&run)?;
        tx.commit().map_err(|error|err("任务结果提交",error))?;
        if recovery.is_some() {
            let saved = row(&db, run_id)?.ok_or("原结果已经提交，但记录读回尚未确认；原包保留。")?;
            if saved != run { return Err("原结果已经提交，但保存记录读回不同；原包保留供核对。".into()); }
        }
        drop(activity_lock);
        self.model_activity_release(run_id)?;
        let mut receipt=json!({"run":self.model_public_run(run)?,"reused":false});
        if let Err(message)=pending::cleanup(&self.paths.vault_dir,run_id) {receipt["pendingCleanupError"]=json!(message);}
        Ok(receipt)
    }

    fn model_run_handoff(&self,args:&Value)->CoreResult<Value> {
        record_size(&args["pending"]["packet"])?;
        if args.to_string().len()>MAX_RECORD_BYTES+2048 {return Err("结果接管封套超过保存预算，运行保护保留。".into());}
        self.model_workspace(args)?;
        let run_id=required_id(args,"id")?;
        if args["inferenceFinished"]!=true {return Err("模型任务尚未确认结束，不能释放运行保护。".into());}
        let entry=pending::validate(&args["pending"],run_id)?;
        let packet=&entry["packet"];
        if packet["workspaceId"]!=args["workspaceId"]||packet["expectedRevision"]!=args["expectedRevision"] {return Err("接管确认与完整结果包的工作区或版本不同。".into());}
        // Serialize with another Core's cancellation/finish through publication and readback.
        // Files and SQLite have no joint commit; a failed commit must leave the packet intact.
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("结果接管事务",error))?;
        let run=row(&tx,run_id)?.ok_or("原任务不存在，不能接管另一任务的结果。")?;
        self.model_activity_finish_guard(&run)?;
        packet_matches_run(packet,&run)?;
        let reused=pending::persist(&self.paths.vault_dir,&entry)?;
        let saved=pending::read(&self.paths.vault_dir,run_id)?.ok_or("完整结果包尚未落盘，运行保护保留。")?;
        if saved["packetFingerprint"]!=entry["packetFingerprint"] {return Err("待保存包回读不一致；运行保护保留，原件未覆盖。".into());}
        tx.commit().map_err(|error|err("结果接管确认，原包保留",error))?;
        drop(db);
        self.model_activity_release(run_id)?;
        Ok(json!({"id":run_id,"workspaceId":args["workspaceId"],"expectedRevision":args["expectedRevision"],"inferenceFinished":true,"active":false,"durable":true,"pendingFingerprint":saved["packetFingerprint"],"canonicalPacket":canonical(packet).to_string(),"reused":reused}))
    }

    pub(crate) fn model_pending_guard(&self)->CoreResult<()> {
        if !pending::list(&self.paths.vault_dir)?.is_empty() {return Err("仍有模型结果已接管但未入库，请在模型任务中重试保存；保存完成后再开始新任务、备份、恢复或迁移。完整结果包和原记录已保留。".into());}
        Ok(())
    }

    fn model_run_pending_list(&self,args:&Value)->CoreResult<Value> {
        self.model_workspace(args)?;
        let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let mut items=Vec::new();
        for entry in pending::list(&self.paths.vault_dir)? {
            self.model_workspace(&entry["packet"])?;
            let run=row(&db,text(&entry["packet"],"id"))?.ok_or("待保存包的原运行不存在；原件已保留，请恢复对应工作区。")?;
            let mut item=project(&entry,&["formatVersion","packet","queuedAt"]);
            if let Err(message)=packet_matches_run(&entry["packet"],&run) {
                if native_cancellation_revision(&run)?.is_none() {return Err(message);}
                item["persistenceConflict"]=json!({"code":"native-cancellation","state":"cancelled","message":message,"originalPreserved":true});
            }
            items.push(item);
        }
        Ok(json!({"items":items}))
    }

    fn model_run_get(&self,args:&Value)->CoreResult<Value> {
        self.model_workspace(args)?;
        let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let run=row(&db,required_id(args,"id")?)?.ok_or("没有找到这次任务。")?;
        if run["workspaceId"]!=args["workspaceId"] {return Err("任务属于另一工作区。".into());}
        Ok(json!({"run":self.model_public_run(run)?}))
    }

    fn model_run_list(&self,args:&Value)->CoreResult<Value> {
        self.model_workspace(args)?;
        let limit=args["limit"].as_u64().unwrap_or(50).clamp(1,100);
        let cursor:Value=if args["cursor"].is_null(){Value::Null}else{serde_json::from_str(args["cursor"].as_str().ok_or("任务列表游标无效。")?).map_err(|_|"任务列表游标无效。")?};
        if !cursor.is_null() && (text(&cursor,"updatedAt").is_empty()||!crate::reading::valid_id(text(&cursor,"id"))) {return Err("任务列表游标无效。".into());}
        let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let mut statement=db.prepare("SELECT id,updated_at FROM model_runs WHERE workspace_id=?1 AND (?2='' OR module=?2) AND (?3='' OR object_id=?3) AND (?4='' OR project_id=?4) AND (?5='' OR updated_at<?5 OR (updated_at=?5 AND id<?6)) ORDER BY updated_at DESC,id DESC LIMIT ?7").map_err(|error|err("任务列表",error))?;
        let scanned=statement.query_map(params![text(args,"workspaceId"),text(args,"module"),text(args,"objectId"),text(args,"projectId"),text(&cursor,"updatedAt"),text(&cursor,"id"),limit],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).map_err(|error|err("任务列表",error))?.collect::<Result<Vec<_>,_>>().map_err(|error|err("任务列表",error))?;
        let mut items=Vec::new();
        let mut read_failures=Vec::new();
        for (run_id,updated_at) in &scanned {
            let checked=row(&db,run_id).and_then(|run|run.ok_or_else(||"任务列表记录已失效。".into())).and_then(|run|self.model_public_run(run));
            let run=match checked {
                Ok(run)=>run,
                Err(_)=>{
                    read_failures.push(json!({"id":run_id,"updatedAt":updated_at,"message":"任务记录读取或校验失败；原记录已保留，请单独读取核对。"}));
                    continue;
                }
            };
            let mut item=project(&run,&["id","workspaceId","purpose","state","revision","startedAt","updatedAt","completedAt"]);
            item["origin"]=project(&run["origin"],&["module","objectId","projectId","cwd"]);
            for key in ["module","objectId","projectId","cwd"] {item[key]=run["origin"][key].clone();}
            item["target"]=if run["target"].is_object(){project(&run["target"],&["kind","mode","id"])}else{Value::Null};
            item["model"]=run["result"]["model"].clone();
            item["preview"]=json!(text(&run["result"],"text").chars().take(200).collect::<String>());
            item["hasProposal"]=json!(run["proposal"].is_object());
            item["applied"]=json!(run["proposal"]["applied"]==true);
            item["proposal"]=if run["proposal"].is_object(){json!({"applied":item["applied"]})}else{Value::Null};
            item["active"]=run["active"].clone();
            if let Some(source)=run.get("proposalRecovery") {item["proposalRecovery"]=source.clone();}
            items.push(item);
        }
        let next=if scanned.len()==limit as usize {scanned.last().map(|(run_id,updated_at)|json!({"updatedAt":updated_at,"id":run_id}).to_string())}else{None};
        Ok(json!({"items":items,"readFailures":read_failures,"nextCursor":next}))
    }

    fn model_run_apply(&self,args:&Value)->CoreResult<Value> {
        self.model_workspace(args)?;
        if args["confirmed"]!=true {return Err("修改建议需要审核确认，原内容已保留。".into());}
        let mut db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error|err("任务建议应用事务",error))?;
        let mut run=recover_role_tool_proposal(row(&tx,required_id(args,"id")?)?.ok_or("任务建议不存在。")?)?;
        if run["workspaceId"]!=args["workspaceId"] || !run["proposal"].is_object() || run["proposal"]["fingerprint"]!=args["proposalFingerprint"] {return Err("修改建议身份已变化，请重新审核。".into());}
        if run["proposal"]["applied"]==true {return Ok(json!({"run":self.model_public_run(run.clone())?,"object":run["applyReceipt"]["object"],"localSaved":true,"reused":true}));}
        if matches!(text(&run["proposal"],"reviewDecision"),"rejected"|"continue-requested"){return Err("此建议已拒绝或要求继续修改，请审核新建议。".into());}
        if run["state"]!="completed" || run["revision"].as_u64()!=args["expectedRevision"].as_u64() {return Err("任务建议版本已变化，请重新读取。".into());}
        let target=run["target"].clone();
        let after=run["proposal"]["after"].clone();
        let kind=text(&target,"kind");
        let mode=text(&target,"mode");
        let mut save_args=after;
        if mode=="update" && kind!="skill" && !crate::config_targets::supported(kind) {
            let current=target_before(&tx,&json!({"kind":kind,"mode":mode,"id":target["id"],"expectedUpdatedAt":target["before"]["updatedAt"]}),&run["origin"])?;
            if current["beforeFingerprint"]!=target["beforeFingerprint"] || current["lifecycle"]!=target["lifecycle"] {return Err("原内容或生命周期已变化，旧建议没有覆盖它。".into());}
            save_args["id"]=target["id"].clone();
            save_args["expectedUpdatedAt"]=target["before"]["updatedAt"].clone();
        }
        let object=if kind=="skill" {
            self.skill_proposal_apply_in_transaction(&tx,&target,&run["proposal"])?
        }else if crate::config_targets::supported(kind) {
            crate::config_targets::apply_in_transaction(self,&tx,&target,&run["proposal"],&run["origin"])?
        }else if kind=="note" {
            save_args["paperId"]=if mode=="create"{target["paperId"].clone()}else{target["before"]["paperId"].clone()};
            if mode=="create" { target_before(&tx,&json!({"kind":"note","mode":"create","paperId":target["paperId"]}),&run["origin"])?; }
            if save_args["title"].is_null(){save_args["title"]=target["before"]["title"].clone();}
            self.note_save_in_transaction(&tx,&save_args)?.0
        }else if kind=="project"{self.project_save_in_transaction(&tx,&save_args)?}else{return Err("此建议尚未支持保存。".into());};
        run["proposal"]["applied"]=json!(true);
        run["proposal"]["reviewDecision"]=json!("accepted");
        run["proposal"]["appliedAt"]=json!(now());
        run["proposal"]["objectId"]=object["id"].clone();
        run["applyReceipt"]=json!({"object":object,"localSaved":true});
        run["revision"]=json!(run["revision"].as_u64().unwrap()+1);
        run["updatedAt"]=json!(now());
        store(&tx,&run)?;
        tx.commit().map_err(|error|err("任务建议应用提交",error))?;
        drop(db);
        let projection=if kind=="note"{self.project_note(text(&object,"id")).unwrap_or_else(|message|json!({"status":"failed","localSaved":true,"message":message}))}else{Value::Null};
        Ok(json!({"run":self.model_public_run(run)?,"object":object,"localSaved":true,"projection":projection,"reused":false}))
    }

    fn model_run_review(&self,args:&Value)->CoreResult<Value> {
        self.model_workspace(args)?;
        let decision=text(args,"decision");
        if !matches!(decision,"rejected"|"continue-requested")||args["confirmed"]!=true{return Err("请明确确认拒绝或继续修改此建议。".into());}
        let mut db=self.db.lock().map_err(|_|"SQLite锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("建议审核事务",e))?;
        let mut run=recover_role_tool_proposal(row(&tx,required_id(args,"id")?)?.ok_or("审核任务不存在。")?)?;
        if run["workspaceId"]!=args["workspaceId"]||run["state"]!="completed"||!run["proposal"].is_object()||run["proposal"]["fingerprint"]!=args["proposalFingerprint"]||run["proposal"]["applied"]==true{return Err("建议身份或审核状态已变化。".into());}
        if run["proposal"]["reviewDecision"]==decision{return Ok(json!({"run":self.model_public_run(run)?,"reused":true,"localSaved":true}));}
        if run["revision"]!=args["expectedRevision"] {return Err("建议版本已变化，请重新读取。".into());}
        run["proposal"]["reviewDecision"]=json!(decision);run["proposal"]["reviewedAt"]=json!(now());
        run["revision"]=json!(run["revision"].as_u64().unwrap()+1);run["updatedAt"]=json!(now());
        store(&tx,&run)?;tx.commit().map_err(|e|err("审核决策提交",e))?;
        Ok(json!({"run":self.model_public_run(run)?,"reused":false,"localSaved":true}))
    }
    fn skill_model_proposal_preview(&self,args:&Value)->CoreResult<Value> {
        self.model_workspace(args)?;
        let db=self.db.lock().map_err(|_|"SQLite 锁失效")?;
        let run=row(&db,required_id(args,"runId")?)?.ok_or("Skill 提案任务不存在。")?;
        if run["workspaceId"]!=args["workspaceId"]||run["state"]!="completed"||run["target"]["kind"]!="skill"||!run["proposal"].is_object()||run["proposal"]["applied"]==true||run["revision"]!=args["expectedRunRevision"]||run["proposal"]["fingerprint"]!=args["proposalFingerprint"]{return Err("Skill 提案身份、运行版本或应用状态已变化，请重新读取。".into());}
        let mut preview=self.skill_proposal_preview_in_transaction(&db,&run["target"],&run["proposal"])?;
        preview["runId"]=run["id"].clone();preview["runRevision"]=run["revision"].clone();preview["proposalFingerprint"]=run["proposal"]["fingerprint"].clone();
        Ok(preview)
    }
}
