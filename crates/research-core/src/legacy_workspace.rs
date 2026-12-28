use crate::{err, hash, now, text, Core, CoreResult};
use rusqlite::params;
use serde_json::{json, Value};
use std::{fs, path::{Path, PathBuf}};

const SOURCE_CONFIGS:[(&str,&str);4] = [("research-profile","data/config/current_research_profile.json"),("query-groups","data/config/uq_query_groups.json"),("priority-journals","data/config/priority_journals.json"),("extension-reading","data/config/extension_reading_config.json")];
#[path = "legacy_sources.rs"]
mod sources;
fn source_json(path:&Path) -> CoreResult<Value> {
    if fs::metadata(path).map_err(|e|err("旧配置读取",e))?.len()>5*1024*1024 {return Err("旧工作区配置超过5MB限制".into());}
    let bytes = fs::read(path).map_err(|e|err("旧工作区配置",e))?;
    if bytes.len()>5*1024*1024 {return Err("旧工作区配置超过5MB限制".into());}
    let mut value:Value = serde_json::from_slice(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes)).map_err(|e|err("旧工作区配置",e))?;
    remove_private_fields(&mut value);
    Ok(value)
}
fn remove_private_fields(value:&mut Value) {
    match value {
        Value::Object(object)=>{
            object.retain(|key,_|!["token","secret","apikey","api_key","password","credential","cookie"].iter().any(|s|key.to_lowercase().contains(s)));
            for child in object.values_mut(){remove_private_fields(child);}
        },
        Value::Array(items)=>for item in items{remove_private_fields(item)},
        _=>{}
    }
}
fn history(root: &Path, args: &Value) -> CoreResult<Value> { sources::history(root,args) }
pub fn inspect_legacy_workspace(path: &Path) -> CoreResult<Value> { sources::inspect(path) }

