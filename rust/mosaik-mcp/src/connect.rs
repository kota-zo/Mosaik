//! Connection links: a page served by `mosaik-mcp http` where someone connects an account (QR
//! code, pairing code, password and two-factor code) without a terminal or an AI app, for a
//! client, a colleague or a phone. A link is made by the user (`mosaik-mcp connect`, or
//! POST /v1/connect-links with a token that may sign in), may name one network, works for a while
//! (30 min by default, 24 h at most) and once: after an account is connected it is spent. Only
//! its SHA-256 is kept (`connect-links.json`). The page takes no other credential and does only
//! that: the networks, their sign-in steps, nothing else.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rmcp::model::CallToolResult;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::server::Server;

const FILE: &str = "connect-links.json";
const PAGE: &str = include_str!("connect.html");
const LOGOS: &str = include_str!("connect_logos.json");
pub const MAX_MINUTES: u64 = 24 * 60;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Link {
    /// The SHA-256 of its token.
    pub hash: String,
    /// Shown in lists, never the token.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    #[serde(default)]
    pub label: String,
    pub created: i64,
    pub expires: i64,
    /// When an account was connected through it (it is then spent).
    #[serde(default)]
    pub used: i64,
    /// Sign-ins started through it: at most 20.
    #[serde(default)]
    pub starts: u32,
    /// Made by the user themselves (`mosaik-mcp setup`, `login --web`): the page shows the
    /// accounts already connected and connects several, until it expires.
    #[serde(default)]
    pub owner: bool,
    /// Served on the local network (a phone on the same Wi-Fi).
    #[serde(default)]
    pub lan: bool,
    /// The accounts connected through an owner's link ("network: login id"), in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connected: Vec<String>,
    /// The page this one was opened from (the phone's, from the computer's): what is connected on
    /// it shows there too, and it ends with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn random(n: usize) -> String {
    let mut b = vec![0u8; n];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn lock() -> &'static Mutex<()> {
    static L: OnceLock<Mutex<()>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(()))
}

fn load(dir: &Path) -> Vec<Link> {
    std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Writes the links; an error is returned, never taken for a link that works (or one revoked).
fn save(dir: &Path, links: &[Link]) -> Result<(), String> {
    crate::fsx::write_private(&dir.join(FILE), &serde_json::to_vec_pretty(links).unwrap_or_default())
        .map_err(|e| format!("the connection links couldn't be saved ({e})"))
}

/// A new link: its token (shown once) and the link as kept. Links spent or expired for a day are dropped.
pub fn create(dir: &Path, network: Option<&str>, minutes: u64, label: &str) -> Result<(String, Link), String> {
    if let Some(n) = network
        && let Some(no) = crate::plans::network_refused(n)
    {
        return Err(no);
    }
    let minutes = minutes.clamp(1, MAX_MINUTES);
    let token = format!("cl_{}", random(24));
    let now = crate::text::now_ms();
    let link = Link { hash: hash(&token), id: format!("link_{}", random(4)), network: network.map(|n| n.trim().to_ascii_lowercase()), label: label.chars().take(80).collect(), created: now, expires: now + minutes as i64 * 60_000, ..Default::default() };
    let _g = lock().lock().unwrap();
    let mut links = load(dir);
    links.retain(|l| l.expires > now - 86_400_000);
    if links.iter().filter(|l| l.used == 0 && l.expires > now).count() >= 50 {
        return Err("50 connection links are open already: let some expire, or revoke them (mosaik-mcp connect revoke <id>).".into());
    }
    links.push(link.clone());
    // A link that isn't on disk can't be checked when it is opened: not announced.
    save(dir, &links)?;
    Ok((token, link))
}

pub fn list(dir: &Path) -> Vec<Value> {
    let now = crate::text::now_ms();
    load(dir)
        .iter()
        .map(|l| {
            let state = if l.used > 0 { "used" } else if l.expires <= now { "expired" } else { "open" };
            json!({ "id": l.id, "network": l.network, "label": l.label, "state": state, "expires": crate::text::time(l.expires), "created": crate::text::time(l.created) })
        })
        .collect()
}

/// A link's state by its id: "open", "used" (an account was connected with it), "expired", or
/// "gone".
pub fn state(dir: &Path, id: &str) -> &'static str {
    let now = crate::text::now_ms();
    match load(dir).iter().find(|l| l.id == id) {
        Some(l) if l.used > 0 => "used",
        Some(l) if l.expires <= now => "expired",
        Some(_) => "open",
        None => "gone",
    }
}

