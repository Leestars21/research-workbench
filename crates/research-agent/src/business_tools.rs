//! Native tools remain bound to one persisted Core run and one fresh provider thread.
use super::*;
use std::collections::BTreeSet;

pub type BusinessToolCallback = Arc<dyn Fn(&str,Value)->Result<Value,String> + Send + Sync>;
#[derive(Clone)]
pub(crate) struct Binding { workspace_id:String,run_id:String,thread_id:String,tools:HashMap<String,String>,cancelled:Arc<std::sync::atomic::AtomicBool> }

pub(crate) fn registry(callback:&BusinessToolCallback,args:&Value,workspace:&str)->Result<(Binding,Value),String> {
    if args.as_object().is_none_or(|fields|fields.len()!=2)||args["workspaceId"]!=workspace {return Err("原生工具授权工作区或字段无效。".into());}
    let run_id=required_text(args,"runId")?;
    let receipt=callback("business.tools.list",args.clone())?;
    if receipt["workspaceId"]!=workspace||receipt["runId"]!=run_id {return Err("原生工具注册表与当前任务身份不一致。".into());}
    let tools=receipt["tools"].as_array().filter(|tools|!tools.is_empty()&&tools.len()<=24).ok_or("原生工具注册表为空或超过预算。")?;
    let mut names=HashMap::new();let mut specs=Vec::new();
    for tool in tools {
        let id=required_text(tool,"id")?;
        if id.len()>60||!id.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||matches!(b,b'.'|b'-'))||!tool["inputSchema"].is_object(){return Err("Core原生工具定义无效。".into());}
        let name=format!("rwb_{}",id.replace(['.','-'],"_"));
        if names.insert(name.clone(),id.to_string()).is_some(){return Err("原生工具名称冲突。".into());}
        specs.push(json!({"type":"function","name":name,"description":tool["description"],"inputSchema":tool["inputSchema"]}));
    }
    Ok((Binding{workspace_id:workspace.into(),run_id:run_id.into(),thread_id:String::new(),tools:names,cancelled:Arc::new(std::sync::atomic::AtomicBool::new(false))},json!(specs)))
}
impl Client {
    pub(crate) fn bind_business_thread(&self,mut binding:Binding,thread_id:&str)->Result<(),String> {
        if thread_id.is_empty(){return Err("原生工具注册未取得真实会话身份。".into());}
        binding.thread_id=thread_id.into();*self.business_binding.lock().map_err(|_|"原生工具绑定锁不可用")?=Some(binding);Ok(())
    }
    pub(crate) fn clear_business_binding(&self,args:&Value)->Reply {
        let _guard=self.business_gate.lock().map_err(|_|"业务工具执行锁不可用")?;
        let mut binding=self.business_binding.lock().map_err(|_|"业务工具绑定锁不可用")?;
        if let Some(current)=binding.as_ref(){if args["workspaceId"]!=current.workspace_id||args["runId"]!=current.run_id{return Err("不能清除另一业务任务的工具授权。".into());}}
        let cleared=binding.take().is_some();Ok(json!({"cleared":cleared}))
    }
    pub(crate) fn cancel_business_thread(&self,thread_id:&str) {
        if let Ok(binding)=self.business_binding.lock(){if let Some(binding)=binding.as_ref().filter(|binding|binding.thread_id==thread_id){binding.cancelled.store(true,Ordering::SeqCst);}}
    }
    pub(crate) fn receive_business_call(self:&Arc<Self>,id:Value,params:Value) {
        let client=self.clone();thread::spawn(move|| {
            let result=client.execute_business_call(&params);
            let (content,success)=match result {Ok(receipt)=>{let success=receipt["state"]=="completed";(receipt,success)},Err(message)=>(json!({"state":"failed","error":{"code":"business-tool-rejected","message":message}}),false)};
            let _=client.respond(id,json!({"contentItems":[{"type":"inputText","text":content.to_string()}],"success":success}));
        });
    }
    fn execute_business_call(&self,params:&Value)->Reply {
        let _guard=self.business_gate.lock().map_err(|_|"业务工具执行锁不可用")?;
        if self.protocol!=Protocol::AppServer||!params["arguments"].is_object()||params.to_string().len()>1024*1024||params["namespace"].as_str().is_some_and(|namespace|!namespace.is_empty()){return Err("原生业务工具协议或参数无效。".into());}
        let binding=self.business_binding.lock().map_err(|_|"业务工具绑定锁不可用")?.clone().ok_or("此会话没有当前业务任务的工具授权。")?;
        if binding.cancelled.load(Ordering::SeqCst){return Err("原生业务任务已取消，未继续读取资料。".into());}
        let state=self.state.lock().map_err(|_|"Agent状态锁不可用")?;
        if !state.connected||params["threadId"]!=binding.thread_id||state.thread_id.as_deref()!=Some(binding.thread_id.as_str())||state.turn_id.as_deref()!=params["turnId"].as_str()||state.turn_id.is_none(){return Err("原生工具请求不属于已授权的当前会话和回答。".into());}
        drop(state);
        let tool_id=binding.tools.get(required_text(params,"tool")?).ok_or("模型调用了本任务未注册的工具。")?;
        let call_id=required_text(params,"callId")?;
        if call_id.len()>100||!call_id.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_')){return Err("原生工具调用ID无效。".into());}
        let callback=self.business_tools.as_ref().ok_or("当前连接没有Core业务工具桥。")?;
        let receipt=callback("business.tools.call",json!({"workspaceId":binding.workspace_id,"runId":binding.run_id,"callId":call_id,"toolId":tool_id,"arguments":params["arguments"]}))?;
        if receipt["formatVersion"]!=1||receipt["workspaceId"]!=binding.workspace_id||receipt["runId"]!=binding.run_id||receipt["callId"]!=call_id||receipt["toolId"]!=tool_id.as_str()||receipt["arguments"]!=params["arguments"]||!matches!(receipt["state"].as_str(),Some("completed"|"failed")){return Err("Core业务工具回执身份不匹配，未返回另一任务的资料。".into());}
        let state=self.state.lock().map_err(|_|"Agent状态锁不可用")?;
        if binding.cancelled.load(Ordering::SeqCst)||!state.connected||state.thread_id.as_deref()!=Some(binding.thread_id.as_str())||state.turn_id.as_deref()!=params["turnId"].as_str(){return Err("原生工具读取结束时回答已取消或切换，回执保留在Core但未送入另一回答。".into());}
        Ok(receipt)
    }
}
pub(crate) type NativeRequests = Mutex<BTreeSet<String>>;

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn registry_maps_only_actual_core_definitions_and_binds_run_identity() {
        let callback:BusinessToolCallback=Arc::new(|_,args|Ok(json!({"workspaceId":args["workspaceId"],"runId":args["runId"],"tools":[{"id":"business.skill.list","description":"Actual tool","inputSchema":{"type":"object"}}]})));
        let (binding,specs)=registry(&callback,&json!({"workspaceId":"w","runId":"r"}),"w").unwrap();assert_eq!(binding.run_id,"r");assert_eq!(specs[0]["name"],"rwb_business_skill_list");assert_eq!(specs[0]["type"],"function");
        assert!(registry(&callback,&json!({"workspaceId":"foreign","runId":"r"}),"w").is_err());
        assert!(registry(&callback,&json!({"workspaceId":"w","runId":"r","operation":"notes.save"}),"w").is_err());
    }
    #[test] fn reading_message_registry_exposes_only_core_navigation_contract() {
        let callback:BusinessToolCallback=Arc::new(|command,args|{
            assert_eq!(command,"business.tools.list");
            Ok(json!({"workspaceId":args["workspaceId"],"runId":args["runId"],"tools":[{
                "id":"business.reading.message","description":"Saved message navigation only",
                "inputSchema":{"type":"object","required":["sessionId","messageId"],"additionalProperties":false}}]}))
        });
        let (binding,specs)=registry(&callback,&json!({"workspaceId":"w","runId":"r"}),"w").unwrap();
        assert_eq!(binding.tools.len(),1);
        assert_eq!(binding.tools["rwb_business_reading_message"],"business.reading.message");
        assert_eq!(specs[0]["name"],"rwb_business_reading_message");
        assert_eq!(specs[0]["inputSchema"]["required"],json!(["sessionId","messageId"]));
        assert!(specs[0].get("permissions").is_none());
        assert!(binding.thread_id.is_empty());
    }
}
