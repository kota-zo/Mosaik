// "Blocked or deleted?": why an Instagram account can't be seen. Instagram shows the same
// "page isn't available" when someone blocked the user and when the account is gone; the
// difference shows by comparing two lookups:
// - logged in, as the user: the account by its ID (the profile query), else by its name (the
//   search box). Visible: its friendship_status says whether the user blocked it
//   (`blocking`), its username whether it was renamed. Not visible: blocked or gone.
// - logged out, without any cookie: instagram.com/<username>/ as a visitor sees it. Its
//   owner ID (instapp:owner_user_id) or og:title "(@name)" means the account is there, so
//   it blocked the user; HTTP 404 or "Page not found" means it was deleted, deactivated or
//   renamed. When the page says neither, the public profile API (web_profile_info) is asked
//   once (404: gone).
// Only when the user taps "Check": nothing probes in the background. One check every 20 s at
// most, an answer kept 10 min, and after a 429 no logged-out lookup for 15 min.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::instagram::between;

type R<T> = Result<T, EngineError>;

const KEEP: Duration = Duration::from_secs(600);
const BETWEEN_CHECKS: Duration = Duration::from_secs(20);
const LIMITED_FOR: Duration = Duration::from_secs(900);

/// What the logged-out lookup found.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Public {
    /// There, with its ID when the page gives it.
    Found(String),
    Missing,
    /// Instagram answered 429.
    Limited,
    /// A login wall or a page that says neither.
    Unknown,
}

/// What the logged-in lookup found.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Logged {
    Visible { id: String, username: String, blocking: bool, blocked_by: bool },
    NotVisible,
    /// An answer that names no account: says nothing.
    Unclear,
}

struct Memory {
    answers: HashMap<String, (Instant, String)>,
    last: Option<Instant>,
    limited_until: Option<Instant>,
}

fn memory() -> std::sync::MutexGuard<'static, Memory> {
    static M: OnceLock<Mutex<Memory>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(Memory { answers: HashMap::new(), last: None, limited_until: None })).lock().unwrap_or_else(|e| e.into_inner())
}

