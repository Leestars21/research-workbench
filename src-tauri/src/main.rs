#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use research_core::Core;
use research_agent::{AgentRuntime,AgentConnectionService};
use serde_json::Value;
use std::{path::PathBuf, sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}}};
use tauri::{Emitter, Manager, State};
mod desktop_menu;
mod mcp_review;
mod note_scope;
mod note_window;
mod attachment_reveal;
mod journal_background;
mod note_metadata_ipc;
#[cfg(test)]
mod note_metadata_ipc_tests;

#[tauri::command]
fn note_window_self_close(window:tauri::WebviewWindow) -> Result<(),String> {
    note_window::close_current_note_window(window.label(),|| {
        window.destroy().map_err(|error|format!("笔记窗口未能关闭：{error}"))
    })
}

struct Session { core:Arc<Core>,agent:Arc<AgentRuntime>,descriptor:Value,active:Arc<AtomicUsize> }
struct Workbench<R:tauri::Runtime=tauri::Wry> { session:Arc<Mutex<Session>>,registry:Arc<Mutex<research_core::WorkspaceRegistry>>,handle:tauri::AppHandle<R>,zoom:Arc<Mutex<f64>>,note_readers:Arc<Mutex<note_scope::NoteReaders>>,exiting:Arc<AtomicBool>,restoring:Arc<AtomicBool>,webview_data_dir:PathBuf,agent_connections:Arc<AgentConnectionService> }
struct RequestLease(Arc<AtomicUsize>);
impl Drop for RequestLease {fn drop(&mut self){self.0.fetch_sub(1,Ordering::SeqCst);}}
struct RestoreLease(Arc<AtomicBool>);
impl Drop for RestoreLease {fn drop(&mut self){self.0.store(false,Ordering::SeqCst);}}
fn verify_not_restoring(restoring:&AtomicBool) -> Result<(),String> {
    if restoring.load(Ordering::SeqCst) { return Err("工作区正在恢复，暂时停止新的读取、保存与 Agent 请求。请等待恢复结束。".into()); }
    Ok(())
}
fn begin_restore(restoring:Arc<AtomicBool>,active:usize,has_note_windows:bool,agent:&Value) -> Result<RestoreLease,String> {
    if active>0 || has_note_windows || agent["turnId"].is_string() || agent["pendingApprovals"].as_u64().unwrap_or(0)>0 {
        return Err("请等待当前读取、保存与 Agent 结束，并保存关闭独立笔记窗口后再恢复。".into());
    }
    restoring.compare_exchange(false,true,Ordering::SeqCst,Ordering::SeqCst).map_err(|_|"工作区已经在恢复，请等待结束。".to_string())?;
    Ok(RestoreLease(restoring))
}
fn verify_workspace(descriptor:&Value,expected:Option<&str>) -> Result<(),String> {
    if expected.is_some_and(|id|Some(id)!=descriptor["id"].as_str()) {
        return Err("请求属于之前的工作区，已阻止写入当前工作区。请刷新当前界面后重试。".into());
    }
    Ok(())
}
fn descriptor(core:&Core) -> Value {
    research_core::workspace_descriptor(&core.paths())
}

fn verified_note_context(caller:&str,workspace_id:&str,current:&Value,data_dir:&std::path::Path) -> Result<Value,String> {
    if caller!="main" {return Err("请从主窗口打开独立笔记。".into());}
    verify_workspace(current,Some(workspace_id))?;
    Ok(serde_json::json!({"workspaceId":current["id"],"dataDirectory":data_dir}))
}

#[tauri::command]
fn note_window_context(window:tauri::WebviewWindow,workspace_id:String,state:State<'_,Workbench>) -> Result<Value,String> {
    if state.exiting.load(Ordering::SeqCst) {return Err("应用正在退出，请重新打开后读取笔记。".into());}
    let current=state.session.lock().map_err(|_|"工作区锁不可用")?;
    verify_not_restoring(&state.restoring)?;
    verified_note_context(window.label(),&workspace_id,&current.descriptor,&state.webview_data_dir)
}