/// The accounts connected so far through a link ("network: login id").
pub fn connected(dir: &Path, id: &str) -> Vec<String> {
    load(dir).into_iter().find(|l| l.id == id).map(|l| l.connected).unwrap_or_default()
}

/// Marks a link as the user's own (and served on the local network or not).
pub fn make_owner(dir: &Path, id: &str, lan: bool) {
    update(dir, id, |l| {
        l.owner = true;
        l.lan = lan;
    });
}

pub fn revoke(dir: &Path, id: &str) -> bool {
    let _g = lock().lock().unwrap();
    let mut links = load(dir);
    let before = links.len();
    // The pages opened from it (the phone's) end with it.
    links.retain(|l| l.id != id && l.parent.as_deref() != Some(id));
    // Not saved: the link still works, so it isn't said revoked.
    links.len() != before && save(dir, &links).is_ok()
}

/// Records the page a phone's page was opened from.
pub fn set_parent(dir: &Path, id: &str, parent: &str) {
    update(dir, id, |l| l.parent = Some(parent.to_string()));
}

/// The link of a token, if it still works; else why not ("expired", "used").
fn check(dir: &Path, token: &str) -> Result<Link, &'static str> {
    let h = hash(token);
    let link = load(dir).into_iter().find(|l| l.hash == h).ok_or("expired")?;
    if link.used > 0 {
        return Err("used");
    }
    if link.expires <= crate::text::now_ms() {
        return Err("expired");
    }
    Ok(link)
}

fn update(dir: &Path, id: &str, f: impl FnOnce(&mut Link)) {
    let _g = lock().lock().unwrap();
    let mut links = load(dir);
    if let Some(l) = links.iter_mut().find(|l| l.id == id) {
        f(l);
    }
    if let Err(e) = save(dir, &links) {
        log::warn!("{e}");
    }
}

/// The sign-ins started through each link (in this process): a page follows only its own.
fn sessions() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static S: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn owns(link: &str, session: &str) -> bool {
    sessions().lock().unwrap().get(link).is_some_and(|v| v.iter().any(|s| s == session))
}

/// The page's language, from Accept-Language.
pub fn language(accept: &str) -> &'static str {
    for part in accept.split(',') {
        let tag = part.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        for l in ["fr", "de", "es", "it", "pt", "en"] {
            if tag == l || tag.starts_with(&format!("{l}-")) {
                return l;
            }
        }
    }
    "en"
}

/// The page, with its nonce, language and logos.
pub fn page(lang: &str, nonce: &str) -> String {
    PAGE.replace("__LANG__", lang).replace("__NONCE__", nonce).replace("__LOGOS__", LOGOS)
}

pub fn nonce() -> String {
    random(16)
}

/// A step as the page shows it: the sign-in's summary, its QR code as a PNG in base64.
fn step(r: &CallToolResult, lang: crate::i18n::Lang) -> Result<Value, String> {
    let texts: Vec<&str> = r.content.iter().filter_map(|c| c.as_text().map(|t| t.text.as_str())).collect();
    let summary = texts.iter().find_map(|t| serde_json::from_str::<Value>(t).ok().filter(|v| v.get("session_id").is_some()));
    match summary {
        Some(mut s) => {
            if let Some(img) = r.content.iter().find_map(|c| c.as_image()) {
                s["qr"] = json!(img.data);
            }
            // No engine detail the page doesn't need.
            if let Some(o) = s.as_object_mut() {
                o.remove("web");
            }
            crate::i18n::engine_step(lang, &mut s);
            Ok(s)
        }
        None => Err(texts.first().copied().unwrap_or("The sign-in couldn't go on.").to_string()),
    }
}

pub enum Reply {
    Html(String),
    Json(u16, Value),
}

