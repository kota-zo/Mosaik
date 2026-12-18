//! The MCP over HTTP (streamable HTTP, at /mcp): for a server that keeps the accounts
//! connected, and the AI clients that speak to a URL with an Authorization header (n8n, coding agents…).
//!
//! Every request needs the access token, in its `Authorization: Bearer <token>` header only (never
//! in the URL, where proxies and logs keep it): whoever has it reads and sends the user's messages.
//! Off loopback it listens only with --insecure-public (no TLS here: a reverse proxy adds HTTPS).
//! The token: MOSAIK_MCP_TOKEN, else one made once and kept in the data folder (owner-only).

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use crate::server::Server;

/// The full access token (MOSAIK_MCP_TOKEN, or kept in the data folder as http_token) and the
/// read-only one (MOSAIK_MCP_READ_TOKEN, or http_token_read): search and read, nothing sent.
pub fn tokens(dir: &Path) -> Result<(String, String), String> {
    let (full, read) = (token(dir, "MOSAIK_MCP_TOKEN", "http_token")?, token(dir, "MOSAIK_MCP_READ_TOKEN", "http_token_read")?);
    // The same value for both would make the read-only token a full one.
    if same(&full, &read) {
        return Err("The full and the read-only access tokens are the same (MOSAIK_MCP_TOKEN, MOSAIK_MCP_READ_TOKEN or the files http_token, http_token_read): give each its own value.".into());
    }
    Ok((full, read))
}

/// Whether a token comes from the environment (then it is never printed: logs keep what is).
pub fn from_env(var: &str) -> bool {
    std::env::var(var).is_ok()
}

fn token(dir: &Path, var: &str, file: &str) -> Result<String, String> {
    if let Ok(t) = std::env::var(var) {
        if t.trim().len() >= 16 {
            return Ok(t.trim().to_string());
        }
        return Err(format!("{var} is too short: at least 16 characters."));
    }
    let path = dir.join(file);
    if let Ok(t) = std::fs::read_to_string(&path) {
        if t.trim().len() >= 16 {
            return Ok(t.trim().to_string());
        }
    }
    let mut b = [0u8; 24];
    getrandom::getrandom(&mut b).map_err(|e| e.to_string())?;
    let t: String = b.iter().map(|x| format!("{x:02x}")).collect();
    crate::fsx::write_private(&path, t.as_bytes()).map_err(|e| e.to_string())?;
    Ok(t)
}

/// Same length, same bytes, in a time that doesn't tell where they differ.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Whether a host name is this computer's loopback (the port, if any, left aside).
fn loopback_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    let name = if let Some(rest) = h.strip_prefix('[') {
        rest.split(']').next().unwrap_or("").to_string()
    } else {
        h.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(h.clone(), |(n, _)| n.to_string())
    };
    name == "localhost" || name == "::1" || name.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
}

/// The names the user allows besides loopback (MOSAIK_MCP_ALLOWED_HOSTS / _ORIGINS, comma-separated).
fn allowed_extra(var: &str) -> Vec<String> {
    std::env::var(var).unwrap_or_default().split(',').map(|x| x.trim().trim_end_matches('/').to_ascii_lowercase()).filter(|x| !x.is_empty()).collect()
}

/// Against DNS rebinding and pages in a browser: on loopback, the Host must be loopback; an
/// Origin (sent by browsers) must be a loopback page or one the user allowed. None: fine.
fn foreign(host: Option<&str>, origin: Option<&str>, on_loopback: bool) -> Option<&'static str> {
    if on_loopback {
        let ok = host.is_some_and(|h| loopback_host(h) || allowed_extra("MOSAIK_MCP_ALLOWED_HOSTS").contains(&h.trim().to_ascii_lowercase()));
        if !ok {
            return Some("this server answers only to localhost (Host header)");
        }
    }
    if let Some(o) = origin.map(|o| o.trim().trim_end_matches('/').to_ascii_lowercase()) {
        let page_host = o.strip_prefix("http://").or(o.strip_prefix("https://"));
        let ok = page_host.is_some_and(loopback_host) || allowed_extra("MOSAIK_MCP_ALLOWED_ORIGINS").contains(&o);
        if !ok && o != "null" {
            return Some("requests from web pages are refused (Origin header); allow one with MOSAIK_MCP_ALLOWED_ORIGINS");
        }
        if o == "null" {
            return Some("requests from web pages are refused (Origin: null)");
        }
    }
    None
}

