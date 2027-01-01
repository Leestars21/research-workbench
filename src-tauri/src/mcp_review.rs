//! The menu may display a native question, never supply a decision or a client identity.
use crate::Workbench;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogResult};
use research_core::McpGate;

const ALLOW: &str = "仅允许本次";
fn explicit_choice(value: MessageDialogResult) -> bool {
    matches!(value,MessageDialogResult::Custom(label) if label == ALLOW)
}

static SHOWING: AtomicBool = AtomicBool::new(false);

fn local_main(label: &str, origin: &str, path: &str, focused: bool) -> bool {
    label == "main" && focused && matches!(origin, "http://tauri.localhost" | "https://tauri.localhost")
        && matches!(path, "/" | "/index.html")
}

fn current(window: &WebviewWindow, app: &AppHandle) -> Result<std::sync::Arc<research_core::Core>, String> {
    let url = window.url().map_err(|_| "无法确认主窗口来源")?;
    if !local_main(window.label(), &url.origin().ascii_serialization(), url.path(),
                   window.is_focused().unwrap_or(false)) || url.query().is_some() || url.fragment().is_some()
        || !url.username().is_empty() || url.password().is_some() {
        return Err("请在本地主窗口查看访问状态。".into());
    }
    let state = app.state::<Workbench>();
    if state.exiting.load(Ordering::SeqCst) || state.restoring.load(Ordering::SeqCst) {
        return Err("当前无法查看访问状态。".into());
    }
    let core = state.session.try_lock().map_err(|_| "工作区忙，请稍后重试。")?.core.clone();
    Ok(core)
}

pub(super) fn revoke(window: &WebviewWindow, app: &AppHandle) -> Result<(), String> {
    // Revocation must still work if the database or workspace transition is busy.
    app.state::<McpGate>().revoke();
    app.dialog().message("本次访问和待确认的请求均已撤销。").title("外部 MCP 访问").parent(window).show(|_| {});
    Ok(())
}

pub(super) fn show(window: &WebviewWindow, app: &AppHandle) -> Result<(), String> {
    let core = current(window,app)?;
    if SHOWING.swap(true, Ordering::SeqCst) { return Ok(()); }
    if let Some(question) = app.state::<McpGate>().take_review(&core) {
        let handle = app.clone();
        let original = window.clone();
        app.dialog().message(question.message().to_owned()).title("确认一次只读访问").parent(window)
            .buttons(MessageDialogButtons::YesNoCancelCustom("拒绝".into(),ALLOW.into(),"取消".into()))
            .show_with_result(move |decision| {
                SHOWING.store(false, Ordering::SeqCst);
                if !explicit_choice(decision) { return; }
                // A changed main window, lost focus, switch or stale lease all fail closed.
                if let Ok(core) = current(&original,&handle) { question.allow_once(&core); }
            });
    } else {
        app.dialog().message(core.mcp_access_notice()).title("外部 MCP 访问").parent(window)
            .show(|_| { SHOWING.store(false, Ordering::SeqCst); });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mcp_native_dismissal_default_buttons_and_wrong_label_never_allow() {
        for result in [MessageDialogResult::Ok,MessageDialogResult::Yes,MessageDialogResult::No,
            MessageDialogResult::Cancel,MessageDialogResult::Custom("拒绝".into())] {
            assert!(!explicit_choice(result));
        }
        assert!(explicit_choice(MessageDialogResult::Custom(ALLOW.into())));
    }
    #[test]
    fn only_focused_local_main_can_view_disabled_status() {
        let local = "http://tauri.localhost";
        assert!(local_main("main",local,"/",true));
        assert!(!local_main("note-reader-1",local,"/",true));
        assert!(!local_main("main","https://example.invalid","/",true));
        assert!(!local_main("main",local,"/other",true));
        assert!(!local_main("main",local,"/",false));
    }
}