/// A request to /connect/<token>[/what]: the page, or one of its calls.
pub async fn handle(server: &Server, dir: PathBuf, rest: &str, method: &str, query: &str, body: Option<Map<String, Value>>, accept_language: &str) -> Reply {
    let (token, what) = rest.split_once('/').unwrap_or((rest, ""));
    let link = match check(&dir, token) {
        Ok(l) => l,
        Err(why) if what.is_empty() => {
            // The page itself shows why.
            let _ = why;
            return Reply::Html(page(language(accept_language), &nonce()));
        }
        Err(why) => return Reply::Json(410, json!({ "reason": why })),
    };
    let arg = |k: &str| -> String { query.split('&').filter_map(|kv| kv.split_once('=')).find(|(key, _)| *key == k).map(|(_, v)| crate::rest::decode(v, true)).unwrap_or_default() };
    let field = |k: &str| body.as_ref().and_then(|b| b.get(k)).and_then(Value::as_str).unwrap_or("").to_string();
    let bad = |m: &str| Reply::Json(400, json!({ "error": { "message": m } }));
    let lang = crate::i18n::Lang::parse(language(accept_language)).unwrap_or(crate::i18n::Lang::En);
    match (method, what) {
        ("GET", "") => Reply::Html(page(language(accept_language), &nonce())),
        ("GET", "info") => {
            let r = server.run_tool("get_status", Map::new()).await;
            let status = r.content.iter().filter_map(|c| c.as_text()).find_map(|t| serde_json::from_str::<Value>(&t.text).ok()).unwrap_or_default();
            let mut networks = vec![];
            for n in status["not_connected"].as_array().into_iter().flatten().chain(status["connected"].as_array().into_iter().flatten()) {
                let id = n["network"].as_str().unwrap_or("");
                if link.network.as_deref().is_some_and(|w| w != id) {
                    continue;
                }
                let mut methods = n.get("methods").or(n.get("methods_for_another_account")).cloned().unwrap_or(json!([]));
                for m in methods.as_array_mut().into_iter().flatten() {
                    for k in ["name", "how"] {
                        if let Some(t) = m[k].as_str() {
                            m[k] = json!(crate::i18n::engine(lang, t));
                        }
                    }
                }
                // The accounts already there: only on the user's own page.
                let accounts: Vec<Value> = if link.owner { n["accounts"].as_array().into_iter().flatten().map(|a| json!({ "name": a["name"], "state": a["state"] })).collect() } else { vec![] };
                networks.push(json!({ "network": id, "name": n["name"], "methods": methods, "accounts": accounts }));
            }
            if networks.is_empty() {
                return Reply::Json(400, json!({ "error": { "message": "This network can't be connected here." } }));
            }
            // The user's own page lists every network in order, connected or not.
            let order = crate::plans::networks();
            networks.sort_by_key(|n| order.iter().position(|x| Some(*x) == n["network"].as_str()).unwrap_or(99));
            Reply::Json(200, json!({ "networks": networks, "expires_at": link.expires, "label": link.label, "owner": link.owner, "phone": link.owner && !link.lan }))
        }
        ("POST", "start") => {
            let network = field("network");
            if link.network.as_deref().is_some_and(|w| w != network) || network.is_empty() {
                return bad("This link is for another network.");
            }
            if link.starts >= 20 {
                return Reply::Json(429, json!({ "error": { "message": "Too many tries with this link: ask for a new one." } }));
            }
            update(&dir, &link.id, |l| l.starts += 1);
            // One sign-in at a time per link: one started before (another tab, a retry) stops.
            let before: Vec<String> = sessions().lock().unwrap().remove(&link.id).unwrap_or_default();
            cancel_all(server, before).await;
            let mut args = Map::new();
            args.insert("network".into(), json!(network));
            let m = field("method");
            if !m.is_empty() {
                args.insert("method".into(), json!(m));
            }
            let r = server.run_tool("login_start", args).await;
            reply(&dir, &link, &r, lang)
        }
        ("GET", "status") => {
            let session = arg("session_id");
            if !owns(&link.id, &session) {
                return bad("Not a sign-in of this link.");
            }
            let mut args = Map::new();
            args.insert("session_id".into(), json!(session));
            args.insert("version".into(), json!(arg("version").parse::<u64>().unwrap_or(0)));
            args.insert("wait_seconds".into(), json!(arg("wait_seconds").parse::<u64>().unwrap_or(25).min(30)));
            let r = server.run_tool("login_status", args).await;
            reply(&dir, &link, &r, lang)
        }
        ("POST", "continue") => {
            let session = field("session_id");
            if !owns(&link.id, &session) {
                return bad("Not a sign-in of this link.");
            }
            let values = body.as_ref().and_then(|b| b.get("values")).cloned().filter(Value::is_object).unwrap_or(json!({}));
            let mut args = Map::new();
            args.insert("session_id".into(), json!(session));
            args.insert("values".into(), values);
            let r = server.run_tool("login_continue", args).await;
            reply(&dir, &link, &r, lang)
        }
        // The same page on the user's phone (same Wi-Fi): its address and QR code.
        ("POST", "phone") => {
            if !link.owner || link.lan {
                return bad("Not on this page.");
            }
            match crate::webpage::open_phone(server.clone(), dir.clone(), link.network.clone()).await {
                Ok(pg) => {
                    set_parent(&dir, &pg.link, &link.id);
                    Reply::Json(200, json!({ "url": pg.url, "qr": crate::login::qr_png_of(&pg.url).map(|p| crate::text::base64(&p)) }))
                }
                Err(e) => bad(&e),
            }
        }
        ("POST", "cancel") => {
            let session = field("session_id");
            if owns(&link.id, &session) {
                let mut args = Map::new();
                args.insert("session_id".into(), json!(session));
                args.insert("cancel".into(), json!(true));
                server.run_tool("login_status", args).await;
            }
            Reply::Json(200, json!({}))
        }
        _ => Reply::Json(404, json!({ "error": { "message": "not found" } })),
    }
}