#[tauri::command]
async fn note_window_open(window:tauri::WebviewWindow,workspace_id:String,label:String,url:String,width:f64,height:f64,state:State<'_,Workbench>) -> Result<(),String> {
    if window.label()!="main" {return Err("请从主窗口打开独立笔记。".into());}
    if state.exiting.load(Ordering::SeqCst) {return Err("应用正在退出，请重新打开后读取笔记。".into());}
    if !url.starts_with("index.html?") || url.len()>4096 || !width.is_finite() || !height.is_finite() {
        return Err("笔记窗口参数无效，请从笔记列表重新打开。".into());
    }
    let main_url=window.url().map_err(|_|"主窗口来源未确认")?;
    let note_url=main_url.join(&url).map_err(|_|"笔记窗口地址无效")?;
    let (lease,owns_creation)={
        let current=state.session.lock().map_err(|_|"工作区锁不可用")?;
        if state.exiting.load(Ordering::SeqCst) {return Err("应用正在退出，未打开新的笔记窗口。".into());}
        verify_not_restoring(&state.restoring)?;
        verified_note_context(window.label(),&workspace_id,&current.descriptor,&state.webview_data_dir)?;
        let owns_creation=state.note_readers.lock().map_err(|_|"笔记窗口工作区锁不可用")?
            .bind_open(&label,&note_url,&main_url,&workspace_id,bound_core(&current))?;
        current.active.fetch_add(1,Ordering::SeqCst);
        (RequestLease(current.active.clone()),owns_creation)
    };
    let _lease=lease;
    if let Some(existing)=state.handle.get_webview_window(&label) {
        if existing.url().map_err(|_|"笔记窗口来源未确认")?!=note_url {
            return Err("已有窗口与本次笔记身份不匹配，请从笔记列表重新打开。".into());
        }
        existing.unminimize().map_err(|error|error.to_string())?;
        existing.show().map_err(|error|error.to_string())?;
        return existing.set_focus().map_err(|error|error.to_string());
    }
    if !owns_creation {return Err("这条笔记的窗口正在打开，请稍候。".into());}
    // The installed WindowConfig conversion drops data_directory; apply it on the native builder.
    let created=tauri::WebviewWindowBuilder::new(&state.handle,&label,tauri::WebviewUrl::App(PathBuf::from(url)))
        .data_directory(state.webview_data_dir.clone())
        .title("笔记 · Research Workbench")
        .inner_size(width.clamp(620.0,1000.0),height.clamp(440.0,800.0))
        .min_inner_size(620.0,440.0).center().decorations(true).visible(true).build();
    if let Err(error)=created {
        if let Some(existing)=state.handle.get_webview_window(&label) {
            if existing.url().map_err(|_|"笔记窗口来源未确认")?==note_url {
                existing.show().map_err(|error|error.to_string())?;
                return existing.set_focus().map_err(|error|error.to_string());
            }
            return Err(format!("已有笔记窗口仍在初始化，当前内容已保留：{error}"));
        }
        state.note_readers.lock().map_err(|_|"笔记窗口工作区锁不可用")?.close(&label);
        return Err(format!("无法打开笔记窗口：{error}"));
    }
    Ok(())
}
fn bound_core(session:&Session) -> note_scope::BoundCore {
    note_scope::BoundCore{core:session.core.clone(),descriptor:session.descriptor.clone(),active:session.active.clone()}
}
fn new_agent<R:tauri::Runtime>(core:&Arc<Core>,handle:tauri::AppHandle<R>,connections:Arc<AgentConnectionService>) -> Arc<AgentRuntime> {
    let paths=core.paths();
    let id=research_core::workspace_id(&paths.root);
    let tool_core=core.clone();
    Arc::new(AgentRuntime::new(paths.vault_dir,Arc::new(move |mut event| {
        event["workspaceId"]=serde_json::json!(id.clone());
        let _=handle.emit("agent-event",event);
    })).with_connection_service(connections,research_core::workspace_id(&paths.root))
    .with_business_tools(Arc::new(move |op,args| {
        if !matches!(op,"business.tools.list" | "business.tools.call") {return Err("未知业务桥操作".into());}
        tool_core.call(op,args)
    })))
}
fn switch_workspace<R:tauri::Runtime>(op:&str,mut args:Value,expected:Option<String>,session:Arc<Mutex<Session>>,registry:Arc<Mutex<research_core::WorkspaceRegistry>>,handle:tauri::AppHandle<R>,note_readers:Arc<Mutex<note_scope::NoteReaders>>,exiting:Arc<AtomicBool>,shell_data_directory:PathBuf,agent_connections:Arc<AgentConnectionService>) -> Result<Value,String> {
    let mut current=session.lock().map_err(|_|"工作区切换锁不可用")?;
    if exiting.load(Ordering::SeqCst) {return Err("应用正在退出，未切换工作区。".into());}
    verify_workspace(&current.descriptor,expected.as_deref())?;
    let agent=current.agent.call("agent.state",serde_json::json!({}))?;
    if current.active.load(Ordering::SeqCst)>0 || current.core.busy()? || agent["turnId"].is_string() || agent["pendingApprovals"].as_u64().unwrap_or(0)>0 {
        return Err("工作区仍有读取、保存或任务/Agent正在执行。请等待完成或取消任务后再切换；当前数据未移动。".into());
    }
    if op=="backup.restore" {
        if note_readers.lock().map_err(|_|"笔记窗口工作区锁不可用")?.has_open_windows() {return Err("请先保存并关闭独立笔记窗口，再恢复完整工作区。".into());}
        let mut result=current.core.call(op,args)?;
        let next=descriptor(&current.core);
        current.agent.call("agent.disconnect",serde_json::json!({"reason":"workspace"}))?;
        let registered=registry.lock().map_err(|_|"工作区注册表锁不可用")?.select(next.clone());
        current.agent=new_agent(&current.core,handle.clone(),agent_connections);
        current.descriptor=next.clone();
        if let Err(error)=registered {result["registryWarning"]=serde_json::json!(format!("数据已恢复，但启动选择未能保存：{error}。请重新选择当前目录后退出。"));}
        let _=handle.emit("workspace-changed",next);
        return Ok(result);
    }
    let migration_and_guard=if op=="workspaces.migrate" {
        if note_readers.lock().map_err(|_|"笔记窗口工作区锁不可用")?.has_open_windows() { return Err("请先保存并关闭独立笔记窗口，再迁移当前工作区。".into()); }
        args["sourceWorkspaceId"]=current.descriptor["id"].clone();
        Some(current.core.prepare_workspace_migration(&args)?)
    } else { None };
    let migration=migration_and_guard.as_ref().map(|(receipt,_guard)|receipt.clone());
    let switched=(|| -> Result<Value,String> {
    let chosen=if let Some(prepared)=&migration {
        let checked=research_core::inspect_workspace(&PathBuf::from(prepared["path"].as_str().ok_or("迁移目标目录无效")?))?;
        if checked["openAllowed"]!=true { return Err("迁移副本未能打开，原目录、备份和副本已保留。".into()); }
        checked
    } else if op=="workspaces.create" {research_core::create_workspace(&args)?} else {
        let checked=research_core::inspect_workspace(&PathBuf::from(args["path"].as_str().unwrap_or("")))?;
        if checked["openAllowed"]!=true{return Err("这不是可打开的Research Workbench工作区。旧科研目录请使用只读连接；新目录请先创建。".into());}
        checked
    };
    let path=PathBuf::from(chosen["path"].as_str().ok_or("工作区路径无效")?);
    let chosen_id=chosen["id"].as_str().ok_or("工作区身份无效")?.to_string();
    let same_current_path=research_core::same_workspace_path(&current.core.paths().root,&path);
    let retained_scope=note_readers.lock().map_err(|_|"笔记窗口工作区锁不可用")?.retained(&chosen_id);
    if retained_scope.as_ref().is_some_and(|scope|!research_core::same_workspace_path(&scope.core.paths().root,&path)) {
        return Err("同一工作区正在另一个目录的笔记窗口中使用，请保存并关闭这些窗口后再打开原目录或迁移副本。".into());
    }
    let retained=if migration.is_some() {None} else if current.descriptor["id"].as_str()==Some(chosen_id.as_str()) && same_current_path {Some(bound_core(&current))}
        else {retained_scope};
    let (core,active)=if let Some(retained)=retained {(retained.core,retained.active)}
        else {(Arc::new(Core::open(&path)?.with_shell_data_directory(shell_data_directory)),Arc::new(AtomicUsize::new(0)))};
    let mut next=descriptor(&core);
    if chosen["name"].is_string(){next["name"]=chosen["name"].clone();}
    current.agent.call("agent.disconnect",serde_json::json!({"reason":"workspace"}))?;
    registry.lock().map_err(|_|"工作区注册表锁不可用")?.select(next.clone())?;
    let agent=new_agent(&core,handle.clone(),agent_connections);
    *current=Session{core,agent,descriptor:next.clone(),active};
    next["switched"]=serde_json::json!(true);
    if let Some(migration)=&migration {
        next["migration"]=migration.clone();
        if let Some(path)=migration["receiptPath"].as_str() {
            if let Err(error)=research_core::record_migration_switch(&PathBuf::from(path)) { next["migration"]["receiptWarning"]=serde_json::json!(error); }
        }
    }
    let _=handle.emit("workspace-changed",next.clone());
    Ok(next)
    })();
    if let Err(error)=&switched {
        if let Some(path)=migration.as_ref().and_then(|receipt|receipt["receiptPath"].as_str()) { let _=research_core::record_migration_failure(&PathBuf::from(path),error); }
    }
    switched
}

