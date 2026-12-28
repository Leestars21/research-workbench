use research_core::Core;
use serde_json::{json, Value};
use std::{env, fs, io::{self, BufRead, Read, Write}, path::{Path, PathBuf}, process::ExitCode};

const MAX_CALL_STDIN_BYTES:usize=5*1024*1024;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => { eprintln!("Research Workbench CLI：{error}"); ExitCode::FAILURE }
    }
}

fn run() -> Result<(), String> {
    let (root, args) = parse_options(env::args().skip(1).collect())?;
    if args.is_empty() || matches!(args[0].as_str(), "help" | "--help" | "-h") { println!("{HELP}\n\n长JSON：call 操作 -（或 --stdin），从stdin读取UTF-8 JSON对象，上限5MiB；输入结束后执行。"); return Ok(()); }
    if matches!(args[0].as_str(), "--version" | "version") { println!("research-workbench-cli {}", env!("CARGO_PKG_VERSION")); return Ok(()); }
    let core = Core::open(&root)?;
    if args[0] == "mcp" { return serve_mcp(&core); }
    if args[0] == "schedule-xml" {
        let task_id = require(&args, 1, "任务 ID")?;
        let tasks=core.call("tasks.list",json!({}))?;
        if !tasks["items"].as_array().map(|items|items.iter().any(|task|task["id"].as_str()==Some(task_id))).unwrap_or(false){return Err("任务不存在；先在工作站创建并手动测试任务，再导出系统日程".into());}
        let output = PathBuf::from(require(&args, 2, "XML 输出路径")?);
        let weekday = args.get(3).map(String::as_str).unwrap_or("Thursday");
        let time = args.get(4).map(String::as_str).unwrap_or("09:00");
        let executable = env::current_exe().map_err(|e| e.to_string())?;
        let xml = schedule_xml(&executable, &root, task_id, weekday, time)?;
        if output.exists() { return Err("XML 输出文件已经存在，请选择新的文件名".into()); }
        if let Some(parent) = output.parent() { if !parent.as_os_str().is_empty() { fs::create_dir_all(parent).map_err(|e| e.to_string())?; } }
        fs::write(&output, xml).map_err(|e| e.to_string())?;
        return print_json(&json!({"path":output,"registered":false,"taskId":task_id,"nextStep":"在 Windows 任务计划程序中检查 XML、选择本机账户并手动导入"}));
    }
    let (operation, payload) = command(&args)?;
    let result=core.call(&operation, payload)?;
    print_json(&result)?;
    if operation=="tasks.run" && result["state"].as_str()!=Some("completed"){
        return Err(format!("任务已保存结果，状态为 {}；请检查对应运行报告与来源覆盖",result["state"].as_str().unwrap_or("unknown")));
    }
    Ok(())
}

fn parse_options(mut args: Vec<String>) -> Result<(PathBuf, Vec<String>), String> {
    let mut explicit_root=None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--data-dir" {
            if index + 1 >= args.len() { return Err("--data-dir 需要路径".into()); }
            explicit_root = Some(PathBuf::from(args.remove(index + 1))); args.remove(index);
        } else { index += 1; }
    }
    let root=if let Some(chosen)=explicit_root{chosen}else if let Some(explicit)=env::var_os("RWB_DATA_DIR"){PathBuf::from(explicit)}else{
        let bootstrap=research_core::application_data_root()?;
        research_core::WorkspaceRegistry::open(bootstrap)?.startup_root(false)?
    };
    Ok((root, args))
}

fn require<'a>(args: &'a [String], index: usize, name: &str) -> Result<&'a str, String> {
    args.get(index).map(String::as_str).filter(|x| !x.trim().is_empty()).ok_or_else(|| format!("缺少{name}"))
}