/// A query parameter (`/mcp?tools=read`: the tools this client gets).
fn query(req: &Request<Incoming>, key: &str) -> String {
    req.uri().query().into_iter().flat_map(|q| q.split('&')).find_map(|kv| kv.strip_prefix(&format!("{key}=")).map(|v| v.replace("%2C", ",").replace("%2c", ","))).unwrap_or_default()
}

/// The token a request carries: its Authorization: Bearer header (a `?token=` in the URL is ignored).
fn given(req: &Request<Incoming>) -> Option<String> {
    bearer(req.headers().get(hyper::header::AUTHORIZATION).and_then(|v| v.to_str().ok()))
}

fn bearer(header: Option<&str>) -> Option<String> {
    // The scheme's name is case-insensitive (RFC 9110): "bearer <token>" too.
    let (scheme, token) = header?.trim().split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim().to_string()).filter(|t| !t.is_empty())
}

/// Whether mosaik-mcp may listen on `addr`: loopback always; any other address only when the
/// user says so (--insecure-public), since it speaks plain HTTP and the token travels in each request.
pub fn may_listen(addr: &SocketAddr, insecure_public: bool) -> Result<(), String> {
    if addr.ip().is_loopback() || insecure_public {
        return Ok(());
    }
    Err(format!(
        "not listening on {addr}: mosaik-mcp speaks plain HTTP (no TLS) and the access token travels in each request. \
Keep it on 127.0.0.1 and let a reverse proxy on this machine (Caddy, nginx) serve it over HTTPS; \
or, if that proxy or a private network carries it, add --insecure-public."
    ))
}

fn json_response(status: StatusCode, v: &serde_json::Value) -> Response<BoxBody<Bytes, Infallible>> {
    let mut r = Response::new(Full::new(Bytes::from(v.to_string())).boxed());
    *r.status_mut() = status;
    r.headers_mut().insert(hyper::header::CONTENT_TYPE, "application/json".parse().unwrap());
    r
}

/// The REST API: GET /v1/tools (the tools and their arguments), POST /v1/tools/<name> with the
/// arguments as a JSON object → `{ok, text, content}`.
async fn rest(server: &Server, req: Request<Incoming>) -> Response<BoxBody<Bytes, Infallible>> {
    let path = req.uri().path().trim_end_matches('/').to_string();
    if path == "/v1/tools" {
        let tools: Vec<serde_json::Value> = server.tools().into_iter().map(|t| serde_json::json!({ "name": t.name, "description": t.description, "arguments": t.input_schema })).collect();
        return json_response(StatusCode::OK, &serde_json::json!({ "tools": tools }));
    }
    if path == "/v1/openapi.json" {
        return json_response(StatusCode::OK, &crate::rest::openapi(&server.tools()));
    }
    if path == "/v1/connect-links" || path.starts_with("/v1/connect-links/") {
        return connect_links(server, req, &path).await;
    }
    if !path.starts_with("/v1/tools/") {
        return resource(server, req, &path).await;
    }
    let Some(name) = path.strip_prefix("/v1/tools/").map(str::to_string) else {
        return json_response(StatusCode::NOT_FOUND, &serde_json::json!({ "error": "GET /v1/tools, or POST /v1/tools/<name>" }));
    };
    if req.method() != hyper::Method::POST {
        return json_response(StatusCode::METHOD_NOT_ALLOWED, &serde_json::json!({ "error": "POST the arguments as a JSON object" }));
    }
    // JSON arguments: 8 MB, enough for any text; files go by path, or base64 to the file tools.
    let most = if matches!(name.as_str(), "send_file" | "voice_message" | "stories" | "call") { 140 << 20 } else { 8 << 20 };
    let body = match http_body_util::Limited::new(req.into_body(), most).collect().await {
        Ok(b) => b.to_bytes(),
        Err(_) => return json_response(StatusCode::PAYLOAD_TOO_LARGE, &serde_json::json!({ "error": "the body is too large or broken" })),
    };
    let args = if body.is_empty() { serde_json::Map::new() } else {
        match serde_json::from_slice::<serde_json::Value>(&body) {
            Ok(serde_json::Value::Object(o)) => o,
            _ => return json_response(StatusCode::BAD_REQUEST, &serde_json::json!({ "error": "the body must be a JSON object" })),
        }
    };
    let r = server.run_tool(&name, args).await;
    json_response(if r.is_error != Some(true) { StatusCode::OK } else { StatusCode::UNPROCESSABLE_ENTITY }, &rest_answer(&r))
}