impl Core {
    fn legacy_connections(&self) -> CoreResult<Value> {Ok(self.get_setting("automationConnections")?.unwrap_or(json!({"items":[]})))}
    fn legacy_connection_record(&self,id:&str) -> CoreResult<Value> {
        self.legacy_connections()?["items"].as_array().into_iter().flatten().find(|v|text(v,"id")==id).cloned().ok_or("未找到文献调研来源目录关联，请先关联".into())
    }
    fn legacy_connection(&self,id:&str) -> CoreResult<Value> {
        let connection=self.legacy_connection_record(id)?;
        if !text(&connection,"disconnectedAt").is_empty(){return Err("该文献调研来源目录已解除关联，请恢复后读取".into());}
        Ok(connection)
    }
    fn save_legacy_connection(&self,connection:Value) -> CoreResult<Value> {
        let mut stored=self.legacy_connections()?;
        let items=stored["items"].as_array_mut().ok_or("目录关联配置无效")?;
        let mut merged=items.iter().find(|v|v["id"]==connection["id"]).cloned().unwrap_or(json!({}));
        let fields=merged.as_object_mut().ok_or("目录关联记录无效")?;
        for (key,value) in connection.as_object().ok_or("目录关联记录无效")? {
            if key=="disconnectedAt"&&value.is_null(){fields.remove(key);}else{fields.insert(key.clone(),value.clone());}
        }
        items.retain(|v|v["id"]!=merged["id"]);
        items.insert(0,merged.clone());
        self.put_setting("automationConnections",&stored)?;
        Ok(merged)
    }
    pub(crate) fn legacy_call(&self,op:&str,args:&Value) -> CoreResult<Value> {
        match op {
            "automation.workspace.list"=>{
                let mut stored=self.legacy_connections()?;
                if args["includeDisconnected"]!=true {
                    let items=stored["items"].as_array_mut().ok_or("目录关联配置无效")?;
                    items.retain(|connection|text(connection,"disconnectedAt").is_empty());
                }
                Ok(stored)
            },
            "automation.workspace.inspect"=>inspect_legacy_workspace(Path::new(text(args,"path"))),
            "automation.workspace.connect"=>{
                let checked=inspect_legacy_workspace(Path::new(text(args,"path")))?;
                if checked["compatibility"]["readAllowed"]!=true{return Err("文献调研来源目录只读检查未通过，未保存关联".into());}
                self.save_legacy_connection(json!({"id":checked["id"],"path":checked["path"],"name":checked["name"],"mode":"read-only","fingerprint":checked["fingerprint"],"connectedAt":now(),"disconnectedAt":null,"compatibility":checked["compatibility"]}))
            },
            "automation.workspace.disconnect"=>{
                let mut connection=self.legacy_connection_record(text(args,"connectionId"))?;
                if text(&connection,"disconnectedAt").is_empty(){connection["disconnectedAt"]=json!(now());}
                self.save_legacy_connection(connection)
            },
            "automation.workspace.restore"=>{
                let connection=self.legacy_connection_record(text(args,"connectionId"))?;
                let checked=inspect_legacy_workspace(Path::new(text(&connection,"path")))?;
                if checked["compatibility"]["readAllowed"]!=true{return Err("文献调研来源目录检查未通过，未恢复关联".into());}
                if checked["id"]!=connection["id"]{return Err("文献调研来源目录身份已变化，未恢复原关联；请检查新目录后另行关联".into());}
                self.save_legacy_connection(json!({"id":connection["id"],"path":checked["path"],"name":checked["name"],"compatibility":checked["compatibility"],"fingerprint":checked["fingerprint"],"disconnectedAt":null,"restoredAt":now()}))
            },
            "automation.workspace.history"|"automation.workspace.report"|"automation.workspace.validate"|"automation.workspace.adopt"=>{
                let connection=self.legacy_connection(text(args,"connectionId"))?;
                let root=PathBuf::from(text(&connection,"path")).canonicalize().map_err(|e|err("旧连接路径",e))?;
                if op=="automation.workspace.history"{return history(&root,args);}
                if op=="automation.workspace.report"{
                    if text(args,"runId").trim().is_empty(){return Err("请选择需要查看的历史运行".into());}
                    let records=history(&root,&json!({"runId":args["runId"],"limit":1}))?;
                    let row=records["items"].as_array().and_then(|v|v.first()).ok_or("未找到该历史运行")?;
                    let path=PathBuf::from(text(row,"reportPath"));
                    if text(row,"reportPath").is_empty(){return Err("历史报告路径失效或超出旧工作区范围；原文件未修改".into());}
                    if fs::metadata(&path).map_err(|e|err("旧报告读取",e))?.len()>2*1024*1024{return Err("报告超过2MB，请用本地编辑器打开".into());}
                    let bytes=fs::read(&path).map_err(|e|err("旧报告读取",e))?;
                    if bytes.len()>2*1024*1024{return Err("报告超过2MB，请用本地编辑器打开".into());}
                    let content=String::from_utf8(bytes).map_err(|e|err("旧报告编码",e))?;
                    return Ok(json!({"runId":args["runId"],"path":path,"content":content,"source":"legacy-read-only","sourceModified":false}));
                }
                let checked=inspect_legacy_workspace(&root)?;
                if op=="automation.workspace.validate"{return Ok(json!({"connectionId":connection["id"],"sourceUnchanged":checked["fingerprint"]==connection["fingerprint"],"fingerprintScope":"supported-configurations,tasks,historical-reports,database-file-and-wal-identity","fullArchiveReplayVerified":false,"readCompatible":checked["compatibility"]["readAllowed"],"adoptCompatible":false,"inspection":checked,"dryRun":true,"originalRunnerExecuted":false,"sourceModified":false}));}
                if args["confirmed"]!=true{return Err("接管需要用户明确确认；当前没有启用任务".into());}
                if args["expectedFingerprint"]!=checked["fingerprint"]{return Err("旧工作区已变化，请重新检查后确认；未接管".into());}
                Err("完整runner忠实兼容与调度所有权尚未验收，不能接管或启用任务。只读连接与配置导入仍可使用。".into())
            },
            "automation.workspace.import"=>{
                let checked=inspect_legacy_workspace(Path::new(text(args,"path")))?;
                if checked["compatibility"]["importAllowed"]!=true{return Err("旧工作区配置检查未通过，未导入".into());}
                if args["expectedFingerprint"]!=checked["fingerprint"]{return Err("来源指纹变化，请重新检查后导入；原文件未修改".into());}
                let connection_id=text(&checked,"id");
                let root=PathBuf::from(text(&checked,"path"));
                let destination=self.paths.vault_dir.join("automation-config").join(format!("{}-{}",connection_id,&text(&checked,"fingerprint")[..12]));
                fs::create_dir_all(&destination).map_err(|e|err("衍生配置目录",e))?;
                for (kind,relative) in SOURCE_CONFIGS {
                    let checked_config=checked["configs"].as_array().into_iter().flatten().find(|row|row["kind"]==kind&&row["status"]=="recognized");
                    let Some(checked_config)=checked_config else {continue;};
                    let path=root.join(relative);
                    if !sources::safe_file(&root,&path){return Err("旧配置路径已变化，未读取来源链接；请重新检查".into());}
                    let config=source_json(&path)?;
                    if checked_config["sha256"]!=hash(&fs::read(&path).map_err(|e|err("旧配置指纹",e))?){return Err("旧配置内容已变化，请重新检查；原文件未修改".into());}
                    let file=destination.join(Path::new(relative).file_name().unwrap());
                    if file.is_file()&&source_json(&file)?!=config{return Err("已有衍生配置被修改，请保留该版本并选择新的来源快照".into());}
                    if !file.exists(){crate::workspaces::atomic_json(&file,&config)?;}
                }
                let connection=self.save_legacy_connection(json!({"id":checked["id"],"path":checked["path"],"name":checked["name"],"mode":"imported-configuration","fingerprint":checked["fingerprint"],"configurationPath":destination,"importedAt":now(),"compatibility":checked["compatibility"],"disconnectedAt":null,"enabled":false}))?;
                let mut tasks=Vec::new();
                let imported_schedules=checked["schedules"].as_array().cloned().unwrap_or_default();
                let imported_schedules=if imported_schedules.is_empty(){vec![json!({"id":"research-policy","name":"旧科研策略","status":"PAUSED"})]}else{imported_schedules};
                let db=self.db.lock().map_err(|_|"SQLite锁失效".to_string())?;
                for schedule in imported_schedules {
                    let task_id=format!("{}-{}",connection_id,text(&schedule,"id"));
                    let task=json!({"id":task_id,"name":schedule["name"].as_str().unwrap_or("旧科研任务"),"query":checked["policy"]["topic"],"status":"paused","enabled":false,"executionMode":"legacy-fidelity-gated","connectionId":connection_id,"configurationPath":destination,"sourceSchedule":schedule,"systemScheduleRegistered":false,"compatibilityValidated":false,"createdAt":now()});
                    db.execute("INSERT INTO tasks(id,data,status) VALUES(?1,?2,'paused') ON CONFLICT(id) DO UPDATE SET data=excluded.data,status='paused'",params![task_id,task.to_string()]).map_err(|e|err("导入暂停配置任务",e))?;
                    tasks.push(task);
                }
                Ok(json!({"connection":connection,"tasks":tasks,"sourceModified":false,"enabled":false,"systemScheduleRegistered":false}))
            },
            _=>Err("旧工作区操作尚未实现".into())
        }
    }
}
