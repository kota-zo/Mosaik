//! The remote MCP: a public https address that ChatGPT on the web, Claude on the web and on the
//! phone, and online agents add as a custom connector, with the OAuth sign-in they expect
//! (oauth.rs, served from here).
//!
//! Two ways to reach this computer:
//! - the relay (`mosaik-mcp remote on`): this process connects out to Mosaik's relay (a
//!   Cloudflare Worker, server/relay) over a WebSocket, signed in with this device's Ed25519 key
//!   and the signed licence; it gets `https://<relay>/u/<128-bit id>/mcp` and the relay passes
//!   the HTTP requests and answers along without keeping them. TLS ends at Cloudflare: the relay
//!   sees the requests in clear in its memory while it passes them (README, /mcp page, terms).
//! - the user's own tunnel (`mosaik-mcp remote tunnel <https URL>`): cloudflared, ngrok, Tailscale
//!   Funnel or a reverse proxy points that URL at 127.0.0.1:<port>, served here; no relay at all.
//!
//! Either way the authorization server and every token stay here. It runs in the mosaik-mcp that
//! runs the engine (the background service, `daemon`, `http`, or an AI app's stdio server),
//! following `remote.json` (written by `remote on|off|tunnel`), the stop switch (`panic` cuts
//! it) and the plan (MCP Pro and up).
//!
//! Relay frames (binary WebSocket messages): one byte of kind, a 4-byte stream number, the
//! payload. Kinds: 1 request head (JSON), 2 request body, 3 request end, 4 response head (JSON),
//! 5 response body, 6 response end, 7 reset. Text messages: the relay's hello (JSON with the
//! public address), and "ping"/"pong".

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::{Request, Response, StatusCode};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::i18n::{self, Lang};
use crate::oauth::{self, Auth, Choice, Refusal, Wait};
use crate::server::Server;

/// The largest request passed on (an MCP message; files go by path or in parts).
pub const MAX_BODY: usize = 8 << 20;
/// The sign-in pages and endpoints (everything but /mcp) take small forms only: nothing larger is
/// kept in memory before any check.
pub const MAX_FORM: usize = 64 << 10;
/// All the requests the relay is passing at once, in this computer's memory.
const MAX_BUFFERED: usize = 64 << 20;

/// How much of a request's body may be kept, from its path.
fn body_limit(path: &str) -> usize {
    if path.trim_end_matches('/').ends_with("/mcp") || path.trim_end_matches('/') == "/mcp" { MAX_BODY } else { MAX_FORM }
}
const CHUNK: usize = 64 << 10;

/// The relay built in (release builds), or MOSAIK_MCP_RELAY.
pub fn default_relay() -> Option<String> {
    std::env::var("MOSAIK_MCP_RELAY").ok().filter(|v| !v.trim().is_empty()).or_else(|| option_env!("MOSAIK_RELAY").filter(|v| !v.is_empty()).map(str::to_string)).map(|v| v.trim().trim_end_matches('/').to_string())
}

// ---- Settings (remote.json) and state (remote-state.json) ----

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Config {
    #[serde(default)]
    pub enabled: bool,
    /// "relay" or "tunnel".
    #[serde(default)]
    pub mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relay: String,
    /// The tunnel's public https address, and the local port it points at.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tunnel_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_port: Option<u16>,
}