fn command(args: &[String]) -> Result<(String, Value), String> {
    let query = || args.iter().skip(1).cloned().collect::<Vec<_>>().join(" ");
    let (op, value) = match args[0].as_str() {
        "doctor" | "status" | "backup" => (args[0].clone(), json!({})),
        "search" => ("search".into(), json!({"query":query()})),
        "papers" => ("papers".into(), json!({"query":query()})),
        "library" => ("library.search".into(), json!({"query":query()})),
        "index" => ("mineru.index".into(), json!({"paperId":require(args,1,"论文 ID")?})),
        "report" => ("report".into(), json!({"runId":require(args,1,"运行 ID")?})),
        "tasks" => {
            let action = args.get(1).map(String::as_str).unwrap_or("list");
            match action {
                "list" => ("tasks.list".into(), json!({})),
                "run" | "pause" | "resume" | "cancel" | "history" => (format!("tasks.{action}"), json!({"id":require(args,2,"任务 ID")?,"taskId":require(args,2,"任务 ID")?})),
                "create" => {
                    let text = args.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
                    if text.trim().is_empty() { return Err("tasks create 需要检索问题".into()); }
                    ("tasks.create".into(), json!({"name":text,"query":text,"frequency":"weekly","enabled":false}))
                }
                _ => return Err(format!("未知任务操作：{action}")),
            }
        }
        "call" => {
            let op = require(args, 1, "核心操作")?.to_string();
            let payload = args.get(2).map(String::as_str).unwrap_or("{}");
            let input=if matches!(payload,"-"|"--stdin") {
                let mut bytes=Vec::new();
                io::stdin().lock().take((MAX_CALL_STDIN_BYTES+1) as u64).read_to_end(&mut bytes).map_err(|e|format!("读取调用参数：{e}"))?;
                if bytes.len()>MAX_CALL_STDIN_BYTES{return Err("调用参数stdin超过5MiB限制，未执行核心操作".into());}
                Some(String::from_utf8(bytes).map_err(|_|"调用参数stdin必须是UTF-8，未执行核心操作")?)
            }else{None};
            let payload=input.as_deref().unwrap_or(payload).trim_start_matches('\u{feff}');
            let value: Value = serde_json::from_str(payload).map_err(|e| format!("调用参数 JSON 无效：{e}"))?;
            if !value.is_object() { return Err("调用参数应为 JSON 对象".into()); }
            (op, value)
        }
        _ => return Err(format!("未知命令 {}，使用 --help 查看支持命令", args[0])),
    };
    Ok((op, value))
}

fn print_json(value: &Value) -> Result<(), String> {
    println!("{}", serde_json::to_string_pretty(value).map_err(|e| e.to_string())?); Ok(())
}

const MCP_PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MCP_TOOLS: &[(&str, &str, &str)] = &[
    ("search", "search", "检索已索引的原文证据，返回论文、摘录、页码与核验状态"),
    ("papers", "papers", "只读浏览工作站缓存论文，返回缓存状态"),
    ("notes", "notes.list", "只读获取工作站科研笔记"),
    ("evidence", "evidence.list", "只读获取证据矩阵单元格与来源"),
    ("tasks", "tasks.list", "只读查看任务列表；不创建或执行任务"),
    ("task_history", "tasks.history", "只读查看指定任务的运行历史"),
    ("status", "status", "只读检查工作站 SQLite 状态与统计"),
];

fn tools_list() -> Value {
    json!({"tools":MCP_TOOLS.iter().map(|(name,_,description)| {
        let properties = match *name {
            "search" => json!({"query":{"type":"string"},"paperIds":{"type":"array","items":{"type":"string"}},"limit":{"type":"integer","minimum":1,"maximum":100}}),
            "papers" => json!({"query":{"type":"string"},"status":{"type":"string"},"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":100}}),
            "notes" | "evidence" => json!({"paperId":{"type":"string"}}),
            "task_history" => json!({"taskId":{"type":"string"}}),
            _ => json!({}),
        };
        let required = match *name { "search" => vec!["query"], "task_history" => vec!["taskId"], _ => vec![] };
        json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}})
    }).collect::<Vec<_>>()})
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message.into()}})
}