fn valid_username(u: &str) -> bool {
    !u.is_empty() && u.len() <= 30 && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

/// The digits of a `content="…"` next to [marker] (either side: attribute order varies).
fn meta_digits(html: &str, marker: &str) -> Option<String> {
    let i = html.find(marker)?;
    let mut lo = i.saturating_sub(200);
    while !html.is_char_boundary(lo) {
        lo -= 1;
    }
    let mut hi = (i + marker.len() + 200).min(html.len());
    while !html.is_char_boundary(hi) {
        hi += 1;
    }
    let around = &html[lo..hi];
    let mut rest = around;
    while let Some(j) = rest.find("content=\"") {
        rest = &rest[j + 9..];
        let v: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !v.is_empty() && rest[v.len()..].starts_with('"') {
            return Some(v);
        }
    }
    None
}

/// Reads instagram.com/<username>/ as a logged-out visitor got it.
pub(crate) fn public_page(status: u16, html: &str, username: &str) -> Public {
    match status {
        429 => return Public::Limited,
        404 | 410 => return Public::Missing,
        // A login wall (or a check) for visitors: says nothing of the account.
        200 => {}
        _ => return Public::Unknown,
    }
    if let Some(id) = meta_digits(html, "instapp:owner_user_id") {
        return Public::Found(id);
    }
    let lower = html.to_lowercase();
    let handle = format!("(@{})", username.to_lowercase());
    let og = between(&lower, "property=\"og:title\" content=\"", "\"").or_else(|| between(&lower, "<title>", "</title>")).unwrap_or_default();
    if og.contains(&handle) || og.contains(&format!("&#064;{}", username.to_lowercase())) {
        return Public::Found(String::new());
    }
    if ["page not found", "page isn't available", "page isn&#039;t available", "page isn\\u2019t available", "page isn’t available"].iter().any(|k| lower.contains(k)) {
        return Public::Missing;
    }
    Public::Unknown
}

/// Reads the public profile API's answer (logged out).
pub(crate) fn public_api(status: u16, body: &str) -> Public {
    match status {
        429 => Public::Limited,
        404 => Public::Missing,
        200 => {
            let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            match v.pointer("/data/user") {
                Some(u) if u.is_object() => Public::Found(u.get("id").and_then(Value::as_str).unwrap_or("").to_string()),
                Some(Value::Null) => Public::Missing,
                _ => Public::Unknown,
            }
        }
        _ => Public::Unknown,
    }
}

/// The logged-in profile query's user, as `Logged`.
pub(crate) fn logged_of(user: Option<&Value>) -> Logged {
    let Some(u) = user.filter(|u| u.is_object()) else { return Logged::NotVisible };
    let s = |k: &str| u.get(k).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
    let flag = |p: &str| u.pointer(p).and_then(Value::as_bool).unwrap_or(false);
    let id = [s("id"), s("pk")].into_iter().find(|i| !i.is_empty() && i != "null").unwrap_or_default();
    if id.is_empty() && s("username").is_empty() {
        return Logged::Unclear;
    }
    Logged::Visible {
        id,
        username: s("username"),
        blocking: flag("/friendship_status/blocking") || flag("/blocked_by_viewer"),
        blocked_by: flag("/has_blocked_viewer") || flag("/friendship_status/is_blocking_viewer"),
    }
}

/// The answer: `{verdict, username, public}`. verdict: "ok" (nothing wrong), "you_blocked"
/// (the user blocked it), "blocked_you" (Instagram says so), "maybe_blocked" (a visitor sees
/// it, the user doesn't: most likely it blocked them, but Instagram doesn't say), "renamed" (username: its name now), "gone" (deleted,
/// deactivated or renamed; `name_taken`: another account has the name now) or "unknown"
/// (`limited`: Instagram limits the lookups now).
pub(crate) fn verdict(asked: &str, known_id: &str, logged: &Logged, public: &Public) -> Value {
    let public_name = match public {
        Public::Found(_) => "found",
        Public::Missing => "missing",
        Public::Limited => "limited",
        Public::Unknown => "unknown",
    };
    let out = |v: &str| json!({ "verdict": v, "username": "", "public": public_name });
    match logged {
        Logged::Visible { username, blocking, blocked_by, .. } => {
            let mut o = if *blocking {
                out("you_blocked")
            } else if *blocked_by {
                out("blocked_you")
            } else if !asked.is_empty() && !username.is_empty() && !username.eq_ignore_ascii_case(asked) {
                out("renamed")
            } else {
                out("ok")
            };
            o["username"] = json!(username);
            o
        }
        Logged::Unclear => out("unknown"),
        Logged::NotVisible => match public {
            Public::Found(pid) if !known_id.is_empty() && !pid.is_empty() && pid != known_id => {
                let mut o = out("gone");
                o["name_taken"] = json!(true);
                o
            }
            Public::Found(_) => out("maybe_blocked"),
            Public::Missing => out("gone"),
            Public::Limited => {
                let mut o = out("unknown");
                o["limited"] = json!(true);
                o
            }
            Public::Unknown => out("unknown"),
        },
    }
}

/// instagram.com/<username>/ and, when it says neither, the public profile API, without any
/// cookie of the account.
async fn public_lookup(browser: crate::client_id::Browser, username: &str) -> Public {
    let Ok(client) = crate::chrome_net::client(browser).redirect(wreq::redirect::Policy::none()).timeout(Duration::from_secs(20)).build() else { return Public::Unknown };
    let page = crate::chrome_net::navigate(client.get(format!("https://www.instagram.com/{username}/")), "none").send().await;
    let found = match page {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let html = crate::chrome_net::body_capped(resp, 4 << 20).await.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            public_page(status, &html, username)
        }
        Err(e) => {
            log::info!("instagram check: public page not read: {e}");
            Public::Unknown
        }
    };
    if found != Public::Unknown {
        return found;
    }
    tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(1500), 0.3)).await;
    let api = client
        .get("https://www.instagram.com/api/v1/users/web_profile_info/")
        .query(&[("username", username)])
        .header("accept", "*/*")
        .header("x-ig-app-id", crate::ig::APP_ID)
        .header("x-requested-with", "XMLHttpRequest")
        .header("referer", format!("https://www.instagram.com/{username}/"))
        .header("sec-fetch-site", "same-origin")
        .header("sec-fetch-mode", "cors")
        .header("sec-fetch-dest", "empty")
        .send()
        .await;
    match api {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let body = crate::chrome_net::body_capped(resp, 4 << 20).await.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            public_api(status, &body)
        }
        Err(_) => Public::Unknown,
    }
}

