//! The tray icon: Mosaik keeps running when its window is closed; the icon shows it again,
//! and its menu quits.

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

const TRAY_ID: &str = "main";

/// The language the window reported (`set_unread`), "" before it does: the system's then.
static LANG: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The menu's words in the UI's language (the app's five languages, English otherwise):
/// "Open Mosaik", "Quit", "unread".
fn words() -> (&'static str, &'static str, &'static str) {
    let lang = LANG.lock().map(|l| l.clone()).unwrap_or_default();
    let lang = if lang.is_empty() { crate::engine::locale() } else { lang };
    match lang.get(..2).unwrap_or("").to_ascii_lowercase().as_str() {
        "fr" => ("Ouvrir Mosaik", "Quitter", "non lus"),
        "de" => ("Mosaik öffnen", "Beenden", "ungelesen"),
        "es" => ("Abrir Mosaik", "Salir", "sin leer"),
        "it" => ("Apri Mosaik", "Esci", "da leggere"),
        "pt" => ("Abrir o Mosaik", "Sair", "não lidas"),
        _ => ("Open Mosaik", "Quit", "unread"),
    }
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let (open_word, quit_word, _) = words();
    let open = MenuItem::with_id(app, "open", open_word, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", quit_word, true, None::<&str>)?;
    Menu::with_items(app, &[&open, &quit])
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let menu = menu(app)?;
    let mut b = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Mosaik")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" => show_main(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.build(app)?;
    Ok(())
}

/// The unread count, in the tray's tooltip and the window's badge (where the desktop shows one).
/// `lang`: the UI's language (navigator.language), for the menu's words.
#[tauri::command]
pub fn set_unread(app: AppHandle, count: u32, lang: Option<String>) {
    let lang: String = lang.unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(16).collect();
    let changed = !lang.is_empty() && LANG.lock().map(|mut l| if *l != lang { *l = lang; true } else { false }).unwrap_or(false);
    if let Some(t) = app.tray_by_id(TRAY_ID) {
        if changed {
            if let Ok(m) = menu(&app) {
                let _ = t.set_menu(Some(m));
            }
        }
        let tip = if count == 0 { "Mosaik".to_string() } else { format!("Mosaik — {count} {}", words().2) };
        let _ = t.set_tooltip(Some(tip));
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_badge_count(if count == 0 { None } else { Some(count as i64) });
    }
}