#[tauri::command]
async fn execute<R:tauri::Runtime>(window:tauri::WebviewWindow<R>,op: String, args: Value, workspace_id:Option<String>, state: State<'_, Workbench<R>>) -> Result<Value, String> {
    verify_not_restoring(&state.restoring)?;
    if state.exiting.load(Ordering::SeqCst) {return Err("应用正在退出，已停止新的保存请求。".into());}
    if window.label().starts_with("note-reader-") {
        let url=window.url().map_err(|_|"笔记窗口来源未确认")?;
        let main_url=state.handle.get_webview_window("main").ok_or("主窗口已经关闭")?.url().map_err(|_|"主窗口来源未确认")?;
        let (binding,lease)={
            let current=state.session.lock().map_err(|_|"工作区锁不可用")?;
            if state.exiting.load(Ordering::SeqCst) {return Err("应用正在退出，笔记已停止新的保存请求。".into());}
            verify_not_restoring(&state.restoring)?;
            let mut readers=state.note_readers.lock().map_err(|_|"笔记窗口工作区锁不可用")?;
            let binding=readers.resolve(window.label(),&url,&main_url,workspace_id.as_deref(),bound_core(&current),&op,&args)?;
            // Register the request before a simultaneous window destruction can remove its binding.
            binding.scope.active.fetch_add(1,Ordering::SeqCst);
            let lease=RequestLease(binding.scope.active.clone());
            (binding,lease)
        };
        return tauri::async_runtime::spawn_blocking(move || {let _lease=lease;binding.call(&op,args)}).await.map_err(|e|e.to_string())?;
    }
    if window.label()!="main" {return Err("此窗口没有工作区访问权限。".into());}
    if op=="workspaces.current" {return Ok(state.session.lock().map_err(|_|"工作区锁不可用")?.descriptor.clone());}
    if op=="workspaces.list" {return Ok(state.registry.lock().map_err(|_|"工作区注册表锁不可用")?.list());}
    if matches!(op.as_str(),"workspaces.create"|"workspaces.open"|"workspaces.migrate"|"backup.restore") {
        state.handle.state::<research_core::McpGate>().revoke();
        let session=state.session.clone();let registry=state.registry.clone();let handle=state.handle.clone();let note_readers=state.note_readers.clone();let exiting=state.exiting.clone();
        let shell_data_directory=state.webview_data_dir.clone();
        let agent_connections=state.agent_connections.clone();
        return tauri::async_runtime::spawn_blocking(move ||switch_workspace(&op,args,workspace_id,session,registry,handle,note_readers,exiting,shell_data_directory,agent_connections)).await.map_err(|e|e.to_string())?;
    }
    if op=="workspaces.inspect" {return tauri::async_runtime::spawn_blocking(move ||research_core::inspect_workspace(&PathBuf::from(args["path"].as_str().unwrap_or("")))).await.map_err(|e|e.to_string())?;}
    if op=="desktop.exit" {
        state.handle.state::<research_core::McpGate>().revoke();
        let current=state.session.lock().map_err(|_|"工作区锁不可用")?;
        verify_workspace(&current.descriptor,workspace_id.as_deref())?;
        let mut note_readers=state.note_readers.lock().map_err(|_|"笔记窗口工作区锁不可用")?;
        let agent=current.agent.call("agent.state",serde_json::json!({}))?;
        if current.active.load(Ordering::SeqCst)>0||note_readers.busy()||current.core.busy()?||agent["turnId"].is_string()||agent["pendingApprovals"].as_u64().unwrap_or(0)>0{return Err("仍有保存、笔记窗口或后台任务，请完成后退出".into());}
        current.agent.call("agent.disconnect",serde_json::json!({"reason":"exit"}))?;
        state.exiting.store(true,Ordering::SeqCst);
        state.handle.exit(0);
        return Ok(Value::Null);
    }
    let (core,agent,lease,restore_lease)={
        let session=state.session.lock().map_err(|_|"工作区锁不可用")?;
        if state.exiting.load(Ordering::SeqCst) {return Err("应用正在退出，已停止新的保存请求。".into());}
        if op==note_metadata_ipc::OP {
            note_metadata_ipc::verify_scope(&session.descriptor,&session.core,workspace_id.as_deref(),&args)?;
        }
        verify_workspace(&session.descriptor,workspace_id.as_deref())?;
        verify_not_restoring(&state.restoring)?;
        let restore_lease=if op=="backup.restore" {
            let agent=session.agent.call("agent.state",serde_json::json!({}))?;
            let has_note_windows=state.note_readers.lock().map_err(|_|"笔记窗口工作区锁不可用")?.has_open_windows();
            Some(begin_restore(state.restoring.clone(),session.active.load(Ordering::SeqCst),has_note_windows,&agent)?)
        } else {None};
        session.active.fetch_add(1,Ordering::SeqCst);
        (session.core.clone(),session.agent.clone(),RequestLease(session.active.clone()),restore_lease)
    };
    let application_data_dir=state.webview_data_dir.parent().map(|path|path.to_path_buf());
    let journal_handle=state.handle.clone();
    let csl_job = match op.as_str() {
        "localLibrary.csl.render" | "localLibrary.csl.cancel" => {
            let workspace = workspace_id.as_deref().filter(|id| !id.is_empty()).ok_or("CSL_WORKSPACE_REQUIRED")?;
            let id = args["requestId"].as_str().ok_or("CSL_INPUT")?;
            if op == "localLibrary.csl.cancel" {
                return research_core::csl_host::cancel(workspace, id).map(Value::Bool);
            }
            Some(research_core::csl_host::Job::register(workspace, id)?)
        }
        "localLibrary.csl.saveNew" if workspace_id.as_deref().unwrap_or("").is_empty() => {
            return Err("CSL_WORKSPACE_REQUIRED".into());
        }
        _ => None,
    };
    tauri::async_runtime::spawn_blocking(move || {
        let _lease=lease;
        let _restore_lease=restore_lease;
        if let Some(job) = csl_job {
            let root = std::env::var_os("CSL_TEXLIVE_ROOT").filter(|s| !s.is_empty())
                .map(PathBuf::from).ok_or("CSL_INSTALLATION_REQUIRED")?;
            #[cfg(debug_assertions)]
            let worker = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime/render.lua");
            #[cfg(not(debug_assertions))]
            let worker = journal_handle.path().resource_dir().map_err(|_| "CSL_MISSING_RESOURCE")?.join("runtime/render.lua");
            return research_core::csl_host::render(&root, &worker, &job, &args["request"]);
        }
        if op == "localLibrary.csl.saveNew" {
            use tauri_plugin_dialog::DialogExt;
            let name = research_core::csl_host::file_name(&args)?;
            let chosen = journal_handle.dialog().file()
                .set_title(format!("选择目录以新建 {name}（不覆盖同名文件）")).blocking_pick_folder();
            let Some(chosen) = chosen else { return Ok(Value::Bool(false)); };
            let directory = chosen.into_path().map_err(|_| "CSL_UNSAFE_PATH")?;
            return research_core::csl_host::save_new(&directory, &args);
        }
        if op==note_metadata_ipc::OP {
            return Ok(note_metadata_ipc::bounded_status(core.call(&op,args)));
        }
        if op == "attachments.reveal" {
            let paper_id = args["paperId"].as_str().filter(|value| !value.is_empty()).ok_or("请先选择文献。")?;
            let key = args["attachmentKey"].as_str().unwrap_or("");
            let listing = core.call("library.attachments",serde_json::json!({"paperId":paper_id}))?;
            let path = attachment_reveal::local_attachment_path(&listing,key)?;
            tauri_plugin_opener::reveal_item_in_dir(&path).map_err(|error|format!("无法在文件夹中显示附件：{error}"))?;
            return Ok(serde_json::json!({"revealed":true,"attachmentKey":key}));
        }
        if op=="directories.open" {
            let path=args["path"].as_str().filter(|path|!path.trim().is_empty()).ok_or("请选择要打开的目录。")?;
            let checked=core.call("directories.check",serde_json::json!({"path":path,"writable":false}))?;
            if checked["exists"]!=true||checked["readable"]!=true {return Err("目录不存在或无法读取，请先检查目录。".into());}
            tauri_plugin_opener::open_path(path,None::<&str>).map_err(|error|format!("无法打开目录：{error}"))?;
            return Ok(serde_json::json!({"opened":true,"path":path}));
        }
        if op=="directories.list" {
            let mut result=core.call(&op,args)?;
            result["applicationDataDir"]=serde_json::json!(application_data_dir);
            return Ok(result);
        }
        if op == "user.defaults" {
            let config:Value=serde_json::from_str(include_str!("../../configs/agent_connection.example.json")).map_err(|e|e.to_string())?;
            return Ok(config["default"].clone());
        }
        if op == "agent.send" {
            let pending = core.call("model.runs.pending.list", serde_json::json!({"workspaceId":descriptor(&core)["id"]}))?;
            let items = pending["items"].as_array().ok_or("模型结果保存队列尚未确认，请先恢复保存。")?;
            if !items.is_empty() { return Err("请先保存待处理的模型结果，再开始新的问题。".into()); }
        }
        if op=="native.agent.send" {
            core.native_agent_send(&args,&|event| { let _=journal_handle.emit("native-agent-event",event); })
        }
        else if op.starts_with("agent.") { agent.call(&op, args) }
        else {
            let result=core.call(&op, args.clone())?;
            if matches!(op.as_str(),"zotero.sync"|"paper.detail") {
                journal_background::schedule(core.clone(),journal_handle,_lease.0.clone(),descriptor(&core)["id"].as_str().unwrap_or("").to_string(),&op,&args,&result);
            }
            Ok(result)
        }
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn export_file(window:tauri::WebviewWindow,path: String, content: Vec<u8>, workspace_id:Option<String>, state: State<'_, Workbench>) -> Result<(), String> {
    if window.label()!="main" {return Err("请从主窗口导出资料。".into());}
    let ext = std::path::Path::new(&path).extension().and_then(|e|e.to_str()).unwrap_or("").to_lowercase();
    if !["md","json","csv","xlsx","pptx","bib","txt"].contains(&ext.as_str()) { return Err("不支持此导出文件类型".into()); }
    if content.len() > 50 * 1024 * 1024 { return Err("导出超过50MB".into()); }
    let lease={let current=state.session.lock().map_err(|_|"工作区锁不可用")?;if state.exiting.load(Ordering::SeqCst){return Err("应用正在退出，未启动新的导出。".into());}verify_not_restoring(&state.restoring)?;verify_workspace(&current.descriptor,workspace_id.as_deref())?;current.active.fetch_add(1,Ordering::SeqCst);RequestLease(current.active.clone())};
    // Export is reachable only from the trusted bundled UI after the save dialog.
    tauri::async_runtime::spawn_blocking(move || {let _lease=lease;std::fs::write(path, content).map_err(|e|e.to_string())}).await.map_err(|e|e.to_string())?
}

/// A command chosen in the in-app menu bar. Zoom and full screen are applied natively; the
/// frontend is told about every command and handles the rest.
#[tauri::command]
fn desktop_command(window:tauri::WebviewWindow,command: String, app: tauri::AppHandle) -> Result<(), String> {
    if window.label()!="main" {return Err("请从主窗口执行应用菜单操作。".into());}
    if command == "tools.mcp-access" {
        return mcp_review::show(&window, &app);
    }
    if command == "tools.mcp-revoke" {
        return mcp_review::revoke(&window, &app);
    }
    desktop_menu::run(&app, &command)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            app.manage(research_core::McpGate::default());
            let override_root=std::env::var_os("RWB_DATA_DIR").map(PathBuf::from);
            let bootstrap=match override_root.clone() {Some(path)=>path,None=>research_core::application_data_root().map_err(std::io::Error::other)?};
            let mut registry=research_core::WorkspaceRegistry::open(bootstrap.clone()).map_err(std::io::Error::other)?;
            let root=registry.startup_root(override_root.is_some()).map_err(std::io::Error::other)?;
            let core=Arc::new(Core::open(&root).map_err(std::io::Error::other)?.with_shell_data_directory(bootstrap.join("webview")));
            let handle = app.handle().clone();
            let current=descriptor(&core);
            registry.select(current.clone()).map_err(std::io::Error::other)?;
            let agent_connections=Arc::new(AgentConnectionService::default());
            let agent=new_agent(&core,handle.clone(),agent_connections.clone());
            app.manage(Workbench{session:Arc::new(Mutex::new(Session{core,agent,descriptor:current,active:Arc::new(AtomicUsize::new(0))})),registry:Arc::new(Mutex::new(registry)),handle,zoom:Arc::new(Mutex::new(1.0)),note_readers:Arc::new(Mutex::new(note_scope::NoteReaders::default())),exiting:Arc::new(AtomicBool::new(false)),restoring:Arc::new(AtomicBool::new(false)),webview_data_dir:bootstrap.join("webview"),agent_connections});
            let config = app.config().app.windows[0].clone();
            tauri::WebviewWindowBuilder::from_config(app, &config)?
                .decorations(false)
                .data_directory(bootstrap.join("webview"))
                .build()?;
            Ok(())
        })
        .on_window_event(|window,event| {
            if window.label().starts_with("note-reader-") && matches!(event,tauri::WindowEvent::Destroyed) {
                let state=window.state::<Workbench>();
                if let Ok(mut readers)=state.note_readers.lock() {readers.close(window.label());};
            }
            if window.label()=="main" {
                if matches!(event, tauri::WindowEvent::Destroyed | tauri::WindowEvent::CloseRequested { .. }) {
                    window.state::<research_core::McpGate>().revoke();
                }
                if let tauri::WindowEvent::CloseRequested {api,..}=event {
                    api.prevent_close();
                    let _=window.emit("desktop-command",serde_json::json!({"command":"file.exit","handledNatively":false}));
                }
            }
        })
        .invoke_handler(tauri::generate_handler![execute, export_file, desktop_command, note_window_context, note_window_open, note_window_self_close])
        .run(tauri::generate_context!())
        .expect("Research Workbench 启动失败");
}

#[cfg(test)]
mod tests {
    #[test]
    fn independent_note_context_requires_main_and_retains_bootstrap_directory() {
        let current=serde_json::json!({"id":"second-workspace","path":"different-vault"});
        let bootstrap=std::path::Path::new("owned-bootstrap/webview");
        assert!(super::verified_note_context("note-reader-0123456789abcdef01234567","second-workspace",&current,bootstrap).is_err());
        assert!(super::verified_note_context("main","first-workspace",&current,bootstrap).is_err());
        let result=super::verified_note_context("main","second-workspace",&current,bootstrap).unwrap();
        assert_eq!(result["dataDirectory"],serde_json::json!(bootstrap));
        assert_ne!(result["dataDirectory"],current["path"]);
    }
    use super::*;
    #[test]
    fn delayed_old_workspace_requests_and_double_switches_are_rejected() {
        let before=serde_json::json!({"id":"workspace-before"});
        let after=serde_json::json!({"id":"workspace-after"});
        assert!(verify_workspace(&before,Some("workspace-before")).is_ok());
        assert!(verify_workspace(&after,Some("workspace-before")).unwrap_err().contains("已阻止写入"));
        assert!(verify_workspace(&after,Some("workspace-after")).is_ok());
        assert!(verify_workspace(&after,None).is_ok());
    }
    #[test]
    fn menu_commands_are_validated_and_zoom_stays_in_range() {
        for command in ["file.open-pdf","edit.find","view.zoom-in","tools.diagnostics","help.about"] {
            assert!(desktop_menu::known(command), "{command}");
        }
        for command in ["", "view.", "agent.send", "view.Zoom", "file.open pdf", "workspaces.open", "view.zoom-in;x"] {
            assert!(!desktop_menu::known(command), "{command}");
        }
        let mut zoom=1.0;
        for _ in 0..20 {zoom=desktop_menu::next_zoom(zoom,"view.zoom-in");}
        assert!((zoom-1.6).abs()<1e-9);
        for _ in 0..20 {zoom=desktop_menu::next_zoom(zoom,"view.zoom-out");}
        assert!((zoom-0.8).abs()<1e-9);
        assert_eq!(desktop_menu::next_zoom(zoom,"view.zoom-reset"),1.0);
    }
}

#[cfg(test)]
mod restore_gate_tests {
    use super::*;
    #[test]
    fn restore_gate_rejects_existing_activity_and_resets_after_failure() {
        let flag=Arc::new(AtomicBool::new(false));
        for (active,notes,agent) in [(1,false,serde_json::json!({})),(0,true,serde_json::json!({})),(0,false,serde_json::json!({"turnId":"running"})),(0,false,serde_json::json!({"pendingApprovals":1}))] {
            assert!(begin_restore(flag.clone(),active,notes,&agent).is_err());
            assert!(verify_not_restoring(&flag).is_ok());
        }
        let lease=begin_restore(flag.clone(),0,false,&serde_json::json!({})).unwrap();
        assert!(verify_not_restoring(&flag).is_err());
        assert!(begin_restore(flag.clone(),0,false,&serde_json::json!({})).is_err());
        drop(lease);
        assert!(verify_not_restoring(&flag).is_ok());
    }
}