/// A tool's result as REST gives it: the first text as `data` when it is JSON (else `text`),
/// the texts after it (a trial left, a pace note, a tip) in `notes`, and pictures in `images`.
fn rest_answer(r: &rmcp::model::CallToolResult) -> serde_json::Value {
    let texts: Vec<String> = r.content.iter().filter_map(|c| c.as_text().map(|t| t.text.clone())).collect();
    let images: Vec<serde_json::Value> = r.content.iter().filter_map(|c| c.as_image().map(|i| serde_json::json!({ "mime": i.mime_type, "base64": i.data }))).collect();
    let first = texts.first().cloned().unwrap_or_default();
    let data = serde_json::from_str::<serde_json::Value>(&first).ok();
    let mut out = serde_json::json!({ "ok": r.is_error != Some(true), "data": data });
    if data.is_none() {
        out["text"] = serde_json::json!(first);
    }
    if texts.len() > 1 {
        out["notes"] = serde_json::json!(texts[1..]);
    }
    if !images.is_empty() {
        out["images"] = serde_json::json!(images);
    }
    out
}

fn plain(status: StatusCode, text: &str) -> Response<BoxBody<Bytes, Infallible>> {
    let mut r = Response::new(Full::new(Bytes::from(text.to_string())).boxed());
    *r.status_mut() = status;
    r.headers_mut().insert(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8".parse().unwrap());
    r
}

type Mcp = StreamableHttpService<Server, LocalSessionManager>;

/// One server (and one MCP service, for its sessions) per access.
struct Accesses {
    dir: std::path::PathBuf,
    server: Server,
    config: StreamableHttpServerConfig,
    main: (String, String),
    /// The server's own tool profile (--tools): every token is narrowed to it.
    profile: Option<Vec<String>>,
    open: std::sync::Mutex<std::collections::HashMap<String, (Server, Mcp)>>,
}

impl Accesses {
    fn get(&self, token: &str, profile: &str) -> Option<(Server, Mcp)> {
        let tools = crate::access::profile(profile).ok()?;
        let grant = if same(token, &self.main.0) {
            crate::access::Grant::full("main")
        } else if same(token, &self.main.1) {
            crate::access::Grant::read("read")
        } else {
            crate::access::find(&self.dir, token)?
        };
        let grant = grant.narrowed(tools).narrowed(self.profile.clone());
        let key = format!("{}:{}:{}", grant.name, grant.hash, grant.tools.join(","));
        let mut open = self.open.lock().unwrap();
        // One entry per token and tool list: a client inventing tool lists can't grow it forever.
        if open.len() >= 256 && !open.contains_key(&key) {
            // One other entry goes (its client opens a new session), not everyone's.
            if let Some(k) = open.keys().find(|k| !k.starts_with("main:")).or(open.keys().next()).cloned() {
                open.remove(&k);
            }
        }
        // A token revoked or changed is looked up again each time: its old entry isn't reused.
        let entry = open.entry(key).or_insert_with(|| {
            // A token for incoming flows: every session of it handles incoming messages.
            let incoming = grant.incoming.then(|| grant.allow.clone());
            let s = self.server.with_grant(grant);
            // The MCP over HTTP: MCP Pro and up, or Free's trial runs (plans.rs).
            let s2 = s.via(crate::plans::Via::HttpMcp);
            let factory = move || Ok(match &incoming {
                Some(a) => s2.session().triggered(a.clone()),
                None => s2.session(),
            });
            (s, StreamableHttpService::new(factory, Arc::new(LocalSessionManager::default()), self.config.clone()))
        });
        Some(entry.clone())
    }
}

/// What a REST call started by an incoming message may do beyond replying (None: no incoming
/// message behind it). A token made for incoming flows sets the most; the header narrows.
fn incoming_allow(grant: Option<&crate::access::Grant>, said: bool, asked: Option<Vec<String>>) -> Option<Vec<String>> {
    match grant.filter(|g| g.incoming) {
        Some(g) => Some(match asked {
            Some(a) => a.into_iter().filter(|x| g.allow.contains(x)).collect(),
            None => g.allow.clone(),
        }),
        None if said => Some(asked.unwrap_or_default()),
        None => None,
    }
}

pub async fn run(server: Server, dir: std::path::PathBuf, addr: SocketAddr, token: String, read_token: String, profile: Option<Vec<String>>) -> Result<(), String> {
    let mut config = StreamableHttpServerConfig::default();
    if !addr.ip().is_loopback() {
        // Reached by its public name: the token guards it, not the Host header.
        config = config.disable_allowed_hosts();
    }
    let accesses = Arc::new(Accesses { dir, server, config, main: (token, read_token), profile, open: Default::default() });
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| format!("can't listen on {addr}: {e}"))?;
    if !addr.ip().is_loopback() {
        eprintln!("{}", crate::i18n::tf("mosaik-mcp: listening on {} without TLS: put it behind HTTPS (Caddy, nginx) before reaching it over the internet, since the token travels with every request.", &[&addr.to_string()]));
    }
    // Connections that never send a request, or too many at once, can't hold the server.
    let slots = Arc::new(tokio::sync::Semaphore::new(256));
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else { return Ok(()) };
        let (stream, _) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                log::warn!("http accept: {e}");
                continue;
            }
        };
        let accesses = accesses.clone();
        let loopback = addr.ip().is_loopback();
        tokio::spawn(async move {
            let _slot = slot;
            let handler = hyper::service::service_fn(move |req: Request<Incoming>| {
                let accesses = accesses.clone();
                async move {
                    let path = req.uri().path().to_string();
                    let header = |h: hyper::header::HeaderName| req.headers().get(h).and_then(|v| v.to_str().ok()).map(str::to_string);
                    // The connection page calls itself: its own origin is the server's.
                    let page_call = path.starts_with("/connect/");
                    let origin = header(hyper::header::ORIGIN).filter(|o| !(page_call && same_origin(o, header(hyper::header::HOST).as_deref())));
                    if let Some(why) = foreign(header(hyper::header::HOST).as_deref(), origin.as_deref(), loopback) {
                        return Ok(plain(StatusCode::FORBIDDEN, &format!("refused: {why}\n")));
                    }
                    if let Some(rest) = path.strip_prefix("/connect/") {
                        return Ok(connect_page(&accesses.server, accesses.dir.clone(), rest.to_string(), req).await);
                    }
                    if path == "/" || path == "/health" {
                        return Ok::<_, Infallible>(plain(StatusCode::OK, "mosaik-mcp: the MCP is at /mcp (Authorization: Bearer <token>).\n"));
                    }
                    let mcp = path == "/mcp" || path == "/mcp/";
                    if !mcp && !path.starts_with("/v1/") {
                        return Ok(plain(StatusCode::NOT_FOUND, "not found: the MCP is at /mcp, the REST API at /v1/tools\n"));
                    }
                    let Some((server, service)) = given(&req).and_then(|t| accesses.get(&t, &query(&req, "tools"))) else {
                        let mut r = plain(StatusCode::UNAUTHORIZED, "the access token is missing, wrong or revoked\n");
                        r.headers_mut().insert(hyper::header::WWW_AUTHENTICATE, "Bearer".parse().unwrap());
                        return Ok(r);
                    };
                    if !mcp {
                        // A flow started by a message that came in (n8n's webhook…): it can't call,
                        // broadcast or delete, and does beyond replying only what is allowed. A
                        // token made for such flows is always one; a header can only narrow it.
                        let header = |h: &str| req.headers().get(h).and_then(|v| v.to_str().ok()).map(str::to_string);
                        let said = header("x-mosaik-trigger").is_some_and(|v| v.eq_ignore_ascii_case("incoming"));
                        let asked: Option<Vec<String>> = header("x-mosaik-allow").map(|v| v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect());
                        // The REST API and webhook flows: MCP Agent, or Free's trial runs.
                        let server = server.via(crate::plans::Via::Rest);
                        if let Some(allow) = incoming_allow(server.grant(), said, asked) {
                            return Ok(rest(&server.triggered(allow), req).await);
                        }
                        return Ok(rest(&server, req).await);
                    }
                    Ok(service.handle(req).await)
                }
            });
            let io = hyper_util::rt::TokioIo::new(stream);
            let conn = hyper::server::conn::http1::Builder::new()
                .timer(hyper_util::rt::TokioTimer::new())
                .header_read_timeout(std::time::Duration::from_secs(30))
                .serve_connection(io, handler);
            if let Err(e) = conn.await {
                log::debug!("http connection: {e}");
            }
        });
    }
}

