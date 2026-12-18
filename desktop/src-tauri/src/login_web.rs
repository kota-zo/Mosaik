//! Logins done on the network's own page (the engine's "cookies" step: Instagram, Messenger,
//! TikTok, Snapchat): a window shows the page, in a browser profile of its own; once the user
//! is in (the page reached `wait_for_url_pattern`, and every required cookie is there), the
//! cookies go back to the UI as a "login-web" event, which submits them to the engine.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

#[derive(Debug, Deserialize)]
pub struct CookieField {
    pub id: String,
    #[serde(default)]
    pub required: bool,
    /// The domain the cookie is read from ("instagram.com").
    pub domain: String,
}

/// A cookie the page starts with (the engine's `initial_cookies`): Instagram's browser
/// device of the account's last login, or the cookies of a login the engine began itself.
#[derive(Debug, Deserialize)]
pub struct InitialCookie {
    pub name: String,
    pub value: String,
    /// ".instagram.com"
    pub domain: String,
}

fn label(session: &str) -> String {
    format!("login-{}", session.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>())
}

fn profile_dir(app: &AppHandle, session: &str) -> std::path::PathBuf {
    app.path().app_data_dir().unwrap_or_default().join("login-web").join(label(session))
}

/// At start (no login window is open yet): the profiles a login left behind (the app quit or
/// crashed during it), with the network's cookies in them.
pub fn clean_profiles(app: &AppHandle) {
    if let Ok(d) = app.path().app_data_dir() {
        let _ = std::fs::remove_dir_all(d.join("login-web"));
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn login_web_open(
    app: AppHandle,
    session_id: String,
    title: String,
    url: String,
    user_agent: Option<String>,
    wait_for_url_pattern: Option<String>,
    fields: Vec<CookieField>,
    initial_cookies: Option<Vec<InitialCookie>>,
) -> Result<(), String> {
    let start = url::Url::parse(&url).map_err(|e| e.to_string())?;
    // A network's own login page, on the web: nothing local (file:, the app's own scheme).
    if start.scheme() != "https" {
        return Err("a login page must be an https address".into());
    }
    let pattern = match wait_for_url_pattern.filter(|p| !p.is_empty()) {
        Some(p) => Some(regex::Regex::new(&p).map_err(|e| e.to_string())?),
        None => None,
    };
    let label = label(&session_id);
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.set_focus();
        return Ok(());
    }
    let dir = profile_dir(&app, &session_id);
    let _ = std::fs::remove_dir_all(&dir);
    // Only cookies of the page's own site (its host or a parent domain of it, never a bare
    // top-level one), as plain values.
    let host = start.host_str().unwrap_or_default().to_string();
    let initial: Vec<InitialCookie> = initial_cookies
        .unwrap_or_default()
        .into_iter()
        .filter(|c| {
            let d = c.domain.trim_start_matches('.');
            d.contains('.') && (host == d || host.ends_with(&format!(".{d}")))
                && !c.name.is_empty()
                && !c.name.contains([';', '=', ' ', '\r', '\n'])
                && !c.value.contains([';', '\r', '\n'])
        })
        .collect();
    // With cookies to set first, the window opens on an empty page and goes to the network's
    // once they are in.
    let first = if initial.is_empty() { WebviewUrl::External(start.clone()) } else { WebviewUrl::External("about:blank".parse().map_err(|e: url::ParseError| e.to_string())?) };
    let mut b = WebviewWindowBuilder::new(&app, &label, first)
        .title(title)
        .inner_size(480.0, 760.0)
        .min_inner_size(360.0, 520.0)
        .center()
        .data_directory(dir.clone())
        // The page stays on the web: never a local file or the app's own page (which can reach
        // the engine) in this window.
        .on_navigation(|u| matches!(u.scheme(), "https" | "http" | "about" | "blob"));
    if let Some(ua) = user_agent.filter(|u| !u.is_empty()) {
        b = b.user_agent(&ua);
    }
    let window = b.build().map_err(|e| e.to_string())?;
    if !initial.is_empty() {
        for c in initial {
            let cookie = tauri::webview::Cookie::build((c.name, c.value)).domain(c.domain).path("/").secure(true).build();
            if let Err(e) = window.set_cookie(cookie) {
                log::warn!("login page cookie: {e}");
            }
        }
        window.navigate(start).map_err(|e| e.to_string())?;
    }
    drop(window);

    // Watches the page from a thread of its own (reading cookies from a command or an event
    // handler deadlocks on Windows).
    std::thread::spawn(move || {
        let began = Instant::now();
        let domains: Vec<String> = {
            let mut d: Vec<String> = fields.iter().map(|f| f.domain.trim_start_matches('.').to_string()).collect();
            d.sort();
            d.dedup();
            d
        };
        let done = |payload: serde_json::Value| {
            let _ = app.emit("login-web", payload);
        };
        loop {
            std::thread::sleep(Duration::from_millis(700));
            let Some(w) = app.get_webview_window(&label) else {
                done(json!({ "session_id": session_id, "cancelled": true }));
                break;
            };
            if began.elapsed() > Duration::from_secs(20 * 60) {
                let _ = w.close();
                done(json!({ "session_id": session_id, "error": "The login page was left open too long." }));
                break;
            }
            let here = w.url().map(|u| u.to_string()).unwrap_or_default();
            if let Some(p) = &pattern
                && !p.is_match(&here)
            {
                continue;
            }
            let mut jar: HashMap<String, HashMap<String, String>> = HashMap::new();
            for d in &domains {
                let mut found = HashMap::new();
                for u in [format!("https://{d}/"), format!("https://www.{d}/")] {
                    let Ok(u) = url::Url::parse(&u) else { continue };
                    if let Ok(cs) = w.cookies_for_url(u) {
                        for c in cs {
                            found.entry(c.name().to_string()).or_insert_with(|| c.value().to_string());
                        }
                    }
                }
                jar.insert(d.clone(), found);
            }
            let mut out = serde_json::Map::new();
            let mut missing = false;
            for f in &fields {
                let v = jar.get(f.domain.trim_start_matches('.')).and_then(|m| m.get(&f.id)).filter(|v| !v.is_empty());
                match v {
                    Some(v) => {
                        out.insert(f.id.clone(), json!(v));
                    }
                    None if f.required => missing = true,
                    None => {}
                }
            }
            if missing {
                continue;
            }
            let _ = w.close();
            done(json!({ "session_id": session_id, "cookies": out, "url": here }));
            break;
        }
        // The page's profile is only for this login: the engine keeps the session.
        std::thread::sleep(Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&dir);
    });
    Ok(())
}

#[tauri::command]
pub fn login_web_close(app: AppHandle, session_id: String) {
    if let Some(w) = app.get_webview_window(&label(&session_id)) {
        let _ = w.close();
    }
}
