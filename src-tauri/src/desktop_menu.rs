//! Desktop commands of the in-app menu bar.
//!
//! Windows cannot place a native menu inside the system title bar, and a native menu under
//! it would be a second row above the application header. The menu bar is therefore drawn
//! by the application header itself (`src/features/navigation/MenuBar.tsx`), next to the
//! product name. The undecorated native window uses the header's Tauri drag region and
//! WindowControls for moving, maximizing, minimizing and the existing save-before-close
//! flow. Native resize borders and window commands are retained; no native menu is installed.
//!
//! Zoom and full screen are applied here; every command is then announced to the frontend,
//! which handles the rest in one place.
use tauri::{AppHandle, Emitter, Manager};

const GROUPS: [&str; 5] = ["file.", "edit.", "view.", "tools.", "help."];

/// True for command ids the menu bar may send: `<group>.<lowercase-name>`.
pub fn known(command: &str) -> bool {
    GROUPS.iter().any(|group| {
        command.strip_prefix(group).is_some_and(|name| {
            !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_lowercase() || c == '-')
        })
    })
}
/// Next zoom factor for a zoom command, kept within what stays readable.
pub fn next_zoom(current: f64, command: &str) -> f64 {
    match command {
        "view.zoom-in" => (current + 0.1).min(1.6),
        "view.zoom-out" => (current - 0.1).max(0.8),
        _ => 1.0,
    }
}
pub fn run(app: &AppHandle, command: &str) -> Result<(), String> {
    if !known(command) {
        return Err("未知的菜单命令".into());
    }
    let native = command == "view.fullscreen" || command.starts_with("view.zoom-");
    if native {
        if let Some(window) = app.get_webview_window("main") {
            if command == "view.fullscreen" {
                if let Ok(current) = window.is_fullscreen() {
                    let _ = window.set_fullscreen(!current);
                }
            } else {
                let zoom = app.state::<crate::Workbench>().zoom.clone();
                if let Ok(mut current) = zoom.lock() {
                    *current = next_zoom(*current, command);
                    let _ = window.set_zoom(*current);
                };
            }
        }
    }
    app.emit("desktop-command", serde_json::json!({"command":command,"handledNatively":native})).map_err(|e| e.to_string())
}