pub fn config(dir: &Path) -> Config {
    std::fs::read(dir.join("remote.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn set_config(dir: &Path, c: &Config) -> Result<(), String> {
    crate::fsx::write_private(&dir.join("remote.json"), &serde_json::to_vec_pretty(c).unwrap()).map_err(|e| e.to_string())
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct State {
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub since: i64,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub pid: u32,
}

pub fn state(dir: &Path) -> State {
    std::fs::read(dir.join("remote-state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn set_state(dir: &Path, s: &State) {
    let _ = crate::fsx::write_private(&dir.join("remote-state.json"), &serde_json::to_vec_pretty(s).unwrap());
}

// ---- The device key and the address it gives ----

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// The relay address's id for a device public key: 128 bits, unguessable without the key.
pub fn relay_id(public: &[u8; 32]) -> String {
    let mut h = Sha256::new();
    h.update(b"mosaik-mcp-relay-id\n");
    h.update(public);
    h.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// What the device key signs to sign in to the relay: the time (ms), the key, the licence's hash.
pub fn sign_in_message(time: i64, key_b64: &str, licence: &str) -> String {
    let lh: String = Sha256::digest(licence.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    format!("mosaik-mcp-relay/1\n{time}\n{key_b64}\n{lh}")
}

/// This device's relay key, kept sealed in the engine's encrypted database (made once; a new
/// one with `remote on --new-address`).
fn device_key(core: &crate::core::Core, fresh: bool) -> ed25519_dalek::SigningKey {
    let stored = if fresh { None } else { core.engine.mcp_state("remote.device_key") };
    if let Some(bytes) = stored.and_then(|h| (0..32).map(|i| u8::from_str_radix(h.get(i * 2..i * 2 + 2)?, 16).ok()).collect::<Option<Vec<u8>>>()).and_then(|v| <[u8; 32]>::try_from(v).ok()) {
        return ed25519_dalek::SigningKey::from_bytes(&bytes);
    }
    let mut b = [0u8; 32];
    getrandom::getrandom(&mut b).expect("system randomness");
    if let Err(e) = core.engine.set_mcp_state("remote.device_key", &b.iter().map(|x| format!("{x:02x}")).collect::<String>()) {
        log::warn!("remote MCP: its address couldn't be saved ({e}): another one at the next start");
    }
    ed25519_dalek::SigningKey::from_bytes(&b)
}

// ---- Frames ----

pub const REQ_HEAD: u8 = 1;
pub const REQ_BODY: u8 = 2;
pub const REQ_END: u8 = 3;
pub const RES_HEAD: u8 = 4;
pub const RES_BODY: u8 = 5;
pub const RES_END: u8 = 6;
pub const RESET: u8 = 7;

pub fn frame(kind: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(kind);
    out.extend_from_slice(&stream.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn unframe(b: &[u8]) -> Option<(u8, u32, &[u8])> {
    if b.len() < 5 {
        return None;
    }
    Some((b[0], u32::from_be_bytes([b[1], b[2], b[3], b[4]]), &b[5..]))
}

// ---- Serving ----

type Body = BoxBody<Bytes, Infallible>;

fn now() -> i64 {
    crate::text::now_ms()
}

/// What answers the remote requests: the authorization server, and one MCP service per access.
pub struct Remote {
    dir: PathBuf,
    server: Server,
    core: Arc<crate::core::Core>,
    pub auth: Mutex<Auth>,
    /// The public address: `https://<relay>/u/<id>` or the tunnel's.
    base: Mutex<String>,
    services: Mutex<HashMap<String, StreamableHttpService<Server, LocalSessionManager>>>,
}

/// The remote MCP running in this process, for `remote approve` through the control port.
static ACTIVE: Mutex<Option<Arc<Remote>>> = Mutex::new(None);

impl Remote {
    fn new(dir: PathBuf, server: Server, core: Arc<crate::core::Core>) -> Remote {
        let saved = core.engine.mcp_state("remote.oauth").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Remote { dir, server, core, auth: Mutex::new(Auth::new(saved, "https://unset.invalid")), base: Mutex::new(String::new()), services: Default::default() }
    }

    fn set_base(&self, base: &str) {
        *self.base.lock().unwrap() = base.trim_end_matches('/').to_string();
        self.auth.lock().unwrap().set_issuer(base);
        self.services.lock().unwrap().clear();
    }

    fn base(&self) -> String {
        self.base.lock().unwrap().clone()
    }

    /// A change to the accesses, kept on disk (hashes only) before anyone is told it is done.
    /// Not saved: an access just given is taken back (`Ok`), one taken away stays so in memory.
    fn change<T, E>(&self, f: impl FnOnce(&mut Auth) -> Result<T, E>) -> Result<Result<T, E>, String> {
        // Held until it is saved: an older state can't be written over a newer one.
        let mut a = self.auth.lock().unwrap();
        let before = a.saved.clone();
        let out = f(&mut a);
        if let Err(e) = save_auth(&self.core, &a) {
            if out.is_ok() {
                a.saved = before;
            }
            log::error!("remote MCP: the accesses couldn't be saved: {e}");
            return Err(e);
        }
        Ok(out)
    }

    /// Takes accesses away. Not saved: still taken away in this process, and said.
    fn revoke<T>(&self, f: impl FnOnce(&mut Auth) -> T) -> Result<T, String> {
        let mut a = self.auth.lock().unwrap();
        let out = f(&mut a);
        save_auth(&self.core, &a).map(|()| out)
    }

    /// One request, its path relative to the public address.
    pub async fn handle(self: &Arc<Self>, req: Request<Full<Bytes>>) -> Response<Body> {
        let mut r = self.route(req).await;
        let h = r.headers_mut();
        for (k, v) in [
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
            ("x-frame-options", "DENY"),
            ("cross-origin-opener-policy", "same-origin"),
        ] {
            h.insert(k, v.parse().unwrap());
        }
        h.entry("cache-control").or_insert("no-store".parse().unwrap());
        r
    }

    async fn route(self: &Arc<Self>, req: Request<Full<Bytes>>) -> Response<Body> {
        let path = req.uri().path().trim_end_matches('/').to_string();
        let method = req.method().clone();
        let lang = page_lang(header(&req, "accept-language").as_deref().unwrap_or(""));
        match (method.as_str(), path.as_str()) {
            ("GET", "/.well-known/oauth-protected-resource" | "/.well-known/oauth-protected-resource/mcp") => json_response(200, &self.auth.lock().unwrap().resource_metadata()),
            ("GET", "/.well-known/oauth-authorization-server" | "/.well-known/openid-configuration") => json_response(200, &self.auth.lock().unwrap().server_metadata()),
            ("POST", "/register") => {
                // JSON only (RFC 7591): a web page can't send that to another site without asking.
                if !header(&req, "content-type").is_some_and(|t| t.to_ascii_lowercase().starts_with("application/json")) {
                    return json_response(400, &json!({"error": "invalid_client_metadata", "error_description": "send the client metadata as application/json"}));
                }
                let body: Value = serde_json::from_slice(&req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default()).unwrap_or(Value::Null);
                match self.change(|a| a.register(&body, now())) {
                    Ok(Ok(v)) => json_response(201, &v),
                    Ok(Err((code, v))) => json_response(code, &v),
                    Err(_) => not_saved(),
                }
            }
            ("GET", "/authorize") => self.authorize(&req, lang),
            ("POST", "/authorize/consent") => self.consent(req, lang).await,
            ("GET", "/authorize/wait") => self.wait(&req, lang),
            ("POST", "/token" | "/revoke") => {
                let basic = basic_auth(header(&req, "authorization").as_deref());
                let f = oauth::form(&String::from_utf8_lossy(&req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default()));
                let r = if path == "/token" { self.change(|a| a.token(&f, basic, now())) } else { self.revoke(|a| a.revoke(&f, basic, now()).map(|()| json!({}))) };
                let Ok(r) = r else { return not_saved() };
                match r {
                    Ok(v) => json_response(200, &v),
                    Err((code, v)) => {
                        let mut r = json_response(code, &v);
                        if code == 401 {
                            r.headers_mut().insert("www-authenticate", "Basic realm=\"mosaik\"".parse().unwrap());
                        }
                        r
                    }
                }
            }
            (_, "/mcp") => self.mcp(req).await,
            ("GET", "") => plain(200, "mosaik-mcp: the MCP is at /mcp (OAuth sign-in).\n"),
            _ => plain(404, "not found\n"),
        }
    }

    /// RFC 9728's address of this server's metadata, for the 401 answer.
    fn metadata_url(&self) -> String {
        let base = self.base();
        let (origin, path) = split_origin(&base);
        format!("{origin}/.well-known/oauth-protected-resource{path}/mcp")
    }

    async fn mcp(self: &Arc<Self>, req: Request<Full<Bytes>>) -> Response<Body> {
        if let Some(why) = crate::guard::paused(&self.dir) {
            return json_response(503, &json!({ "error": "stopped", "error_description": crate::guard::paused_note(&why) }));
        }
        let token = header(&req, "authorization").and_then(|h| h.split_once(' ').filter(|(s, _)| s.eq_ignore_ascii_case("bearer")).map(|(_, t)| t.trim().to_string()));
        let access = token.and_then(|t| self.auth.lock().unwrap().check(&t, now()));
        let Some((grant, family)) = access else {
            let mut r = json_response(401, &json!({ "error": "invalid_token", "error_description": "sign in again (OAuth)" }));
            r.headers_mut().insert("www-authenticate", format!("Bearer resource_metadata=\"{}\"", self.metadata_url()).parse().unwrap());
            return r;
        };
        let service = {
            let mut all = self.services.lock().unwrap();
            if all.len() > 64 && !all.contains_key(&family) {
                all.clear();
            }
            all.entry(family)
                .or_insert_with(|| {
                    let s = self.server.with_grant(grant).via(crate::plans::Via::Remote);
                    // Reached by its public name: the token guards it, not the Host header.
                    let config = StreamableHttpServerConfig::default().disable_allowed_hosts();
                    StreamableHttpService::new(move || Ok(s.session()), Arc::new(LocalSessionManager::default()), config)
                })
                .clone()
        };
        service.handle(req).await
    }

    fn authorize(&self, req: &Request<Full<Bytes>>, l: Lang) -> Response<Body> {
        let q = oauth::form(req.uri().query().unwrap_or(""));
        let r = self.auth.lock().unwrap().authorize(&q, now());
        match r {
            Err(Refusal::Page(why)) => page(400, l, i18n::tr(l, "This request can't go on"), &format!("<p>{}</p><p>{}</p>", esc(&why), esc(i18n::tr(l, "Start again from your AI app.")))),
            Err(Refusal::Redirect(to)) => redirect(&to),
            Ok(p) => {
                let nets: String = crate::plans::networks()
                    .iter()
                    .map(|n| format!("<label class=\"net\"><input type=\"checkbox\" name=\"network\" value=\"{n}\"> {}</label>", esc(&network_label(n))))
                    .collect();
                let radio = |v: &str, checked: bool| format!("<label class=\"opt\"><input type=\"radio\" name=\"profile\" value=\"{v}\"{}> {}</label>", if checked { " checked" } else { "" }, esc(profile_label(l, v)));
                let body = format!(
                    "<p>{ask}</p><p class=\"small\">{back} <code>{uri}</code></p>\
<form method=\"post\" action=\"{action}\"><input type=\"hidden\" name=\"req\" value=\"{id}\"><input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">\
<h2>{what}</h2>{profiles}<h2>{which}</h2><div class=\"nets\">{nets}</div>\
<p class=\"note\">{note}</p><button name=\"go\" value=\"yes\">{cont}</button> <button name=\"go\" value=\"no\" class=\"secondary\">{cancel}</button></form>",
                    ask = esc(&i18n::trf(l, "{} asks to use your messaging accounts through mosaik-mcp on your computer.", &[&p.client_name])),
                    back = esc(i18n::tr(l, "It will come back to:")),
                    uri = esc(&p.redirect_uri),
                    action = esc(&format!("{}/authorize/consent", split_origin(&self.base()).1)),
                    id = p.id,
                    csrf = p.csrf,
                    what = esc(i18n::tr(l, "What may it do?")),
                    profiles = oauth::PROFILES.iter().map(|p| radio(p, *p == "read")).collect::<String>(),
                    which = esc(i18n::tr(l, "Only these networks (none ticked: all)")),
                    note = esc(i18n::tr(l, "Nothing is granted on this page: you will confirm on your computer with a code.")),
                    cont = esc(i18n::tr(l, "Continue")),
                    cancel = esc(i18n::tr(l, "Cancel")),
                );
                let mut r = page(200, l, &i18n::trf(l, "Connect {} to your Mosaik", &[&p.client_name]), &body);
                r.headers_mut().insert("set-cookie", self.cookie(&p.browser).parse().unwrap());
                r
            }
        }
    }

    fn cookie(&self, value: &str) -> String {
        let base = self.base();
        let (_, path) = split_origin(&base);
        let secure = if base.starts_with("https://") { "; Secure" } else { "" };
        format!("mosaik_auth={value}; Path={path}/authorize; Max-Age=600; HttpOnly; SameSite=Lax{secure}")
    }

    async fn consent(&self, req: Request<Full<Bytes>>, l: Lang) -> Response<Body> {
        let browser = cookie_of(header(&req, "cookie").as_deref().unwrap_or(""), "mosaik_auth").unwrap_or_default();
        let raw = String::from_utf8_lossy(&req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default()).into_owned();
        let f = oauth::form(&raw);
        // Networks come as several `network=` fields.
        let networks: Vec<String> = raw.split('&').filter_map(|kv| kv.strip_prefix("network=")).map(oauth::decode).filter(|n| crate::plans::network_offered(n)).collect();
        let id = f.get("req").cloned().unwrap_or_default();
        let choice = (f.get("go").map(String::as_str) == Some("yes")).then(|| Choice { profile: f.get("profile").cloned().unwrap_or_else(|| "read".into()), networks, ..Default::default() });
        let r = self.auth.lock().unwrap().consent(&id, &browser, f.get("csrf").map(String::as_str).unwrap_or(""), choice, now());
        match r {
            Ok(()) => see_other(&format!("{}/authorize/wait?req={id}", split_origin(&self.base()).1)),
            Err(e) => page(400, l, i18n::tr(l, "This request can't go on"), &format!("<p>{}</p>", esc(&e))),
        }
    }

    fn wait(&self, req: &Request<Full<Bytes>>, l: Lang) -> Response<Body> {
        let browser = cookie_of(header(req, "cookie").as_deref().unwrap_or(""), "mosaik_auth").unwrap_or_default();
        let q = oauth::form(req.uri().query().unwrap_or(""));
        let id = q.get("req").cloned().unwrap_or_default();
        let r = self.auth.lock().unwrap().wait(&id, &browser, now());
        match r {
            Wait::Code(c) => {
                let shown = format!("{} {}", &c[..3], &c[3..]);
                let body = format!(
                    "<p>{run}</p><pre>mosaik-mcp remote approve {shown}</pre><p>{cont}</p><p class=\"note\">{notme}</p>",
                    run = esc(i18n::tr(l, "In a terminal on the computer where mosaik-mcp runs, type:")),
                    cont = esc(i18n::tr(l, "This page goes on by itself once you approve. The code works for 10 minutes.")),
                    notme = esc(i18n::tr(l, "You didn't start this? Close this page: nothing is granted without the code.")),
                );
                let mut r = page(200, l, i18n::tr(l, "Confirm on your computer"), &body);
                r.headers_mut().insert("refresh", "3".parse().unwrap());
                r
            }
            // A new page load (not the form's redirect chain): the browser goes to the client.
            Wait::Go(to) => {
                let body = format!("<p><a href=\"{u}\">{c}</a></p>", u = esc(&to), c = esc(i18n::tr(l, "Continue")));
                let mut r = page(200, l, i18n::tr(l, "Done: back to your AI app…"), &body);
                r.headers_mut().insert("refresh", format!("0;url={to}").parse().unwrap_or_else(|_| "0".parse().unwrap()));
                r
            }
            Wait::Gone(why) => page(400, l, i18n::tr(l, "This request can't go on"), &format!("<p>{}</p>", esc(&why))),
        }
    }
}

fn save_auth(core: &crate::core::Core, a: &Auth) -> Result<(), String> {
    core.engine.set_mcp_state("remote.oauth", &serde_json::to_string(&a.saved).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// Nothing was given: the state can't be written (disk full, locked database).
fn not_saved() -> Response<Body> {
    json_response(503, &json!({ "error": "temporarily_unavailable", "error_description": "mosaik-mcp couldn't save this on the computer: try again" }))
}

/// What an access may do, in words, for the approval in the terminal.
pub fn access_words(c: &Choice) -> String {
    let l = crate::i18n::lang();
    let mut s = profile_label(l, &c.profile).to_string();
    if !c.tools.is_empty() {
        s.push_str(&format!(" [{}]", c.tools.join(", ")));
    }
    let nets = if c.networks.is_empty() { i18n::tr(l, "every network").to_string() } else { c.networks.iter().map(|n| network_label(n)).collect::<Vec<_>>().join(", ") };
    s.push_str(&format!(" · {nets}"));
    if !c.chats.is_empty() {
        s.push_str(&format!(" · {}", c.chats.join(", ")));
    }
    s
}

/// A profile in words: the same on the page and in the terminal, all that it gives.
fn profile_label(l: Lang, profile: &str) -> &'static str {
    match profile {
        "reply" => i18n::tr(l, "Read and reply (messages, reactions, files, voice notes)"),
        "chat" => i18n::tr(l, "Read, reply and manage chats (start, forward, edit, delete, block)"),
        "calls" => i18n::tr(l, "Read, reply, manage chats and call"),
        "full" => i18n::tr(l, "Everything your plan allows (automations, broadcasts, scripts)"),
        _ => i18n::tr(l, "Read and search only"),
    }
}

/// "whatsapp" → "WhatsApp".
fn network_label(n: &str) -> String {
    match n {
        "whatsapp" => "WhatsApp".into(),
        "tiktok" => "TikTok".into(),
        "linkedin" => "LinkedIn".into(),
        "rcs" | "sms" => n.to_uppercase(),
        _ => n.chars().next().map(|c| c.to_uppercase().collect::<String>() + &n[1..]).unwrap_or_default(),
    }
}

// ---- HTTP helpers ----

fn header(req: &Request<Full<Bytes>>, name: &str) -> Option<String> {
    req.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
}

fn basic_auth(h: Option<&str>) -> Option<(String, String)> {
    let (scheme, v) = h?.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let raw = base64::engine::general_purpose::STANDARD.decode(v.trim()).ok()?;
    let s = String::from_utf8(raw).ok()?;
    let (id, secret) = s.split_once(':')?;
    Some((oauth::decode(id), oauth::decode(secret)))
}

fn cookie_of(h: &str, name: &str) -> Option<String> {
    h.split(';').filter_map(|kv| kv.trim().split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
}

/// `https://host/u/id` → ("https://host", "/u/id").
pub fn split_origin(base: &str) -> (String, String) {
    let after = base.find("://").map_or(0, |i| i + 3);
    match base[after..].find('/') {
        Some(i) => (base[..after + i].to_string(), base[after + i..].trim_end_matches('/').to_string()),
        None => (base.to_string(), String::new()),
    }
}

fn json_response(status: u16, v: &Value) -> Response<Body> {
    let mut r = Response::new(Full::new(Bytes::from(v.to_string())).boxed());
    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST);
    r.headers_mut().insert("content-type", "application/json".parse().unwrap());
    r
}

fn plain(status: u16, text: &str) -> Response<Body> {
    let mut r = Response::new(Full::new(Bytes::from(text.to_string())).boxed());
    *r.status_mut() = StatusCode::from_u16(status).unwrap();
    r.headers_mut().insert("content-type", "text/plain; charset=utf-8".parse().unwrap());
    r
}

fn redirect(to: &str) -> Response<Body> {
    let mut r = plain(302, "");
    if let Ok(v) = to.parse() {
        r.headers_mut().insert("location", v);
    }
    r
}

fn see_other(to: &str) -> Response<Body> {
    let mut r = plain(303, "");
    r.headers_mut().insert("location", to.parse().unwrap());
    r
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// The page's language: the browser's first one we have.
pub fn page_lang(accept: &str) -> Lang {
    accept.split(',').filter_map(|p| Lang::parse(p.split(';').next().unwrap_or(""))).next().unwrap_or(Lang::En)
}

fn page(status: u16, l: Lang, title: &str, body: &str) -> Response<Body> {
    let html = format!(
        "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex\">\
<title>{t}</title><style>body{{font:16px/1.5 system-ui,sans-serif;max-width:34rem;margin:2rem auto;padding:0 1rem;color:#1d1d1f;background:#fff}}\
h1{{font-size:1.4rem}}h2{{font-size:1rem;margin-top:1.4rem}}label{{display:block;margin:.3rem 0}}.nets label{{display:inline-block;margin-right:1rem}}\
pre{{font-size:1.3rem;background:#f2f2f5;padding:.8rem;border-radius:8px;overflow:auto}}.small,.note{{color:#555;font-size:.9rem}}code{{word-break:break-all}}\
button{{font:inherit;padding:.5rem 1.1rem;border-radius:8px;border:0;background:#2a62f4;color:#fff;margin-top:1rem}}button.secondary{{background:#e5e5ea;color:#1d1d1f}}\
@media (prefers-color-scheme:dark){{body{{background:#111;color:#eee}}pre{{background:#222}}.small,.note{{color:#aaa}}button.secondary{{background:#333;color:#eee}}}}</style></head>\
<body><h1>{t}</h1>{body}<p class=\"small\">Mosaik · mosaik-mcp</p></body></html>",
        lang = l.code(),
        t = esc(title),
    );
    let mut r = Response::new(Full::new(Bytes::from(html)).boxed());
    *r.status_mut() = StatusCode::from_u16(status).unwrap();
    let h = r.headers_mut();
    h.insert("content-type", "text/html; charset=utf-8".parse().unwrap());
    h.insert("content-security-policy", "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'".parse().unwrap());
    r
}

// ---- The relay connection ----

/// Signs in to the relay and serves what it passes, until the connection ends or `stop` fires.
async fn relay(remote: Arc<Remote>, relay: String, key: ed25519_dalek::SigningKey, licence: String, stop: tokio::sync::watch::Receiver<bool>) -> Result<(), String> {
    use ed25519_dalek::Signer;
    use tokio_websockets::Message;
    let public = key.verifying_key().to_bytes();
    let key_b64 = b64(&public);
    // Milliseconds: the relay takes a sign-in only if its time is after the last one's.
    let time = now();
    let sig = key.sign(sign_in_message(time, &key_b64, &licence).as_bytes());
    let ws_url = format!("{}/connect", relay.replacen("https://", "wss://", 1).replacen("http://", "ws://", 1));
    let uri: hyper::Uri = ws_url.parse().map_err(|e| format!("relay address: {e}"))?;
    let hv = |v: &str| hyper::header::HeaderValue::from_str(v).map_err(|e| e.to_string());
    let builder = tokio_websockets::ClientBuilder::from_uri(uri)
        .add_header(hyper::header::HeaderName::from_static("x-mosaik-key"), hv(&key_b64)?)
        .and_then(|b| b.add_header(hyper::header::HeaderName::from_static("x-mosaik-time"), hyper::header::HeaderValue::from(time)))
        .and_then(|b| b.add_header(hyper::header::HeaderName::from_static("x-mosaik-sig"), hyper::header::HeaderValue::from_str(&b64(&sig.to_bytes())).unwrap()))
        .and_then(|b| b.add_header(hyper::header::HeaderName::from_static("x-mosaik-licence"), hyper::header::HeaderValue::from_str(&licence).unwrap_or(hyper::header::HeaderValue::from_static(""))))
        .map_err(|e| e.to_string())?
        .limits(tokio_websockets::Limits::default().max_payload_len(Some(CHUNK + 4096)));
    let (ws, resp) = tokio::time::timeout(Duration::from_secs(20), builder.connect()).await.map_err(|_| "the relay didn't answer".to_string())?.map_err(|e| format!("the relay refused or can't be reached: {e}"))?;
    let _ = resp;
    let (mut tx, mut rx) = ws.split();
    // Everything going out passes here (one writer).
    let (out, mut out_rx) = tokio::sync::mpsc::channel::<Message>(256);
    let writer = tokio::spawn(async move {
        while let Some(m) = out_rx.recv().await {
            if tx.send(m).await.is_err() {
                break;
            }
        }
        let _ = tx.close().await;
    });
    let id = relay_id(&public);
    let mut streams: HashMap<u32, (Vec<u8>, Option<Value>, Option<tokio::task::JoinHandle<()>>)> = HashMap::new();
    let mut ping = tokio::time::interval(Duration::from_secs(30));
    let mut last_seen = std::time::Instant::now();
    let mut stop = stop;
    let result = loop {
        tokio::select! {
            _ = stop.changed() => break Ok(()),
            _ = ping.tick() => {
                if last_seen.elapsed() > Duration::from_secs(95) {
                    break Err("the relay stopped answering".into());
                }
                let _ = out.send(Message::text("ping")).await;
            }
            m = rx.next() => {
                let Some(Ok(m)) = m else { break Err("the relay closed the connection".into()) };
                last_seen = std::time::Instant::now();
                if let Some(t) = m.as_text() {
                    if t == "pong" || t == "ping" {
                        continue;
                    }
                    let v: Value = serde_json::from_str(t).unwrap_or(Value::Null);
                    if v["t"] == "hello" {
                        let url = v["url"].as_str().unwrap_or("").trim_end_matches('/').to_string();
                        if !url.ends_with(&format!("/u/{id}")) {
                            break Err("the relay gave an address that isn't this device's".into());
                        }
                        remote.set_base(&url);
                        set_state(&remote.dir, &State { connected: true, url: format!("{url}/mcp"), since: now(), note: String::new(), pid: std::process::id() });
                        log::info!("remote MCP: connected to the relay, at {url}/mcp");
                    }
                    continue;
                }
                if m.is_close() {
                    break Err(match m.as_close() { Some((_, why)) if !why.is_empty() => format!("the relay closed the connection: {why}"), _ => "the relay closed the connection".into() });
                }
                if !m.is_binary() {
                    continue;
                }
                let payload: Bytes = m.into_payload().into();
                let Some((kind, stream, data)) = unframe(&payload) else { continue };
                match kind {
                    REQ_HEAD => {
                        let head = serde_json::from_slice(data).ok();
                        streams.insert(stream, (vec![], head, None));
                    }
                    REQ_BODY => {
                        let buffered: usize = streams.values().map(|s| s.0.len()).sum();
                        let too_big = streams.get_mut(&stream).is_some_and(|s| {
                            let limit = body_limit(s.1.as_ref().and_then(|h: &Value| h["path"].as_str()).unwrap_or(""));
                            s.0.extend_from_slice(data);
                            s.0.len() > limit || buffered + data.len() > MAX_BUFFERED
                        });
                        if too_big {
                            streams.remove(&stream);
                            let _ = out.send(Message::binary(frame(RESET, stream, b"too large"))).await;
                        }
                    }
                    REQ_END => {
                        let Some((body, Some(head), _)) = streams.remove(&stream) else {
                            let _ = out.send(Message::binary(frame(RESET, stream, b"no head"))).await;
                            continue;
                        };
                        let (remote, out2) = (remote.clone(), out.clone());
                        let task = tokio::spawn(async move { answer(remote, head, body, stream, out2).await });
                        streams.insert(stream, (vec![], None, Some(task)));
                    }
                    RESET => {
                        if let Some((_, _, Some(task))) = streams.remove(&stream) {
                            task.abort();
                        }
                    }
                    _ => {}
                }
                // Finished answers leave the table.
                streams.retain(|_, s| s.2.as_ref().is_none_or(|t| !t.is_finished()));
                if streams.len() > 256 {
                    break Err("too many requests at once from the relay".into());
                }
            }
        }
    };
    for (_, (_, _, t)) in streams {
        if let Some(t) = t {
            t.abort();
        }
    }
    drop(out);
    let _ = writer.await;
    result
}

/// One request passed by the relay, answered in frames.
async fn answer(remote: Arc<Remote>, head: Value, body: Vec<u8>, stream: u32, out: tokio::sync::mpsc::Sender<tokio_websockets::Message>) {
    use tokio_websockets::Message;
    let mut b = Request::builder().method(head["method"].as_str().unwrap_or("GET")).uri(format!("{}{}", head["path"].as_str().unwrap_or("/"), head["query"].as_str().filter(|q| !q.is_empty()).map(|q| format!("?{q}")).unwrap_or_default()));
    for h in head["headers"].as_array().into_iter().flatten() {
        if let (Some(k), Some(v)) = (h[0].as_str(), h[1].as_str()) {
            b = b.header(k, v);
        }
    }
    let base = remote.base();
    if let Some(host) = split_origin(&base).0.split("://").nth(1) {
        b = b.header("host", host);
    }
    let resp = match b.body(Full::new(Bytes::from(body))) {
        Ok(req) => remote.handle(req).await,
        Err(_) => plain(400, "bad request\n"),
    };
    let (parts, mut body) = resp.into_parts();
    let headers: Vec<Value> = parts.headers.iter().filter_map(|(k, v)| v.to_str().ok().map(|v| json!([k.as_str(), v]))).collect();
    let head = json!({ "status": parts.status.as_u16(), "headers": headers });
    if out.send(Message::binary(frame(RES_HEAD, stream, head.to_string().as_bytes()))).await.is_err() {
        return;
    }
    while let Some(f) = body.frame().await {
        let Ok(f) = f;
        if let Ok(data) = f.into_data() {
            for c in data.chunks(CHUNK) {
                if out.send(Message::binary(frame(RES_BODY, stream, c))).await.is_err() {
                    return;
                }
            }
        }
    }
    let _ = out.send(Message::binary(frame(RES_END, stream, b""))).await;
}

// ---- The user's own tunnel ----

async fn tunnel(remote: Arc<Remote>, public: String, port: u16, stop: tokio::sync::watch::Receiver<bool>) -> Result<(), String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| format!("can't listen on {addr}: {e}"))?;
    remote.set_base(&public);
    set_state(&remote.dir, &State { connected: true, url: format!("{}/mcp", public.trim_end_matches('/')), since: now(), note: format!("through your tunnel to 127.0.0.1:{port}"), pid: std::process::id() });
    let public_host = split_origin(&public).0.split("://").nth(1).unwrap_or("").to_ascii_lowercase();
    let slots = Arc::new(tokio::sync::Semaphore::new(128));
    let mut stop = stop;
    loop {
        let (stream, _) = tokio::select! {
            _ = stop.changed() => return Ok(()),
            a = listener.accept() => match a { Ok(x) => x, Err(_) => continue },
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
        let (remote, public_host) = (remote.clone(), public_host.clone());
        tokio::spawn(async move {
            let _slot = slot;
            let svc = hyper::service::service_fn(move |req: Request<hyper::body::Incoming>| {
                let (remote, public_host) = (remote.clone(), public_host.clone());
                async move {
                    // Only the tunnel's name, or this computer (against DNS rebinding).
                    let host = req.headers().get("host").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
                    let name = host.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(host.as_str(), |(h, _)| h);
                    if host != public_host && !matches!(name, "localhost" | "127.0.0.1" | "[::1]") {
                        return Ok::<_, Infallible>(plain(403, "refused: unknown Host\n"));
                    }
                    // Through this computer's own name, only what a tunnel or this computer sends:
                    // not a web page in a browser here (it sends Sec-Fetch-Site: cross-site).
                    let site = req.headers().get("sec-fetch-site").and_then(|v| v.to_str().ok()).unwrap_or("none");
                    if host != public_host && !matches!(site, "none" | "same-origin") {
                        return Ok(plain(403, "refused: a request from another site\n"));
                    }
                    let limit = body_limit(req.uri().path());
                    let (parts, body) = req.into_parts();
                    let Ok(body) = http_body_util::Limited::new(body, limit).collect().await else {
                        return Ok(plain(413, "too large\n"));
                    };
                    Ok(remote.handle(Request::from_parts(parts, Full::new(body.to_bytes()))).await)
                }
            });
            let conn = hyper::server::conn::http1::Builder::new().timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(Duration::from_secs(30)).serve_connection(hyper_util::rt::TokioIo::new(stream), svc);
            let _ = conn.await;
        });
    }
}

// ---- Running it ----

/// What the remote MCP should be doing now, from its settings, the stop switch and the plan.
#[derive(Debug, Clone, PartialEq)]
enum Want {
    Off(String),
    Relay(String),
    Tunnel(String, u16),
}

fn want(dir: &Path, core: &crate::core::Core) -> Want {
    let c = config(dir);
    if !c.enabled {
        return Want::Off("off (mosaik-mcp remote on)".into());
    }
    if let Some(why) = crate::guard::paused(dir) {
        return Want::Off(format!("stopped by the stop switch ({why}): mosaik-mcp resume"));
    }
    if core.engine.mcp_tier() < omnicore::McpTier::Pro {
        return Want::Off("the remote MCP needs MCP Pro (7 days free): mosaik-mcp upgrade".into());
    }
    if c.mode == "tunnel" {
        return Want::Tunnel(c.tunnel_url, c.tunnel_port.unwrap_or(8766));
    }
    match Some(c.relay).filter(|r| !r.is_empty()).or_else(default_relay) {
        Some(r) => Want::Relay(r),
        None => Want::Off("this build has no relay: use your own tunnel (mosaik-mcp remote tunnel <https URL>) or set MOSAIK_MCP_RELAY".into()),
    }
}

/// Stops a running connection: told to stop, then given a few seconds; one that still hangs
/// (a network call that doesn't end) is cut, so a restart never waits on it.
async fn stop_task(stop: tokio::sync::watch::Sender<bool>, mut task: tokio::task::JoinHandle<()>) {
    let _ = stop.send(true);
    if tokio::time::timeout(Duration::from_secs(10), &mut task).await.is_err() {
        task.abort();
        let _ = task.await;
    }
}

/// Starts the remote MCP's watcher in this process (the one that runs the engine).
pub fn spawn(rt: &tokio::runtime::Runtime, dir: PathBuf, server: Server) {
    let Some(core) = server.local_core() else { return };
    let remote = Arc::new(Remote::new(dir.clone(), server, core.clone()));
    *ACTIVE.lock().unwrap() = Some(remote.clone());
    rt.spawn(async move {
        let mut running: Option<(Want, tokio::sync::watch::Sender<bool>, tokio::task::JoinHandle<()>)> = None;
        let mut fresh_key = false;
        loop {
            let (d, c) = (dir.clone(), core.clone());
            let w = tokio::task::spawn_blocking(move || want(&d, &c)).await.unwrap_or(Want::Off(String::new()));
            // A new address asked for (remote on --new-address): a new key, a restart.
            if dir.join("remote-new-address").exists() {
                let _ = std::fs::remove_file(dir.join("remote-new-address"));
                fresh_key = true;
                if let Some((_, stop, task)) = running.take() {
                    stop_task(stop, task).await;
                }
            }
            let same = running.as_ref().is_some_and(|(rw, _, t)| *rw == w && !t.is_finished());
            if !same {
                if let Some((_, stop, task)) = running.take() {
                    stop_task(stop, task).await;
                }
                match &w {
                    Want::Off(why) => {
                        let st = state(&dir);
                        if st.connected || st.note != *why {
                            set_state(&dir, &State { connected: false, url: String::new(), since: now(), note: why.clone(), pid: std::process::id() });
                        }
                    }
                    _ => {
                        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
                        let (r, w2, d) = (remote.clone(), w.clone(), dir.clone());
                        let key = device_key(&core, std::mem::take(&mut fresh_key));
                        let c = core.clone();
                        let task = tokio::spawn(async move {
                            let mut wait = 2u64;
                            loop {
                                let started = std::time::Instant::now();
                                let res = match &w2 {
                                    // The licence as it is now: renewed since, the old one is refused.
                                    Want::Relay(url) => relay(r.clone(), url.clone(), key.clone(), c.engine.mcp_licence_token(), stop_rx.clone()).await,
                                    Want::Tunnel(url, port) => tunnel(r.clone(), url.clone(), *port, stop_rx.clone()).await,
                                    Want::Off(_) => return,
                                };
                                if *stop_rx.borrow() {
                                    return;
                                }
                                let note = res.err().unwrap_or_else(|| "disconnected".into());
                                log::warn!("remote MCP: {note}; trying again in {wait} s");
                                set_state(&d, &State { connected: false, url: String::new(), since: now(), note, pid: std::process::id() });
                                if started.elapsed() > Duration::from_secs(120) {
                                    wait = 2;
                                }
                                // Asleep before trying again: a stop ends it at once, not after the wait.
                                let mut stop = stop_rx.clone();
                                tokio::select! {
                                    _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
                                    _ = stop.wait_for(|s| *s) => return,
                                }
                                wait = (wait * 2).min(60);
                            }
                        });
                        running = Some((w, stop_tx, task));
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

// ---- The CLI's requests, through the control port (`__remote`) ----

/// `remote approve | waiting | clients | revoke`, run in the process that runs the remote MCP.
pub fn control(args: &Value, core: Option<Arc<crate::core::Core>>) -> Value {
    let active = ACTIVE.lock().unwrap().clone();
    let action = args["action"].as_str().unwrap_or("");
    // Clients and revocations work on the stored accesses even when the remote MCP is off.
    let with_auth = |f: &dyn Fn(&mut Auth) -> Value| -> Value {
        let failed = |e: String| json!({ "error": format!("{} ({e})", i18n::t("This couldn't be saved on this computer, so it isn't done for good: try again. To close the remote address at once: mosaik-mcp remote off")) });
        if let Some(r) = &active {
            return r.revoke(f).unwrap_or_else(failed);
        }
        let Some(core) = &core else { return json!({ "error": "the engine isn't running here" }) };
        let saved = core.engine.mcp_state("remote.oauth").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let base = state_base(&state(&core.dir));
        let mut a = Auth::new(saved, &base);
        let v = f(&mut a);
        save_auth(core, &a).map(|()| v).unwrap_or_else(failed)
    };
    match action {
        "clients" => match &active {
            Some(r) => r.auth.lock().unwrap().list(now()),
            None => with_auth(&|a| a.list(now())),
        },
        "revoke" => {
            let who = args["client"].as_str().unwrap_or("").to_string();
            with_auth(&|a| json!({ "revoked": a.revoke_client(&who, now()) }))
        }
        "waiting" | "approve" | "deny" => {
            let Some(r) = active else { return json!({ "error": "not_running" }) };
            let mut a = r.auth.lock().unwrap();
            if action == "waiting" {
                let list: Vec<Value> = a.waiting(now()).iter().map(|p| json!({ "code": p.code6, "client": p.client_name, "redirect_uri": p.redirect_uri, "access": p.choice.as_ref().map(access_words), "choice": p.choice })).collect();
                return json!({ "waiting": list });
            }
            let narrower = serde_json::from_value::<Choice>(args["choice"].clone()).ok().filter(|c| !c.profile.is_empty());
            match a.approve(args["code"].as_str().unwrap_or(""), narrower, action == "approve", now()) {
                Ok(p) => json!({ "ok": true, "client": p.client_name, "access": p.choice.as_ref().map(Choice::describe) }),
                Err(e) => json!({ "error": e }),
            }
        }
        _ => json!({ "error": "unknown action" }),
    }
}

fn state_base(s: &State) -> String {
    s.url.strip_suffix("/mcp").unwrap_or("https://unset.invalid").to_string()
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn a_stop_ends_a_sleeping_connection_at_once() {
        let (tx, rx) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(async move {
            let mut stop = rx.clone();
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
                _ = stop.wait_for(|s| *s) => {}
            }
        });
        tokio::task::yield_now().await;
        let t0 = std::time::Instant::now();
        super::stop_task(tx, task).await;
        assert!(t0.elapsed() < std::time::Duration::from_secs(2), "not after the minute of waiting");
    }

    use super::*;

    #[test]
    fn frames_round_trip() {
        let f = frame(REQ_BODY, 0x01020304, b"abc");
        assert_eq!(f[..5], [2, 1, 2, 3, 4]);
        assert_eq!(unframe(&f), Some((REQ_BODY, 0x01020304, &b"abc"[..])));
        assert_eq!(unframe(&[1, 0, 0]), None);
    }

    #[test]
    fn the_address_comes_from_the_key() {
        let k = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let id = relay_id(&k.verifying_key().to_bytes());
        // The same id as the relay's (server/relay/test/relay-unit.mjs).
        assert_eq!(id, "3f7b9222f783e3786bfd4fd4d4f913bc");
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(id, relay_id(&ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]).verifying_key().to_bytes()));
        let m = sign_in_message(1700000000, "KEY", "lic");
        assert!(m.starts_with("mosaik-mcp-relay/1\n1700000000\nKEY\n") && m.len() == "mosaik-mcp-relay/1\n1700000000\nKEY\n".len() + 64);
    }

    #[test]
    fn addresses_and_headers() {
        assert_eq!(split_origin("https://r.example/u/abc"), ("https://r.example".into(), "/u/abc".into()));
        assert_eq!(split_origin("https://t.example"), ("https://t.example".into(), String::new()));
        assert_eq!(cookie_of("a=1; mosaik_auth=xyz; b=2", "mosaik_auth").as_deref(), Some("xyz"));
        assert_eq!(cookie_of("mosaik_auth2=xyz", "mosaik_auth"), None);
        assert_eq!(basic_auth(Some("Basic bWM6czNjcmV0")), Some(("mc".into(), "s3cret".into())));
        assert_eq!(basic_auth(Some("Bearer x")), None);
        assert_eq!(esc("<a href=\"x\">'"), "&lt;a href=&quot;x&quot;&gt;&#39;");
        assert_eq!(page_lang("de-CH,de;q=0.9,en;q=0.8"), Lang::De);
        assert_eq!(page_lang("ja,zh"), Lang::En);
    }

    #[test]
    fn pages_cant_be_framed() {
        let r = page(200, Lang::En, "t", "<p>x</p>");
        let csp = r.headers()["content-security-policy"].to_str().unwrap();
        assert!(csp.contains("frame-ancestors 'none'") && csp.contains("default-src 'none'") && csp.contains("form-action 'self'"));
    }
}
