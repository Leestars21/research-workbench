use super::scoring;
use crate::{err, now, text, Core, CoreResult};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashSet;

impl Core {
    pub(super) fn role_candidate_snapshot(&self, args: &Value) -> CoreResult<Value> {
        let (raw,state,revision):(String,String,String)=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.query_row("SELECT data,state,updated_at FROM discovery_runs WHERE id=?1",[text(args,"runId")],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|e|err("调研候选读取",e))?;
        let mut run:Value=serde_json::from_str(&raw).map_err(|e|err("调研候选记录",e))?;
        if run["mode"]!="role"{return Err("此记录不是角色调研任务".into());}
        run["state"]=json!(state);run["candidateRevision"]=json!(revision);Ok(run)
    }
    pub(super) fn role_candidate_decision(&self, args: &Value) -> CoreResult<Value> {
        let mut run = self.role_candidate_snapshot(args)?;
        let original_state = text(&run, "state").to_string();
        if !matches!(text(&run,"state"),"completed"|"partial"|"waiting"|"interrupted") || run["review"]["status"]=="generating" || run["reads"].as_array().into_iter().flatten().any(|r|r["status"]=="generating") {
            return Err("请先结束当前调研步骤，再筛选候选。".into());
        }
        let expected=text(args,"expectedUpdatedAt");
        if expected.is_empty() || expected!=text(&run,"candidateRevision") {return Err("调研记录已变化，请重新读取后筛选。".into());}
        let action=text(args,"action");
        if !matches!(action,"keep"|"ignore"|"exclude"|"pending"|"undo") {return Err("候选决定无效。".into());}
        let paper=run["items"].as_array_mut().and_then(|items|items.iter_mut().find(|p|p["id"]==args["paperId"])).ok_or("候选不属于这次调研。")?;
        if !paper["decisionHistory"].is_array(){paper["decisionHistory"]=json!([]);}
        if action=="undo" {
            let previous=paper["decisionHistory"].as_array_mut().unwrap().pop().ok_or("这条候选没有可撤销的人工决定。")?;
            paper["userDecision"]=previous["previous"].clone();
        } else {
            if paper["userDecision"]["action"]==action {return Ok(run);}
            let previous=paper["userDecision"].clone();
            paper["decisionHistory"].as_array_mut().unwrap().push(json!({"action":action,"previous":previous,"recordedAt":now()}));
            paper["userDecision"]=json!({"action":action,"reason":text(args,"reason").chars().take(500).collect::<String>(),"recordedAt":now(),"scope":if action=="exclude"{"future-runs"}else{"this-run"}});
        }
        let before_selected=run["items"].as_array().unwrap().iter().filter(|p|p["selected"]==true).map(|p|p["id"].clone()).collect::<HashSet<_>>();
        let role=run["configSnapshot"].clone();
        let mut items=run["items"].as_array().unwrap().iter().map(|p|scoring::screen(p,&role,&run)).collect::<Vec<_>>();
        run["quota"]=scoring::select(&mut items,&role);
        let after_selected=items.iter().filter(|p|p["selected"]==true).map(|p|p["id"].clone()).collect::<HashSet<_>>();
        if before_selected!=after_selected {
            run["review"]["staleAfterLibraryRefresh"]=json!(true);
            run["review"]["standardOutputsComplete"]=json!(false);
            run["outputsStale"]=json!(run["outputs"].is_array());
            if run["state"]=="completed" {run["state"]=json!("partial");}
        }
        run["items"]=json!(items);
        let stamp=now();run["updatedAt"]=json!(stamp);run["candidateRevision"]=json!(stamp);
        let changed=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?.execute("UPDATE discovery_runs SET data=?1,updated_at=?2,state=?6 WHERE id=?3 AND updated_at=?4 AND state=?5",params![run.to_string(),stamp,text(&run,"runId"),expected,original_state,text(&run,"state")]).map_err(|e|err("候选决定保存",e))?;
        if changed!=1{return Err("调研记录已被其他操作修改，人工决定未覆盖旧记录。".into());}
        Ok(run)
    }
}