#[uniffi::export]
impl Engine {
    /// Why an Instagram account can't be seen: blocked (either way), deleted or renamed; see
    /// `verdict` for the answer. [username] and/or [user_id] (its Instagram ID, "" when not
    /// known: the one kept for that name is used). Only when the user asks.
    pub fn instagram_account_check(&self, login_id: String, username: String, user_id: String) -> R<String> {
        let username = username.trim().trim_start_matches("instagram:").trim_start_matches('@').to_lowercase();
        if !username.is_empty() && !valid_username(&username) {
            return Err(EngineError::msg("bad username"));
        }
        let known: String = if !user_id.is_empty() && user_id.chars().all(|c| c.is_ascii_digit()) {
            user_id
        } else if !username.is_empty() {
            self.inbox
                .db()
                .query_row("SELECT json_extract(extra, '$.igid') FROM profile WHERE lower(json_extract(extra, '$.username'))=? LIMIT 1", [&username], |r| r.get::<_, Option<String>>(0))
                .ok()
                .flatten()
                .unwrap_or_default()
        } else {
            String::new()
        };
        if username.is_empty() && known.is_empty() {
            return Err(EngineError::msg("no username"));
        }
        let ig = self.ig.of(&login_id);
        let key = format!("{}/{username}/{known}", ig.skey("check"));
        {
            let mut m = memory();
            m.answers.retain(|_, (t, _)| t.elapsed() < KEEP);
            if let Some((_, a)) = m.answers.get(&key) {
                return Ok(a.clone());
            }
            if m.last.is_some_and(|t| t.elapsed() < BETWEEN_CHECKS) {
                return Err(EngineError::msg("Wait a moment before checking again."));
            }
            m.last = Some(Instant::now());
        }
        let (name, id) = (username.clone(), known.clone());
        let answer = self.rt.block_on(async move {
            // Logged in: by ID, else by name (a name the search doesn't find is not visible).
            let by_id = |id: String| {
                let ig = ig.clone();
                async move { ig.profile_data(&id).await.map(|d| logged_of(d.get("user"))) }
            };
            let mut logged = if !id.is_empty() {
                by_id(id.clone()).await?
            } else {
                match ig.user_by_name(&name).await {
                    Ok((found, _)) if !found.is_empty() => by_id(found).await?,
                    Ok(_) => Logged::NotVisible,
                    Err(e) if e.to_string().ends_with("not found") => Logged::NotVisible,
                    Err(e) => return Err(e),
                }
            };
            let mut public = Public::Unknown;
            if logged == Logged::NotVisible && !name.is_empty() {
                let limited = memory().limited_until.is_some_and(|t| Instant::now() < t);
                public = if limited { Public::Limited } else { public_lookup(ig.browser(), &name).await };
                if public == Public::Limited {
                    memory().limited_until = Some(Instant::now() + LIMITED_FOR);
                }
                // Found by a visitor with an ID the logged-in search didn't give: asked by
                // that ID once (the search may just have missed it).
                if let Public::Found(pid) = &public
                    && id.is_empty()
                    && !pid.is_empty()
                {
                    logged = by_id(pid.clone()).await?;
                }
            }
            Ok::<_, EngineError>(verdict(&name, &id, &logged, &public))
        })?;
        let answer = answer.to_string();
        memory().answers.insert(key, (Instant::now(), answer.clone()));
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_page_is_read() {
        // As a visitor gets an account's page: its owner ID and og:title.
        let html = r#"<head><title>Some One (&#064;some.one) &#x2022; Instagram photos and videos</title>
            <meta property="og:title" content="Some One (@some.one) &#x2022; Instagram photos and videos" />
            <meta property="instapp:owner_user_id" content="1234567" /></head>"#;
        assert_eq!(public_page(200, html, "some.one"), Public::Found("1234567".into()));
        let html = r#"<meta content="7654321" property="instapp:owner_user_id">"#;
        assert_eq!(public_page(200, html, "x"), Public::Found("7654321".into()));
        let html = r#"<meta property="og:title" content="Some One (@Some.One) • Instagram photos and videos">"#;
        assert_eq!(public_page(200, html, "some.one"), Public::Found(String::new()));
        assert_eq!(public_page(200, "<title>Page not found &#x2022; Instagram</title>", "gone.one"), Public::Missing);
        assert_eq!(public_page(404, "", "gone.one"), Public::Missing);
        assert_eq!(public_page(429, "", "x"), Public::Limited);
        assert_eq!(public_page(302, "", "x"), Public::Unknown);
        assert_eq!(public_page(200, "<title>Instagram</title>", "x"), Public::Unknown);
        assert_eq!(public_api(200, r#"{"data":{"user":{"id":"55","username":"x"}},"status":"ok"}"#), Public::Found("55".into()));
        assert_eq!(public_api(200, r#"{"data":{"user":null},"status":"ok"}"#), Public::Missing);
        assert_eq!(public_api(404, ""), Public::Missing);
        assert_eq!(public_api(401, r#"{"message":"Please wait a few minutes before you try again.","require_login":true}"#), Public::Unknown);
    }

    #[test]
    fn the_two_lookups_tell_why() {
        let visible = |name: &str, blocking: bool| Logged::Visible { id: "1".into(), username: name.into(), blocking, blocked_by: false };
        let v = |asked: &str, known: &str, l: &Logged, p: &Public| verdict(asked, known, l, p)["verdict"].as_str().unwrap().to_string();
        assert_eq!(v("anna", "1", &visible("anna", false), &Public::Unknown), "ok");
        assert_eq!(v("anna", "1", &visible("anna", true), &Public::Unknown), "you_blocked");
        let r = verdict("anna", "1", &visible("anna_new", false), &Public::Unknown);
        assert_eq!((r["verdict"].as_str(), r["username"].as_str()), (Some("renamed"), Some("anna_new")));
        // Not visible logged in, there for a visitor: it blocked the user.
        assert_eq!(v("anna", "1", &Logged::NotVisible, &Public::Found("1".into())), "maybe_blocked");
        assert_eq!(v("anna", "", &Logged::NotVisible, &Public::Found(String::new())), "maybe_blocked");
        // An answer without an account concludes nothing.
        assert_eq!(v("anna", "1", &logged_of(Some(&json!({}))), &Public::Found("1".into())), "unknown");
        // The name is someone else's now: the account the user knew is gone (or renamed).
        let r = verdict("anna", "1", &Logged::NotVisible, &Public::Found("2".into()));
        assert_eq!((r["verdict"].as_str(), r["name_taken"].as_bool()), (Some("gone"), Some(true)));
        assert_eq!(v("anna", "1", &Logged::NotVisible, &Public::Missing), "gone");
        let r = verdict("anna", "1", &Logged::NotVisible, &Public::Limited);
        assert_eq!((r["verdict"].as_str(), r["limited"].as_bool()), (Some("unknown"), Some(true)));
        assert_eq!(v("anna", "1", &Logged::NotVisible, &Public::Unknown), "unknown");
        // The profile query's user.
        assert_eq!(logged_of(None), Logged::NotVisible);
        assert_eq!(logged_of(Some(&Value::Null)), Logged::NotVisible);
        let u = json!({ "id": "9", "username": "z", "friendship_status": { "blocking": true, "following": false } });
        assert_eq!(logged_of(Some(&u)), Logged::Visible { id: "9".into(), username: "z".into(), blocking: true, blocked_by: false });
        assert!(valid_username("a.b_c9") && !valid_username("a b") && !valid_username("../x"));
    }
}
