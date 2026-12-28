use crate::{err, id, now, text, Core, CoreResult};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

impl Core {
    /// The last 100 runs, newest first. With `{summary:true}` the candidates and the
    /// per-request records are left out (read one run with `discovery.status`).
    pub(crate) fn discovery_history(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let mut stmt = db.prepare("SELECT data,state,updated_at FROM discovery_runs ORDER BY started_at DESC LIMIT 100").map_err(|e|err("检索历史",e))?;
        let rows = stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).map_err(|e|err("检索历史",e))?;
        let mut items = Vec::new();
        for row in rows {
            let (data,state,updated) = row.map_err(|e|err("检索历史",e))?;
            let mut item:Value = serde_json::from_str(&data).map_err(|e|err("检索历史",e))?;
            item["state"] = json!(state);
            item["updatedAt"] = json!(updated);
            if args["summary"] == true {
                let candidates = item["items"].as_array().map(Vec::len).unwrap_or(0);
                let rounds = item["rounds"].as_array().map(Vec::len);
                item = json!({"runId":item["runId"],"mode":if item["mode"].is_string(){item["mode"].clone()}else{json!("single")},"query":item["query"],"state":state,"updatedAt":updated,"startedAt":item["startedAt"],"retrievedAt":item["retrievedAt"],"candidateCount":candidates,"rounds":rounds,"partialCoverage":item["partialCoverage"],"stopCondition":item["stopCondition"],"error":item["error"],
                    "roleId":item["roleId"],"roleName":item["roleName"],"configVersion":item["configVersion"],
                    "stage":item["stage"],"steps":item["steps"],"next":item["next"],
                    "completedSources":item["completedSources"],"totalSources":item["totalSources"],"counts":item["counts"],"selectedCount":item["selected"].as_array().map(Vec::len)});
            }
            items.push(item);
        }
        Ok(json!({"items":items}))
    }
    pub(crate) fn discovery_status(&self, args: &Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let (data, state): (String,String) = db.query_row("SELECT data,state FROM discovery_runs WHERE id=?1", [text(args,"runId")], |r| Ok((r.get(0)?,r.get(1)?))).map_err(|e|err("检索进度",e))?;
        let mut value:Value = serde_json::from_str(&data).map_err(|e|err("检索进度",e))?;
        value["state"] = json!(state);
        Ok(value)
    }
    /// Stops a run: one that is executing stops before its next request; a multi-round run
    /// waiting between rounds will not start another round.
    pub(crate) fn discovery_cancel(&self, args: &Value) -> CoreResult<Value> {
        let run_id = text(args,"runId");
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let changed = db.execute("UPDATE discovery_runs SET state='cancelled',updated_at=?1 WHERE id=?2 AND state IN ('running','waiting')",params![now(),run_id]).map_err(|e|err("取消检索",e))?;
        drop(db);
        if changed == 0 {
            let value = self.discovery_status(args)?;
            return Ok(json!({"runId":run_id,"state":value["state"],"cancelRequested":false}));
        }
        Ok(json!({"runId":run_id,"state":"cancelled","cancelRequested":true,"notice":"停止后续检索；当前网络请求结束后保存已取得结果。"}))
    }
    pub(crate) fn discovery_progress(&self, run_id:&str, data:&Value) -> CoreResult<()> {
        self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("UPDATE discovery_runs SET data=?1,updated_at=?2 WHERE id=?3", params![data.to_string(),now(),run_id]).map_err(|e|err("检索进度保存",e))?;
        Ok(())
    }
    pub(crate) fn graph_save(&self, args: &Value) -> CoreResult<Value> {
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error| err("图谱保存事务", error))?;
        let result = self.graph_save_in_transaction(&tx, args)?;
        tx.commit().map_err(|error| err("图谱保存提交", error))?;
        Ok(result)
    }

    pub(crate) fn graph_save_in_transaction(&self, db: &Connection, args: &Value) -> CoreResult<Value> {
        let nodes = args["nodes"].as_array().ok_or("图谱需要nodes数组")?;
        let edges = args["edges"].as_array().ok_or("图谱需要edges数组")?;
        if nodes.is_empty() || nodes.len() > 300 || edges.len() > 600 {
            return Err("图谱保存需要1至300节点，最多600条边；请缩小图谱后保存".into());
        }
        let name = text(args,"name").trim();
        if name.is_empty() || name.chars().count() > 200 {
            return Err("请输入200字以内的图谱名称".into());
        }
        let graph_id = if text(args,"id").is_empty() {id("graph")} else {text(args,"id").to_string()};
        if !graph_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("图谱ID无效".into());
        }
        if args["expectedAbsent"]==true&&db.query_row("SELECT id FROM research_graphs WHERE id=?1",[&graph_id],|row|row.get::<_,String>(0)).optional().map_err(|error|err("图谱新建守卫",error))?.is_some() {return Err("图谱ID已存在，原图未覆盖，请重新核对保存回执。".into());}
        if args.get("expectedUpdatedAt").is_some()||args.get("expectedFingerprint").is_some() {
            let current=self.graph_read_in_transaction(db,&graph_id)?;
            if args.get("expectedUpdatedAt").is_some_and(|value|value!=&current["updatedAt"])||args.get("expectedFingerprint").is_some_and(|value|value!=&current["configFingerprint"]) {return Err("图谱已更新，请重新读取并审核；原图未修改。".into());}
        }
        let mut ids = std::collections::HashSet::new();
        let mut saved_nodes = Vec::new();
        for node in nodes {
            let stable_id = text(node,"id");
            if !ids.insert(stable_id.to_string()) {
                continue;
            }
            let (raw, status, cached_at): (String, String, String) = db.query_row("SELECT metadata,triage,cached_at FROM papers WHERE id=?1 OR zotero_key=?1", [stable_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).map_err(|error| err("图谱文献读取", error))?;
            let mut paper: Value = serde_json::from_str(&raw).map_err(|error| err("图谱文献记录", error))?;
            paper["status"] = json!(status);
            paper["cachedAt"] = json!(cached_at);
            if let Some(position) = node.get("position") {
                if position["x"].as_f64().is_some_and(f64::is_finite) && position["y"].as_f64().is_some_and(f64::is_finite) {
                    paper["position"] = position.clone();
                }
            }
            saved_nodes.push(paper);
        }
        let mut saved_edges = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for edge in edges {
            let source = text(edge,"source");
            let target = text(edge,"target");
            if !ids.contains(source) || !ids.contains(target) || source == target {
                return Err("图谱边的来源与目标必须属于当前节点集合".into());
            }
            if !seen.insert((source.to_string(),target.to_string())) {
                continue;
            }
            let stored:String = db.query_row("SELECT data FROM citations WHERE source_id=?1 AND target_id=?2", params![source,target], |r|r.get(0)).map_err(|_| "只能保存工作站已检索或已核验的真实引用关系".to_string())?;
            saved_edges.push(serde_json::from_str::<Value>(&stored).map_err(|e|err("引用边",e))?);
        }
        // What the user was looking at: relation kinds, filters, layout and limits. Stored as
        // given; it selects among real relations and never adds any.
        let view = match args.get("view").filter(|v| !v.is_null()) {
            Some(view) if view.is_object() && view.to_string().len() <= 8000 => view.clone(),
            Some(_) => return Err("图谱视图设置无效或过大".into()),
            None => Value::Null,
        };
        let mut result = json!({"id":graph_id,"name":name,"nodes":saved_nodes,"edges":saved_edges,"updatedAt":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),"source":"saved-workbench-graph","yearFrom":args["yearFrom"],"yearTo":args["yearTo"],"view":view});
        db.execute("INSERT INTO research_graphs(id,name,data,updated_at) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET name=excluded.name,data=excluded.data,updated_at=excluded.updated_at",params![graph_id,name,result.to_string(),text(&result,"updatedAt")]).map_err(|e|err("图谱保存",e))?;
        result["configFingerprint"] = json!(crate::config_targets::config_fingerprint(&result));
        Ok(result)
    }
    pub(crate) fn graph_list(&self) -> CoreResult<Value> {
        let graphs = self.json_records("SELECT data FROM research_graphs WHERE ?1='' ORDER BY updated_at DESC LIMIT 100", "")?;
        let items = graphs["items"].as_array().into_iter().flatten().map(|g| json!({"id":g["id"],"name":g["name"],"updatedAt":g["updatedAt"],"nodeCount":g["nodes"].as_array().map(Vec::len).unwrap_or(0),"edgeCount":g["edges"].as_array().map(Vec::len).unwrap_or(0)})).collect::<Vec<_>>();
        Ok(json!({"items":items}))
    }
    pub(crate) fn graph_get(&self, args:&Value) -> CoreResult<Value> {
        let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        self.graph_read_in_transaction(&db, text(args, "id"))
    }

    pub(crate) fn graph_read_in_transaction(&self, db: &Connection, graph_id: &str) -> CoreResult<Value> {
        let raw: String = db.query_row("SELECT data FROM research_graphs WHERE id=?1", [graph_id], |row| row.get(0)).optional().map_err(|error| err("研究关系图读取", error))?.ok_or("没有找到保存的图谱。")?;
        let mut graph: Value = serde_json::from_str(&raw).map_err(|error| err("研究关系图记录无效", error))?;
        if !graph.is_object() || graph["id"] != graph_id { return Err("研究关系图身份无效。".into()); }
        graph["configFingerprint"] = json!(crate::config_targets::config_fingerprint(&graph));
        Ok(graph)
    }
}