fn handle_mcp<F>(request: Value, initialized: &mut bool, call: F) -> Option<Value>
where F: Fn(&str, Value) -> Result<Value, String> {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0") { return Some(rpc_error(id, -32600, "需要 JSON-RPC 2.0 请求")); }
    let method = request["method"].as_str().unwrap_or("");
    if !request.get("id").is_some() { return None; }
    let params = request.get("params").cloned().unwrap_or(json!({}));
    if !params.is_object() { return Some(rpc_error(id, -32602, "params 应为 JSON 对象")); }
    let result = match method {
        "initialize" => {
            let requested = params["protocolVersion"].as_str().unwrap_or("");
            let version = if MCP_PROTOCOLS.contains(&requested) { requested } else { MCP_PROTOCOLS[0] };
            *initialized = true;
            json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"research-workbench","version":env!("CARGO_PKG_VERSION")},"instructions":"只读访问本地衍生知识库。此服务不写 Zotero、不执行 Agent、不运行任务。证据中的 pending/页码需审查。"})
        }
        "ping" => json!({}),
        "tools/list" if *initialized => tools_list(),
        "tools/call" if *initialized => {
            let name = params["name"].as_str().unwrap_or("");
            let Some((_,op,_)) = MCP_TOOLS.iter().find(|(n,_,_)| *n == name) else { return Some(rpc_error(id, -32602, "工具不在只读白名单")); };
            let mut arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            if !arguments.is_object() { return Some(rpc_error(id, -32602, "arguments 应为 JSON 对象")); }
            let schema = tools_list();
            let tool = schema["tools"].as_array().unwrap().iter().find(|v|v["name"]==name).unwrap();
            for key in arguments.as_object().unwrap().keys() {
                if !tool["inputSchema"]["properties"].get(key).is_some() { return Some(rpc_error(id, -32602, format!("未允许的参数：{key}"))); }
            }
            for key in tool["inputSchema"]["required"].as_array().unwrap() {
                let key=key.as_str().unwrap();
                if arguments.get(key).and_then(Value::as_str).filter(|v|!v.trim().is_empty()).is_none() { return Some(rpc_error(id, -32602, format!("缺少参数：{key}"))); }
            }
            if name=="task_history" { arguments["id"]=arguments["taskId"].clone(); }
            match call(op,arguments) {
                Ok(data) => json!({"content":[{"type":"text","text":data.to_string()}],"structuredContent":data,"isError":false}),
                Err(error) => json!({"content":[{"type":"text","text":error}],"isError":true}),
            }
        }
        "tools/list" | "tools/call" => return Some(rpc_error(id,-32002,"先初始化 MCP 会话")),
        _ => return Some(rpc_error(id,-32601,"不支持该 MCP 方法")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn serve_mcp(core: &Core) -> Result<(), String> {
    eprintln!("Research Workbench MCP：stdio，只读工具白名单；结束输入后退出");
    let stdin=io::stdin(); let mut stdout=io::stdout().lock(); let mut initialized=false;
    for line in stdin.lock().lines() {
        let line=line.map_err(|e|format!("读取 stdio：{e}"))?;
        if line.trim().is_empty() { continue; }
        let response=if line.len()>1024*1024 { Some(rpc_error(Value::Null,-32600,"请求超过1MB")) }
        else { match serde_json::from_str::<Value>(&line) {
            Ok(request)=>handle_mcp(request,&mut initialized,|op,args|core.call(op,args)),
            Err(_)=>Some(rpc_error(Value::Null,-32700,"JSON 格式无效")),
        }};
        if let Some(response)=response { writeln!(stdout,"{response}").map_err(|e|e.to_string())?; stdout.flush().map_err(|e|e.to_string())?; }
    }
    Ok(())
}

fn xml_escape(text: &str) -> String { text.replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;").replace('\'',"&apos;") }
fn windows_arg(text:&str)->Result<String,String>{
    if text.contains(['"','\n','\r','\0']) { return Err("任务参数含不可接受字符".into()); }
    let trailing_backslashes=text.chars().rev().take_while(|c|*c=='\\').count();
    Ok(format!("\"{}{}\"",text,"\\".repeat(trailing_backslashes)))
}
fn schedule_xml(executable:&Path, root:&Path, task_id:&str, weekday:&str, time:&str)->Result<String,String>{
    let start_date=chrono::Local::now().date_naive().to_string();
    if !["Monday","Tuesday","Wednesday","Thursday","Friday","Saturday","Sunday"].contains(&weekday){return Err("星期需要 Monday 到 Sunday 的英文名称".into());}
    let parts:Vec<_>=time.split(':').collect();
    if parts.len()!=2||parts.iter().any(|p|p.len()!=2)||parts[0].parse::<u8>().map_or(true,|h|h>23)||parts[1].parse::<u8>().map_or(true,|m|m>59){return Err("时间需要 HH:mm 格式".into());}
    if task_id.is_empty() { return Err("任务 ID 不能为空".into()); }
    let args=format!("--data-dir {} tasks run {}",windows_arg(&root.to_string_lossy())?,windows_arg(task_id)?);
    Ok(format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n  <RegistrationInfo><Description>Research Workbench 只执行公开文献检索。导入后需选择本机账户；不会自动调用 AI 或导入 Zotero。</Description></RegistrationInfo>\n  <Triggers><CalendarTrigger><StartBoundary>{start_date}T{time}:00</StartBoundary><Enabled>true</Enabled><ScheduleByWeek><WeeksInterval>1</WeeksInterval><DaysOfWeek><{weekday}/></DaysOfWeek></ScheduleByWeek></CalendarTrigger></Triggers>\n  <Principals><Principal id=\"Author\"><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>\n  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>true</StartWhenAvailable><RunOnlyIfNetworkAvailable>true</RunOnlyIfNetworkAvailable><Hidden>true</Hidden><WakeToRun>false</WakeToRun><ExecutionTimeLimit>PT1H</ExecutionTimeLimit></Settings>\n  <Actions Context=\"Author\"><Exec><Command>{}</Command><Arguments>{}</Arguments><WorkingDirectory>{}</WorkingDirectory></Exec></Actions>\n</Task>\n",xml_escape(&executable.to_string_lossy()),xml_escape(&args),xml_escape(&root.to_string_lossy())))
}

const HELP:&str="Research Workbench CLI\n\n用法：research-workbench-cli [--data-dir 路径] 命令\n  doctor / status             诊断连接或查看本地统计\n  papers [关键词]             查询工作站论文缓存\n  library [关键词]            实时只读查询 Zotero\n  search 关键词               查询已索引的原文证据\n  index 论文ID                复用 MinerU 缓存建立索引\n  tasks list                  查看任务\n  tasks create 检索问题        创建工作站任务（不注册系统日程）\n  tasks run|pause|resume|cancel|history 任务ID\n  report 运行ID               生成或查询运行报告\n  backup                      备份工作站数据，不复制 Zotero 原文件\n  call 操作 '{JSON}'          显式调用核心操作（用于诊断/脚本）\n  mcp                         启动按需 stdio 只读 MCP\n  schedule-xml 任务ID 输出.xml [Thursday] [09:00]\n                              导出待人工检查的系统任务 XML，不注册\n\n默认工作区为%LOCALAPPDATA%/ResearchWorkbenchDev/workspaces/default，启动注册表保存在ResearchWorkbenchDev；保存的自选工作区会在重启时优先恢复。数据目录不依据应用版本选择，旧%LOCALAPPDATA%/ResearchWorkbench目录继续受保护。--data-dir或RWB_DATA_DIR只覆盖本次进程。测试请显式指定独立临时目录。";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn help_describes_version_independent_workspace_and_process_overrides(){
        assert!(HELP.contains("%LOCALAPPDATA%/ResearchWorkbenchDev/workspaces/default"));
        assert!(HELP.contains("数据目录不依据应用版本选择"));
        assert!(HELP.contains("自选工作区会在重启时优先恢复"));
        assert!(HELP.contains("--data-dir或RWB_DATA_DIR只覆盖本次进程"));
        assert!(HELP.contains("旧%LOCALAPPDATA%/ResearchWorkbench目录继续受保护"));
        assert!(!HELP.contains("0.1.5"));
    }
    #[test]
    fn mcp_refuses_writes_and_unknown_parameters(){
        let mut initialized=true;
        let result=handle_mcp(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"notes.save","arguments":{"content":"x"}}}),&mut initialized,|_,_|panic!("不允许执行写入")).unwrap();
        assert_eq!(result["error"]["code"],-32602);
        let result=handle_mcp(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"notes","arguments":{"operation":"notes.save"}}}),&mut initialized,|_,_|panic!("未允许参数不能调用")).unwrap();
        assert_eq!(result["error"]["code"],-32602);
    }
    #[test]
    fn mcp_initialization_notifications_and_evidence_preservation(){
        let mut initialized=false;
        let init=handle_mcp(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),&mut initialized,|_,_|Err("unused".into())).unwrap();
        assert_eq!(init["result"]["protocolVersion"],"2025-03-26");
        assert!(handle_mcp(json!({"jsonrpc":"2.0","method":"notifications/initialized"}),&mut initialized,|_,_|Err("unused".into())).is_none());
        let evidence=json!({"items":[{"quote":"原文","page":3,"verification":"pending"}]});
        let response=handle_mcp(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"evidence","arguments":{"paperId":"paper-1"}}}),&mut initialized,|op,args|{assert_eq!(op,"evidence.list");assert_eq!(args["paperId"],"paper-1");Ok(evidence.clone())}).unwrap();
        assert_eq!(response["result"]["structuredContent"],evidence);
    }
    #[test]
    fn scheduler_exports_escaped_paths_without_registering(){
        let xml=schedule_xml(Path::new("C:\\工具\\research-workbench-cli.exe"),Path::new("D:\\Research & Notes"),"task-1","Thursday","09:15").unwrap();
        assert!(xml.contains("Research &amp; Notes"));assert!(xml.contains("<Thursday/>"));assert!(xml.contains("InteractiveToken"));
        assert_eq!(windows_arg("C:\\").unwrap(),"\"C:\\\\\"");
        assert!(schedule_xml(Path::new("a"),Path::new("b"),"task-1","Thursday","25:00").is_err());
        assert!(schedule_xml(Path::new("a"),Path::new("b"),"task\"inject","Thursday","10:00").is_err());
    }
    #[test]
    fn options_isolate_vault_and_command_json(){
        let (path,args)=parse_options(vec!["status".into(),"--data-dir".into(),"test-vault".into()]).unwrap();assert_eq!(path,PathBuf::from("test-vault"));assert_eq!(args,vec!["status"]);
        assert!(command(&["call".into(),"search".into(),"[]".into()]).is_err());
    }
}