/// Only the connection page (connect.rs), for signing in from a browser rather than the terminal
/// or the chat (`login --web`, login_start {web}): on 127.0.0.1, or on every interface for a
/// phone on the same Wi-Fi. The link's token, single-use and short-lived, is the only key.
pub async fn serve_page(server: Server, dir: std::path::PathBuf, listener: tokio::net::TcpListener) {
    let loopback = listener.local_addr().map(|a| a.ip().is_loopback()).unwrap_or(true);
    let ctx = Arc::new((server, dir));
    let slots = Arc::new(tokio::sync::Semaphore::new(64));
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else { return };
        let Ok((stream, _)) = listener.accept().await else { continue };
        let ctx = ctx.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let handler = hyper::service::service_fn(move |req: Request<Incoming>| {
                let ctx = ctx.clone();
                async move {
                    let path = req.uri().path().to_string();
                    let header = |h: hyper::header::HeaderName| req.headers().get(h).and_then(|v| v.to_str().ok()).map(str::to_string);
                    let host = header(hyper::header::HOST);
                    let origin = header(hyper::header::ORIGIN).filter(|o| !same_origin(o, host.as_deref()));
                    if let Some(why) = foreign(host.as_deref(), origin.as_deref(), loopback) {
                        return Ok::<_, Infallible>(plain(StatusCode::FORBIDDEN, &format!("refused: {why}\n")));
                    }
                    match path.strip_prefix("/connect/") {
                        Some(rest) => Ok(connect_page(&ctx.0, ctx.1.clone(), rest.to_string(), req).await),
                        None => Ok(plain(StatusCode::NOT_FOUND, "not found\n")),
                    }
                }
            });
            let io = hyper_util::rt::TokioIo::new(stream);
            let conn = hyper::server::conn::http1::Builder::new()
                .timer(hyper_util::rt::TokioTimer::new())
                .header_read_timeout(std::time::Duration::from_secs(30))
                .serve_connection(io, handler);
            let _ = conn.await;
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rebinding_and_pages_refused() {
        use super::foreign;
        assert!(foreign(Some("127.0.0.1:8765"), None, true).is_none());
        assert!(foreign(Some("localhost:8765"), None, true).is_none());
        assert!(foreign(Some("[::1]:8765"), None, true).is_none());
        assert!(foreign(Some("evil.example:8765"), None, true).is_some());
        assert!(foreign(Some("127.0.0.1.evil.example"), None, true).is_some());
        assert!(foreign(None, None, true).is_some());
        assert!(foreign(Some("localhost:8765"), Some("http://localhost:6274"), true).is_none());
        assert!(foreign(Some("localhost:8765"), Some("https://evil.example"), true).is_some());
        assert!(foreign(Some("localhost:8765"), Some("null"), true).is_some());
        // A server reached by its name: the token guards it, but pages are still refused.
        assert!(foreign(Some("mcp.example.org"), None, false).is_none());
        assert!(foreign(Some("mcp.example.org"), Some("https://evil.example"), false).is_some());
    }

    #[test]
    fn token_in_the_header_only() {
        assert_eq!(super::bearer(Some("Bearer abc")).as_deref(), Some("abc"));
        assert_eq!(super::bearer(Some("bearer abc")).as_deref(), Some("abc"));
        assert_eq!(super::bearer(Some("Bearer  ")), None);
        assert_eq!(super::bearer(Some("Basic abc")), None);
        assert_eq!(super::bearer(None), None);
    }

    #[test]
    fn off_loopback_only_when_asked() {
        let local: std::net::SocketAddr = "127.0.0.1:8765".parse().unwrap();
        let v6: std::net::SocketAddr = "[::1]:8765".parse().unwrap();
        let public: std::net::SocketAddr = "0.0.0.0:8765".parse().unwrap();
        assert!(super::may_listen(&local, false).is_ok());
        assert!(super::may_listen(&v6, false).is_ok());
        assert!(super::may_listen(&public, false).is_err());
        assert!(super::may_listen(&public, true).is_ok());
    }

    #[test]
    fn rest_keeps_data_notes_and_pictures_apart() {
        use rmcp::model::{CallToolResult, ContentBlock as Content};
        let r = CallToolResult::success(vec![Content::text(r#"{"state":"accepted"}"#), Content::text("Free trial: 13 of 15 sends left."), Content::image("AAAA", "image/png")]);
        let v = super::rest_answer(&r);
        assert_eq!(v["data"]["state"], "accepted");
        assert_eq!(v["notes"][0], "Free trial: 13 of 15 sends left.");
        assert_eq!(v["images"][0]["mime"], "image/png");
        assert!(v["text"].is_null());
        let v = super::rest_answer(&CallToolResult::error(vec![Content::text("No chat \"x\".")]));
        assert_eq!((v["ok"].clone(), v["text"].clone()), (serde_json::json!(false), serde_json::json!("No chat \"x\".")));
    }

    #[test]
    fn incoming_tokens_cant_be_widened() {
        use super::incoming_allow;
        let g = crate::access::Grant { name: "n8n".into(), incoming: true, allow: vec!["files".into()], ..Default::default() };
        // The header forgotten: still an incoming flow, with the token's allowance.
        assert_eq!(incoming_allow(Some(&g), false, None), Some(vec!["files".into()]));
        // The header asks for more: only what the token allows.
        assert_eq!(incoming_allow(Some(&g), true, Some(vec!["files".into(), "post".into()])), Some(vec!["files".into()]));
        // An ordinary token: as its header says.
        let o = crate::access::Grant { name: "x".into(), ..Default::default() };
        assert_eq!(incoming_allow(Some(&o), false, None), None);
        assert_eq!(incoming_allow(Some(&o), true, Some(vec!["post".into()])), Some(vec!["post".into()]));
    }

    #[test]
    fn same_token() {
        assert!(super::same("abc", "abc"));
        assert!(!super::same("abc", "abd"));
        assert!(!super::same("abc", "ab"));
    }
}


/// A route of the REST API by resources (rest.rs): its arguments from the path, the query and the
/// JSON body, an Idempotency-Key honoured.
async fn resource(server: &Server, req: Request<Incoming>, path: &str) -> Response<BoxBody<Bytes, Infallible>> {
    use crate::rest;
    let reply = |(status, body): (StatusCode, serde_json::Value)| json_response(status, &body);
    let method = req.method().as_str().to_string();
    let (route, args) = match rest::find(&method, path) {
        Ok(x) => x,
        Err(true) => return reply(rest::error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", &format!("{method} isn't a method of {path}: see /v1/openapi.json"), None)),
        Err(false) => return reply(rest::error(StatusCode::NOT_FOUND, "not_found", &format!("No route {path}: see /v1/openapi.json"), None)),
    };
    let query = req.uri().query().unwrap_or("").to_string();
    // A key that isn't plain text is refused, never taken for no key (it would run unprotected).
    let key = match req.headers().get("idempotency-key").map(|v| v.to_str()) {
        Some(Ok(k)) => Some(k.to_string()),
        Some(Err(_)) => return reply(rest::error(StatusCode::BAD_REQUEST, "invalid_request", "Idempotency-Key: printable ASCII only.", None)),
        None => None,
    };
    let token_hint: String = given(&req).map(|t| <sha2::Sha256 as sha2::Digest>::digest(t.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()).unwrap_or_default();
    let most = if matches!(route.tool, "send_file" | "call") { 140 << 20 } else { 8 << 20 };
    let bytes = match http_body_util::Limited::new(req.into_body(), most).collect().await {
        Ok(b) => b.to_bytes(),
        Err(_) => return reply(rest::error(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "The body is too large or broken.", None)),
    };
    let body = if !route.body || bytes.is_empty() {
        None
    } else {
        match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(serde_json::Value::Object(o)) => Some(o),
            _ => return reply(rest::error(StatusCode::BAD_REQUEST, "invalid_request", "The body must be a JSON object.", None)),
        }
    };
    let dir = server.data_dir();
    let idem = match key.filter(|_| method != "GET") {
        Some(k) => match rest::idem_begin(&dir, &token_hint, &k, &method, &format!("{path}?{query}"), &bytes) {
            rest::Idem::Run(id) => Some(id),
            rest::Idem::Replay(status, body) => {
                let mut r = json_response(status, &body);
                r.headers_mut().insert("idempotent-replayed", "true".parse().unwrap());
                return r;
            }
            rest::Idem::Refuse(status, body) => return json_response(status, &body),
        },
        None => None,
    };
    // Dropped before its end (the client went away): the key is kept as "outcome unknown", never stuck.
    struct Abandon(Option<(std::path::PathBuf, String)>);
    impl Drop for Abandon {
        fn drop(&mut self) {
            if let Some((d, id)) = self.0.take() {
                rest::idem_abandon(&d, &id);
            }
        }
    }
    let mut guard = Abandon(idem.clone().map(|id| (dir.clone(), id)));
    let (status, out) = rest::run(server, route, args, &query, body).await;
    guard.0 = None;
    if let Some(id) = idem {
        rest::idem_end(&dir, &id, status, &out);
    }
    json_response(status, &out)
}

/// Whether a page's Origin is this server itself (scheme aside).
fn same_origin(origin: &str, host: Option<&str>) -> bool {
    let o = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    let o = o.strip_prefix("http://").or(o.strip_prefix("https://")).unwrap_or("");
    host.is_some_and(|h| !o.is_empty() && o == h.trim().to_ascii_lowercase())
}

/// The connection page and its calls (connect.rs): the link's token is the only credential.
async fn connect_page(server: &Server, dir: std::path::PathBuf, rest: String, req: Request<Incoming>) -> Response<BoxBody<Bytes, Infallible>> {
    let method = req.method().as_str().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let lang = req.headers().get(hyper::header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let body = if method == "POST" {
        match http_body_util::Limited::new(req.into_body(), 64 << 10).collect().await {
            Ok(b) => serde_json::from_slice::<serde_json::Value>(&b.to_bytes()).ok().and_then(|v| v.as_object().cloned()),
            Err(_) => None,
        }
    } else {
        None
    };
    let mut r = match crate::connect::handle(server, dir, &rest, &method, &query, body, &lang).await {
        crate::connect::Reply::Html(page) => {
            let nonce = page.split("<script nonce=\"").nth(1).and_then(|s| s.split('"').next()).unwrap_or("").to_string();
            let mut r = Response::new(Full::new(Bytes::from(page)).boxed());
            r.headers_mut().insert(hyper::header::CONTENT_TYPE, "text/html; charset=utf-8".parse().unwrap());
            let csp = format!("default-src 'none'; script-src 'nonce-{nonce}'; style-src 'unsafe-inline'; img-src data:; connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'");
            r.headers_mut().insert(hyper::header::CONTENT_SECURITY_POLICY, csp.parse().unwrap());
            r
        }
        crate::connect::Reply::Json(status, v) => json_response(StatusCode::from_u16(status).unwrap_or(StatusCode::OK), &v),
    };
    let h = r.headers_mut();
    // The token is in the address: never sent on, never kept, never framed.
    h.insert(hyper::header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    h.insert(hyper::header::CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert(hyper::header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(hyper::header::X_FRAME_OPTIONS, "DENY".parse().unwrap());
    h.insert("x-robots-tag", "noindex, nofollow".parse().unwrap());
    r
}

/// POST /v1/connect-links {network, minutes, label} → {url, id, expires}; GET lists them;
/// DELETE /v1/connect-links/{id}. A token that may sign in (login_start), on MCP Pro or Agent.
async fn connect_links(server: &Server, req: Request<Incoming>, path: &str) -> Response<BoxBody<Bytes, Infallible>> {
    use crate::rest::error;
    let reply = |(status, body): (StatusCode, serde_json::Value)| json_response(status, &body);
    if !server.tools().iter().any(|t| t.name == "login_start") {
        return reply(error(StatusCode::FORBIDDEN, "forbidden", "This token can't connect accounts.", None));
    }
    let dir = server.data_dir();
    let method = req.method().clone();
    if let Some(id) = path.strip_prefix("/v1/connect-links/") {
        if method != hyper::Method::DELETE {
            return reply(error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "DELETE /v1/connect-links/{id}", None));
        }
        return if crate::connect::revoke_now(server, &dir, id).await { json_response(StatusCode::OK, &serde_json::json!({ "data": { "revoked": id } })) } else { reply(error(StatusCode::NOT_FOUND, "not_found", "No such link.", None)) };
    }
    if method == hyper::Method::GET {
        return json_response(StatusCode::OK, &serde_json::json!({ "data": { "links": crate::connect::list(&dir) } }));
    }
    if method != hyper::Method::POST {
        return reply(error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "GET or POST /v1/connect-links", None));
    }
    let header = |h: &str| req.headers().get(h).and_then(|v| v.to_str().ok()).map(str::to_string);
    let host = header("host").unwrap_or_else(|| "127.0.0.1:8765".into());
    let scheme = if header("x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https")) { "https" } else { "http" };
    let body = match http_body_util::Limited::new(req.into_body(), 64 << 10).collect().await {
        Ok(b) => b.to_bytes(),
        Err(_) => return reply(error(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "The body is too large.", None)),
    };
    let args = if body.is_empty() { serde_json::Value::Object(Default::default()) } else {
        match serde_json::from_slice::<serde_json::Value>(&body) {
            Ok(v @ serde_json::Value::Object(_)) => v,
            _ => return reply(error(StatusCode::BAD_REQUEST, "invalid_request", "The body must be a JSON object.", None)),
        }
    };
    if !server.paid().await {
        return reply(error(StatusCode::PAYMENT_REQUIRED, "plan_required", "Connection links need MCP Pro or MCP Agent (7 days free): mosaik-mcp upgrade. On Free, connect accounts with mosaik-mcp login.", None));
    }
    let network = args["network"].as_str().filter(|n| !n.is_empty());
    let minutes = args["minutes"].as_u64().unwrap_or(30);
    match crate::connect::create(&dir, network, minutes, args["label"].as_str().unwrap_or("")) {
        Ok((token, link)) => json_response(StatusCode::CREATED, &serde_json::json!({ "data": {
            "id": link.id, "url": format!("{scheme}://{host}/connect/{token}"), "network": link.network,
            "expires": crate::text::time(link.expires), "expires_ms": link.expires,
        } })),
        Err(e) => reply(error(StatusCode::BAD_REQUEST, "invalid_request", &e, None)),
    }
}
