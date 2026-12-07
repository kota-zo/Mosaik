//! Start at login (off until the user turns it on in Settings): the system starts Mosaik with
//! `--minimized`, in the tray without its window, so messages and notifications come at once.
//! The page reaches it through these two commands only, not through the plugin's own.

use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;

/// The argument the login entry starts Mosaik with.
pub const MINIMIZED: &str = "--minimized";

/// Whether this launch was the system's, at login.
pub fn minimized() -> bool {
    std::env::args().skip(1).any(|a| a == MINIMIZED)
}

pub fn plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri_plugin_autostart::Builder::new().arg(MINIMIZED).app_name("Mosaik").build()
}

#[tauri::command]
pub fn autostart_get(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn autostart_set(app: AppHandle, on: bool) -> Result<bool, String> {
    let a = app.autolaunch();
    if on { a.enable() } else { a.disable() }.map_err(|e| {
        log::warn!("start at login: {e}");
        "Start at login could not be changed.".to_string()
    })?;
    a.is_enabled().map_err(|e| e.to_string())
}
