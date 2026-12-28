use crate::{checked_working_directory,AgentRuntime,Reply};
use serde_json::{json,Value};
use std::{collections::HashMap,sync::{Arc,Condvar,Mutex,atomic::{AtomicU64,Ordering}}};

#[derive(Default)]
pub struct AgentConnectionService {workspaces:Mutex<HashMap<String,ConnectionEntry>>,generation:AtomicU64}

#[derive(Default)]
struct ConnectionEntry {
    installed_key:Option<String>,
    suppressed_key:Option<String>,
    pending:Option<(String,Arc<ConnectionFlight>)>,
}
#[derive(Default)]
struct ConnectionFlight {result:Mutex<Option<Reply>>,completed:Condvar}

impl AgentConnectionService {
    fn next_ticket(&self,runtime:&AgentRuntime)->u64 {
        let ticket=self.generation.fetch_add(1,Ordering::SeqCst)+1;
        runtime.connection_request.store(ticket,Ordering::SeqCst);ticket
    }

    pub(crate) fn connect(&self,runtime:&AgentRuntime,op:&str,args:&Value)->Reply {
        let trigger=args["trigger"].as_str().unwrap_or(if op=="agent.connect"{"explicit"}else{"view"});
        if !matches!(trigger,"startup"|"view"|"focus"|"settings"|"explicit") {return Err("自动连接触发来源无效。".into());}
        if args["force"]==true&&trigger!="explicit" {return Err("强制重连只能由明确的连接操作发起。".into());}
        let automatic=op=="agent.ensure";
        let key=match connection_key(runtime,args) {
            Ok(key)=>key,
            Err(error) if automatic=>return Ok(outcome(runtime.snapshot(),"failed",&error,trigger)),
            Err(error)=>return Err(error),
        };
        let (flight,ticket,owner)={
            let mut workspaces=self.workspaces.lock().map_err(|_|"Agent 连接协调锁不可用")?;
            let entry=workspaces.entry(runtime.workspace_id.clone()).or_default();
            let explicit=op=="agent.connect"||args["force"]==true;
            if !explicit&&entry.suppressed_key.as_ref()==Some(&key) {
                return Ok(outcome(runtime.snapshot(),"suppressed","连接已手动断开；点击连接后可恢复。",trigger));
            }
            if explicit||entry.suppressed_key.as_ref().is_some_and(|saved|saved!=&key) {entry.suppressed_key=None;}
            if let Some((pending_key,pending))=&entry.pending {
                if pending_key==&key {(pending.clone(),0,false)} else {
                    let flight=Arc::new(ConnectionFlight::default());
                    let ticket=self.next_ticket(runtime);
                    entry.pending=Some((key.clone(),flight.clone()));(flight,ticket,true)
                }
            } else {
                let state=runtime.snapshot();
                if automatic&&state["connected"]==true&&entry.installed_key.as_ref()==Some(&key) {
                    return Ok(outcome(state,"connected","",trigger));
                }
                if !state["turnId"].is_null()||state["pendingApprovals"].as_u64().unwrap_or(0)>0 {
                    return if automatic {Ok(outcome(state,"busy","当前任务仍在运行，连接将在任务结束后检查。",trigger))}
                        else {Err("Agent 正在回答，请先完成或停止任务再切换连接。".into())};
                }
                let flight=Arc::new(ConnectionFlight::default());
                let ticket=self.next_ticket(runtime);
                entry.pending=Some((key.clone(),flight.clone()));(flight,ticket,true)
            }
        };
        if owner {
            let result=runtime.perform_connect(args,ticket);
            let mut workspaces=self.workspaces.lock().map_err(|_|"Agent 连接协调锁不可用")?;
            let entry=workspaces.entry(runtime.workspace_id.clone()).or_default();
            let current=entry.pending.as_ref().is_some_and(|(_,pending)|Arc::ptr_eq(pending,&flight));
            let result=if runtime.connection_request.load(Ordering::SeqCst)!=ticket {
                Err("连接请求已被新的配置或断开操作替代，候选连接已取消。".into())
            } else {result};
            if current {
                entry.pending=None;
                if result.as_ref().is_ok_and(|state|state["connected"]==true) {entry.installed_key=Some(key);}
            }
            *flight.result.lock().map_err(|_|"Agent 连接结果锁不可用")?=Some(result);
            flight.completed.notify_all();
        }
        let mut result=flight.result.lock().map_err(|_|"Agent 连接结果锁不可用")?;
        while result.is_none() {result=flight.completed.wait(result).map_err(|_|"Agent 连接结果等待失败")?;}
        match result.as_ref().unwrap().clone() {
            Ok(state)=>Ok(if automatic {outcome(state,"connected","",trigger)}else{state}),
            Err(error) if automatic=>Ok(outcome(runtime.snapshot(),if error.contains("候选连接已取消"){"superseded"}else{"failed"},&error,trigger)),
            Err(error)=>Err(error),
        }
    }

    pub(crate) fn disconnect(&self,runtime:&AgentRuntime,args:&Value)->Reply {
        // Internal workspace/exit shutdown must not change the user's reconnect choice.
        let internal=matches!(args["reason"].as_str(),Some("workspace"|"exit"));
        let mut workspaces=self.workspaces.lock().map_err(|_|"Agent 连接协调锁不可用")?;
        let entry=workspaces.entry(runtime.workspace_id.clone()).or_default();
        if !internal {
            entry.suppressed_key=entry.pending.as_ref().map(|(key,_)|key.clone()).or_else(||entry.installed_key.clone());
        }
        entry.pending=None;
        runtime.disconnect_runtime(self.next_ticket(runtime))
    }
}

fn outcome(mut state:Value,status:&str,reason:&str,trigger:&str)->Value {
    state["autoConnection"]=json!({"status":status,"reason":reason,"trigger":trigger});state
}

fn connection_key(runtime:&AgentRuntime,args:&Value)->Result<String,String> {
    let cwd=checked_working_directory(args,&runtime.cwd)?;
    let kind=args["agentKind"].as_str().unwrap_or(if args["adapter"]=="claude-cli"{"claude-code"}else{"codex"});
    Ok(json!({"agentKind":kind,"adapter":args["adapter"].as_str().unwrap_or(if kind=="claude-code"{"claude-cli"}else{"app-server"}),
        "mode":args["mode"].as_str().unwrap_or(if kind=="claude-code"{"existing-cli"}else{"subscription"}),
        "command":args["command"].as_str().unwrap_or(""),"codexHome":args["codexHome"].as_str().unwrap_or(""),
        "providerMode":args["providerMode"].as_str().unwrap_or("official"),"acceptProviderCosts":args["acceptProviderCosts"]==true,
        "args":args.get("args").filter(|value|!value.is_null()).cloned().unwrap_or(json!([])),"cwd":cwd}).to_string())
}