async fn cancel_all(server: &Server, ids: Vec<String>) {
    for id in ids {
        let mut args = Map::new();
        args.insert("session_id".into(), json!(id));
        args.insert("cancel".into(), json!(true));
        server.run_tool("login_status", args).await;
    }
}

/// Revokes a link and stops the sign-ins it started in this process.
pub async fn revoke_now(server: &Server, dir: &Path, id: &str) -> bool {
    let started: Vec<String> = sessions().lock().unwrap().remove(id).unwrap_or_default();
    cancel_all(server, started).await;
    revoke(dir, id)
}

fn reply(dir: &Path, link: &Link, r: &CallToolResult, lang: crate::i18n::Lang) -> Reply {
    match step(r, lang) {
        Ok(s) => {
            if let Some(id) = s["session_id"].as_str() {
                let mut all = sessions().lock().unwrap();
                let mine = all.entry(link.id.clone()).or_default();
                if !mine.iter().any(|x| x == id) {
                    mine.push(id.to_string());
                }
            }
            if s["done"] == true && s["error"].is_null() {
                let account = format!("{}: {}", s["network"].as_str().unwrap_or(""), s["account"].as_str().unwrap_or(""));
                // The user's own page goes on (another account); any other link is spent.
                update(dir, &link.id, |l| if l.owner { l.connected.push(account.clone()) } else { l.used = crate::text::now_ms() });
                // Connected on the phone: the computer's page and the terminal see it too.
                if let Some(parent) = &link.parent {
                    update(dir, parent, |l| l.connected.push(account));
                }
            }
            Reply::Json(200, s)
        }
        Err(e) => Reply::Json(422, json!({ "error": { "message": e } })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_expire_and_are_spent() {
        let dir = std::env::temp_dir().join(format!("mosaik-connect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(create(&dir, Some("nope"), 30, "").is_err());
        let (token, link) = create(&dir, Some("whatsapp"), 30, "client A").unwrap();
        assert!(token.starts_with("cl_"));
        assert!(!std::fs::read_to_string(dir.join(FILE)).unwrap().contains(&token), "only its hash is kept");
        assert_eq!(check(&dir, &token).unwrap().id, link.id);
        assert_eq!(check(&dir, "cl_wrong").err(), Some("expired"));
        update(&dir, &link.id, |l| l.used = 1);
        assert_eq!(check(&dir, &token).err(), Some("used"));
        let (t2, l2) = create(&dir, None, 30, "").unwrap();
        update(&dir, &l2.id, |l| l.expires = 1);
        assert_eq!(check(&dir, &t2).err(), Some("expired"));
        assert_eq!(list(&dir).len(), 2);
        assert!(revoke(&dir, &l2.id));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_page_is_whole() {
        assert_eq!(language("fr-FR,fr;q=0.9,en;q=0.8"), "fr");
        assert_eq!(language("ja,en-US;q=0.5"), "en");
        assert_eq!(language(""), "en");
        let p = page("de", "abc");
        assert!(!p.contains("__"), "every placeholder filled");
        assert!(p.contains(r#"<script nonce="abc">"#));
        let logos: Value = serde_json::from_str(LOGOS).unwrap();
        for n in ["whatsapp", "instagram", "messenger", "telegram", "signal", "discord", "snapchat", "tiktok", "_ghost"] {
            assert!(logos[n].as_str().is_some_and(|d| d.len() > 50), "{n}");
        }
    }
}
