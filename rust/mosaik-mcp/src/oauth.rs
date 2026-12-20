//! The remote MCP's authorization server, on the user's computer (remote.rs serves it over the
//! relay or the user's own tunnel). It alone issues, checks and revokes tokens: the relay carries
//! bytes and can't make one. The MCP authorization spec, as clients implement it:
//!
//! - discovery: Protected Resource Metadata (RFC 9728) and Authorization Server Metadata (RFC 8414);
//! - clients register themselves (RFC 7591): their redirect URIs, https only (http for loopback),
//!   matched exactly afterwards; nothing redirects anywhere else (no open redirect);
//! - authorization code with PKCE S256 only (no `plain`, no implicit flow), `state` passed back,
//!   `iss` added (RFC 9207); codes are single-use and live 60 s; a code used twice revokes what
//!   it gave;
//! - resource indicators (RFC 8707): a token is for this server's /mcp only;
//! - access tokens live 1 hour; refresh tokens 30 days, rotated at each use; an old refresh token
//!   used again revokes its whole family (it was copied);
//! - revocation (RFC 7009).
//!
//! The user grants access ON THIS COMPUTER: the browser page shows a 6-digit code that only
//! `mosaik-mcp remote approve <code>` (run here) accepts. A click on the page grants nothing, so
//! whoever learns the URL can't get a token.
//!
//! Tokens are kept as SHA-256 hashes in the engine's encrypted database (remote.rs); codes and
//! pending requests only in memory.

use std::collections::HashMap;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::access::Grant;

pub const ACCESS_TTL: i64 = 3_600_000;
pub const REFRESH_TTL: i64 = 30 * 86_400_000;
/// However often it is refreshed, an access ends 180 days after the user approved it.
pub const ACCESS_LIFE: i64 = 180 * 86_400_000;
pub const CODE_TTL: i64 = 60_000;
pub const PENDING_TTL: i64 = 600_000;
const MAX_CLIENTS: usize = 100;
const MAX_PENDING: usize = 20;
const REGISTRATIONS_PER_HOUR: usize = 20;

fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    getrandom::getrandom(&mut b).expect("system randomness");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hash(s: &str) -> String {
    crate::access::hash(s)
}

/// Constant time, whatever the lengths.
pub fn same(a: &str, b: &str) -> bool {
    let (ha, hb) = (Sha256::digest(a.as_bytes()), Sha256::digest(b.as_bytes()));
    ha.iter().zip(hb.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---- URLs and forms ----

/// `application/x-www-form-urlencoded` (also a query string).
pub fn form(s: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for kv in s.split('&').filter(|kv| !kv.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        // A parameter given twice is refused by the callers (RFC 6749 3.1): kept as "\0".
        let (k, v) = (decode(k), decode(v));
        if out.contains_key(&k) {
            out.insert(k, "\0".to_string());
        } else {
            out.insert(k, v);
        }
    }
    out
}

pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn encode(s: &str) -> String {
    s.bytes().map(|c| if c.is_ascii_alphanumeric() || b"-._~".contains(&c) { (c as char).to_string() } else { format!("%{c:02X}") }).collect()
}

/// `uri` with these parameters added to its query.
pub fn with_params(uri: &str, params: &[(&str, &str)]) -> String {
    let q: Vec<String> = params.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect();
    format!("{uri}{}{}", if uri.contains('?') { "&" } else { "?" }, q.join("&"))
}

/// A redirect URI a client may register: https, or http to this computer's loopback; no
/// fragment, no user name, nothing odd.
pub fn redirect_ok(uri: &str) -> bool {
    if uri.len() > 2000 || uri.chars().any(|c| c.is_control() || c.is_whitespace()) || uri.contains('#') || uri.contains('\\') {
        return false;
    }
    let (https, rest) = if let Some(r) = uri.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = uri.strip_prefix("http://") {
        (false, r)
    } else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        format!("[{}]", v6.split(']').next().unwrap_or(""))
    } else {
        authority.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(authority, |(h, _)| h).to_ascii_lowercase()
    };
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') && host.len() == 1 {
        return false;
    }
    https || matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]")
}

/// PKCE S256: BASE64URL(SHA-256(verifier)) == challenge, the verifier as RFC 7636 says.
pub fn pkce_ok(verifier: &str, challenge: &str) -> bool {
    let shape = (43..=128).contains(&verifier.len()) && verifier.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c));
    let computed = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    shape && same(&computed, challenge)
}

fn challenge_shape(c: &str) -> bool {
    (43..=128).contains(&c.len()) && c.bytes().all(|x| x.is_ascii_alphanumeric() || x == b'-' || x == b'_')
}

// ---- What the user grants ----

/// What a client may do: one of `token create`'s profiles, maybe narrowed to some networks,
/// chats or tools.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Choice {
    /// read, reply, chat, calls or full.
    pub profile: String,
    #[serde(default)]
    pub networks: Vec<String>,
    #[serde(default)]
    pub chats: Vec<String>,
    #[serde(default)]
    pub tools: Vec<String>,
}

pub const PROFILES: [&str; 5] = ["read", "reply", "chat", "calls", "full"];

impl Choice {
    pub fn grant(&self, name: &str) -> Grant {
        // An unknown profile gives the least (read), never everything.
        let mut g = if matches!(self.profile.as_str(), "full" | "reply" | "chat" | "calls") { Grant::full(name) } else { Grant::read(name) };
        // An app in the cloud never names files of this computer.
        g.files = false;
        if matches!(self.profile.as_str(), "reply" | "chat" | "calls") {
            g = g.narrowed(crate::access::profile(&self.profile).ok().flatten());
        }
        if !self.tools.is_empty() {
            g = g.narrowed(Some(self.tools.clone()));
        }
        g.networks = self.networks.clone();
        g.chats = self.chats.clone();
        g
    }

    /// In a few words, for the CLI and the page.
    pub fn describe(&self) -> String {
        let mut s = self.profile.clone();
        if !self.networks.is_empty() {
            s.push_str(&format!(", networks: {}", self.networks.join(", ")));
        }
        if !self.chats.is_empty() {
            s.push_str(&format!(", chats: {}", self.chats.join(", ")));
        }
        if !self.tools.is_empty() {
            s.push_str(&format!(", tools: {}", self.tools.join(", ")));
        }
        s
    }
}

// ---- Kept ----

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    /// For clients that registered with a secret (client_secret_post / _basic): its hash.
    #[serde(default)]
    pub secret_hash: Option<String>,
    pub created: i64,
}

/// What one authorization gave: its current refresh token, its access tokens, and the refresh
/// tokens it had before (an old one coming back revokes the family).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Family {
    pub id: String,
    pub client_id: String,
    pub client_name: String,
    pub choice: Choice,
    pub resource: String,
    pub created: i64,
    #[serde(default)]
    pub used: i64,
    pub refresh: String,
    pub refresh_exp: i64,
    #[serde(default)]
    pub old: Vec<String>,
    #[serde(default)]
    pub access: Vec<(String, i64)>,
    #[serde(default)]
    pub revoked: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Saved {
    #[serde(default)]
    pub clients: Vec<Client>,
    #[serde(default)]
    pub families: Vec<Family>,
}

// ---- In memory ----

#[derive(Clone, Debug)]
pub struct Pending {
    pub id: String,
    pub csrf: String,
    /// The secret of the browser that started it (a cookie).
    pub browser: String,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub state: Option<String>,
    pub challenge: String,
    pub resource: String,
    pub created: i64,
    pub choice: Option<Choice>,
    /// Shown in the browser, typed on this computer.
    pub code6: Option<String>,
    pub approved: bool,
    pub denied: bool,
}

#[derive(Clone, Debug)]
struct Code {
    hash: String,
    client_id: String,
    redirect_uri: String,
    challenge: String,
    resource: String,
    choice: Choice,
    client_name: String,
    exp: i64,
    used: bool,
    family: Option<String>,
}

/// Where /authorize goes on.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// Shown on a page: the client or its redirect URI can't be trusted, so nothing redirects.
    Page(String),
    /// Back to the client's (registered) redirect URI with an error.
    Redirect(String),
}

/// What the waiting page shows.
#[derive(Debug, PartialEq)]
pub enum Wait {
    /// Still waiting for `remote approve` on the computer.
    Code(String),
    /// Done: to the client's redirect URI (with the code, or an error).
    Go(String),
    Gone(String),
}

pub struct Auth {
    pub saved: Saved,
    pending: Vec<Pending>,
    codes: Vec<Code>,
    registrations: Vec<i64>,
    /// This server's address (issuer) and its MCP resource.
    pub issuer: String,
    pub resource: String,
}

/// An OAuth error answer: status and JSON body.
pub type Problem = (u16, Value);

fn problem(status: u16, error: &str, desc: &str) -> Problem {
    (status, json!({ "error": error, "error_description": desc }))
}

impl Auth {
    pub fn new(saved: Saved, issuer: &str) -> Auth {
        let issuer = issuer.trim_end_matches('/').to_string();
        Auth { saved, pending: vec![], codes: vec![], registrations: vec![], resource: format!("{issuer}/mcp"), issuer }
    }

    /// A new address (a new relay key or tunnel): earlier tokens were for the old one.
    pub fn set_issuer(&mut self, issuer: &str) {
        self.issuer = issuer.trim_end_matches('/').to_string();
        self.resource = format!("{}/mcp", self.issuer);
    }

    fn prune(&mut self, now: i64) {
        self.pending.retain(|p| now - p.created < PENDING_TTL);
        self.codes.retain(|c| now < c.exp + 10 * CODE_TTL);
        self.registrations.retain(|t| now - t < 3_600_000);
        // Families: a revoked one kept a week (for `remote clients`), an expired one dropped.
        self.saved.families.retain(|f| if f.revoked.is_some() { now - f.used.max(f.created) < 7 * 86_400_000 } else { now < f.refresh_exp });
        for f in &mut self.saved.families {
            f.access.retain(|(_, exp)| now < *exp);
            if f.old.len() > 50 {
                f.old.drain(..f.old.len() - 50);
            }
        }
        // Clients that never got a token, after a day.
        let fams = &self.saved.families;
        self.saved.clients.retain(|c| now - c.created < 86_400_000 || fams.iter().any(|f| f.client_id == c.id));
    }

    // ---- Discovery ----

    pub fn resource_metadata(&self) -> Value {
        json!({
            "resource": self.resource,
            "authorization_servers": [self.issuer],
            "bearer_methods_supported": ["header"],
            "scopes_supported": ["mosaik"],
            "resource_name": "Mosaik (your messaging accounts)",
        })
    }

    pub fn server_metadata(&self) -> Value {
        let i = &self.issuer;
        json!({
            "issuer": i,
            "authorization_endpoint": format!("{i}/authorize"),
            "token_endpoint": format!("{i}/token"),
            "registration_endpoint": format!("{i}/register"),
            "revocation_endpoint": format!("{i}/revoke"),
            "response_types_supported": ["code"],
            "response_modes_supported": ["query"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
            "revocation_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
            "scopes_supported": ["mosaik"],
            "authorization_response_iss_parameter_supported": true,
        })
    }

    // ---- Registration (RFC 7591) ----

    pub fn register(&mut self, body: &Value, now: i64) -> Result<Value, Problem> {
        self.prune(now);
        if self.registrations.len() >= REGISTRATIONS_PER_HOUR {
            return Err(problem(429, "invalid_client_metadata", "too many registrations this hour"));
        }
        if self.saved.clients.len() >= MAX_CLIENTS {
            return Err(problem(429, "invalid_client_metadata", "too many clients: revoke some with `mosaik-mcp remote revoke`"));
        }
        let uris: Vec<String> = body["redirect_uris"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if uris.is_empty() || uris.len() > 10 || body["redirect_uris"].as_array().map_or(0, Vec::len) != uris.len() {
            return Err(problem(400, "invalid_redirect_uri", "redirect_uris: 1 to 10 URIs"));
        }
        if let Some(bad) = uris.iter().find(|u| !redirect_ok(u)) {
            return Err(problem(400, "invalid_redirect_uri", &format!("not accepted (https only, or http to localhost; no fragment): {}", bad.chars().take(200).collect::<String>())));
        }
        let method = body["token_endpoint_auth_method"].as_str().unwrap_or("none");
        if !matches!(method, "none" | "client_secret_post" | "client_secret_basic") {
            return Err(problem(400, "invalid_client_metadata", "token_endpoint_auth_method: none, client_secret_post or client_secret_basic"));
        }
        let grants = body["grant_types"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or(vec!["authorization_code", "refresh_token"]);
        if grants.iter().any(|g| !matches!(*g, "authorization_code" | "refresh_token")) {
            return Err(problem(400, "invalid_client_metadata", "grant_types: authorization_code and refresh_token only"));
        }
        let responses = body["response_types"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or(vec!["code"]);
        if responses.iter().any(|r| *r != "code") {
            return Err(problem(400, "invalid_client_metadata", "response_types: code only"));
        }
        let name: String = body["client_name"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(80).collect::<String>().trim().to_string();
        let name = if name.is_empty() { "MCP client".to_string() } else { name };
        let id = format!("mc_{}", random_hex(16));
        let secret = (method != "none").then(|| format!("mcs_{}", random_hex(32)));
        self.saved.clients.push(Client { id: id.clone(), name: name.clone(), redirect_uris: uris.clone(), secret_hash: secret.as_deref().map(hash), created: now });
        self.registrations.push(now);
        let mut out = json!({
            "client_id": id, "client_id_issued_at": now / 1000, "client_name": name, "redirect_uris": uris,
            "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"], "token_endpoint_auth_method": method,
        });
        if let Some(s) = secret {
            out["client_secret"] = json!(s);
            out["client_secret_expires_at"] = json!(0);
        }
        Ok(out)
    }

    fn client(&self, id: &str) -> Option<&Client> {
        self.saved.clients.iter().find(|c| same(&c.id, id))
    }

    // ---- Authorization ----

    fn resource_ok(&self, r: &str) -> bool {
        r.is_empty() || r == self.resource || r.trim_end_matches('/') == self.resource || r.trim_end_matches('/') == self.issuer
    }

    /// Checks an authorization request and starts it: Ok(the pending request).
    pub fn authorize(&mut self, q: &HashMap<String, String>, now: i64) -> Result<Pending, Refusal> {
        self.prune(now);
        let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
        if q.values().any(|v| v == "\0") {
            return Err(Refusal::Page("a parameter is given twice".into()));
        }
        let Some(client) = self.client(get("client_id")).cloned() else {
            return Err(Refusal::Page("unknown client: add the connector again in your AI app".into()));
        };
        let redirect = match get("redirect_uri") {
            "" if client.redirect_uris.len() == 1 => client.redirect_uris[0].clone(),
            "" => return Err(Refusal::Page("redirect_uri is missing".into())),
            r if client.redirect_uris.iter().any(|u| u == r) => r.to_string(),
            _ => return Err(Refusal::Page("this redirect_uri isn't one the client registered".into())),
        };
        // From here, errors go back to the client.
        let state = q.get("state").cloned();
        let back = |error: &str, desc: &str| {
            let mut p = vec![("error", error), ("error_description", desc)];
            if let Some(s) = &state {
                p.push(("state", s));
            }
            p.push(("iss", &self.issuer));
            Refusal::Redirect(with_params(&redirect, &p))
        };
        if get("response_type") != "code" {
            return Err(back("unsupported_response_type", "response_type must be code"));
        }
        if get("code_challenge_method") != "S256" || !challenge_shape(get("code_challenge")) {
            return Err(back("invalid_request", "PKCE with S256 is required"));
        }
        if !self.resource_ok(get("resource")) {
            return Err(back("invalid_target", "this server's resource is its /mcp"));
        }
        if self.pending.len() >= MAX_PENDING {
            return Err(back("temporarily_unavailable", "too many requests waiting for approval"));
        }
        let p = Pending {
            id: random_hex(16),
            csrf: random_hex(16),
            browser: random_hex(16),
            client_id: client.id.clone(),
            client_name: client.name.clone(),
            redirect_uri: redirect,
            state,
            challenge: get("code_challenge").to_string(),
            resource: self.resource.clone(),
            created: now,
            choice: None,
            code6: None,
            approved: false,
            denied: false,
        };
        self.pending.push(p.clone());
        Ok(p)
    }

    fn pending_mut(&mut self, id: &str, browser: &str, now: i64) -> Result<&mut Pending, String> {
        self.prune(now);
        self.pending.iter_mut().find(|p| same(&p.id, id) && same(&p.browser, browser)).ok_or_else(|| "this request expired or belongs to another browser: start again from your AI app".into())
    }

    /// The page's form: what the user chose, or no. Gives the code to type on the computer.
    pub fn consent(&mut self, id: &str, browser: &str, csrf: &str, choice: Option<Choice>, now: i64) -> Result<(), String> {
        let taken: Vec<String> = self.pending.iter().filter_map(|p| p.code6.clone()).collect();
        let p = self.pending_mut(id, browser, now)?;
        if !same(&p.csrf, csrf) {
            return Err("the form expired: start again from your AI app".into());
        }
        if p.code6.is_some() || p.approved || p.denied {
            return Ok(());
        }
        match choice {
            None => p.denied = true,
            Some(c) => {
                if !PROFILES.contains(&c.profile.as_str()) {
                    return Err("unknown profile".into());
                }
                p.choice = Some(c);
                let code = loop {
                    let mut b = [0u8; 4];
                    getrandom::getrandom(&mut b).expect("system randomness");
                    let c = format!("{:06}", u32::from_le_bytes(b) % 1_000_000);
                    if !taken.contains(&c) {
                        break c;
                    }
                };
                p.code6 = Some(code);
            }
        }
        Ok(())
    }

    /// The waiting page's state; once approved, the code for the client (once).
    pub fn wait(&mut self, id: &str, browser: &str, now: i64) -> Wait {
        let issuer = self.issuer.clone();
        let p = match self.pending_mut(id, browser, now) {
            Ok(p) => p.clone(),
            Err(e) => return Wait::Gone(e),
        };
        let mut params: Vec<(&str, String)> = vec![];
        if p.denied {
            params.push(("error", "access_denied".into()));
            params.push(("error_description", "the user said no".into()));
        } else if p.approved {
            let code = format!("mco_{}", random_hex(32));
            self.codes.push(Code {
                hash: hash(&code),
                client_id: p.client_id.clone(),
                redirect_uri: p.redirect_uri.clone(),
                challenge: p.challenge.clone(),
                resource: p.resource.clone(),
                choice: p.choice.clone().unwrap_or_default(),
                client_name: p.client_name.clone(),
                exp: now + CODE_TTL,
                used: false,
                family: None,
            });
            params.push(("code", code));
        } else {
            return match &p.code6 {
                Some(c) => Wait::Code(c.clone()),
                None => Wait::Gone("choose what to allow first".into()),
            };
        }
        self.pending.retain(|x| x.id != p.id);
        if let Some(s) = &p.state {
            params.push(("state", s.clone()));
        }
        params.push(("iss", issuer));
        let refs: Vec<(&str, &str)> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
        Wait::Go(with_params(&p.redirect_uri, &refs))
    }

    /// The requests waiting for the user's yes (for `remote approve` with no code).
    pub fn waiting(&mut self, now: i64) -> Vec<Pending> {
        self.prune(now);
        self.pending.iter().filter(|p| p.code6.is_some() && !p.approved && !p.denied).cloned().collect()
    }

    /// `remote approve <code>` on this computer, maybe narrowing what was chosen. The request it
    /// approved.
    pub fn approve(&mut self, code6: &str, narrower: Option<Choice>, yes: bool, now: i64) -> Result<Pending, String> {
        self.prune(now);
        let code: String = code6.chars().filter(char::is_ascii_digit).collect();
        if code.len() != 6 {
            return Err("the code has 6 digits, as shown in the browser".into());
        }
        let p = self.pending.iter_mut().find(|p| p.code6.as_deref().is_some_and(|c| same(c, &code)) && !p.denied).ok_or("no request waits with this code (it lives 10 minutes): start again from your AI app")?;
        if let Some(n) = narrower {
            if !PROFILES.contains(&n.profile.as_str()) {
                return Err("unknown profile".into());
            }
            p.choice = Some(n);
        }
        if yes {
            p.approved = true;
        } else {
            p.denied = true;
        }
        Ok(p.clone())
    }

    // ---- Tokens ----

    fn client_auth(&self, f: &HashMap<String, String>, basic: Option<(String, String)>) -> Result<Client, Problem> {
        let (id, secret) = match basic {
            Some((i, s)) => (i, Some(s)),
            None => (f.get("client_id").cloned().unwrap_or_default(), f.get("client_secret").cloned()),
        };
        let c = self.client(&id).cloned().ok_or_else(|| problem(401, "invalid_client", "unknown client"))?;
        match (&c.secret_hash, secret) {
            (None, _) => Ok(c),
            (Some(h), Some(s)) if same(h, &hash(&s)) => Ok(c),
            _ => Err(problem(401, "invalid_client", "client authentication failed")),
        }
    }

    fn issue(&mut self, client: &Client, choice: Choice, resource: String, name: String, now: i64) -> (String, Value) {
        let access = format!("mra_{}", random_hex(32));
        let refresh = format!("mrr_{}", random_hex(32));
        let id = random_hex(8);
        self.saved.families.push(Family {
            id: id.clone(),
            client_id: client.id.clone(),
            client_name: name,
            choice,
            resource,
            created: now,
            used: now,
            refresh: hash(&refresh),
            refresh_exp: now + REFRESH_TTL,
            old: vec![],
            access: vec![(hash(&access), now + ACCESS_TTL)],
            revoked: None,
        });
        (id, json!({ "access_token": access, "token_type": "Bearer", "expires_in": ACCESS_TTL / 1000, "refresh_token": refresh, "scope": "mosaik" }))
    }

    fn revoke_family(&mut self, id: &str, why: &str) {
        if let Some(f) = self.saved.families.iter_mut().find(|f| f.id == id) {
            f.revoked.get_or_insert_with(|| why.to_string());
            f.access.clear();
        }
    }

    /// The token endpoint. Ok: the JSON to send (and the store changed).
    pub fn token(&mut self, f: &HashMap<String, String>, basic: Option<(String, String)>, now: i64) -> Result<Value, Problem> {
        self.prune(now);
        if f.values().any(|v| v == "\0") {
            return Err(problem(400, "invalid_request", "a parameter is given twice"));
        }
        let client = self.client_auth(f, basic)?;
        let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
        match get("grant_type") {
            "authorization_code" => {
                let h = hash(get("code"));
                let Some(i) = self.codes.iter().position(|c| same(&c.hash, &h)) else {
                    return Err(problem(400, "invalid_grant", "unknown or expired code"));
                };
                // Another client's code (or a guess): refused without touching it, so that nobody
                // but its client can burn a code or revoke what it gave.
                if !same(&self.codes[i].client_id, &client.id) {
                    return Err(problem(400, "invalid_grant", "this code is another client's"));
                }
                if self.codes[i].used {
                    // Used twice by its own client: whatever it gave goes.
                    if let Some(fam) = self.codes[i].family.clone() {
                        self.revoke_family(&fam, "authorization code used twice");
                    }
                    return Err(problem(400, "invalid_grant", "this code was already used"));
                }
                self.codes[i].used = true;
                let c = self.codes[i].clone();
                if now > c.exp {
                    return Err(problem(400, "invalid_grant", "the code expired"));
                }
                if !same(&c.client_id, &client.id) {
                    return Err(problem(400, "invalid_grant", "this code is another client's"));
                }
                if get("redirect_uri") != c.redirect_uri {
                    return Err(problem(400, "invalid_grant", "redirect_uri doesn't match the authorization request"));
                }
                if !pkce_ok(get("code_verifier"), &c.challenge) {
                    return Err(problem(400, "invalid_grant", "PKCE verification failed"));
                }
                let r = get("resource");
                if !r.is_empty() && !self.resource_ok(r) {
                    return Err(problem(400, "invalid_target", "this server's resource is its /mcp"));
                }
                let (fam, out) = self.issue(&client, c.choice.clone(), c.resource.clone(), c.client_name.clone(), now);
                self.codes[i].family = Some(fam);
                Ok(out)
            }
            "refresh_token" => {
                let h = hash(get("refresh_token"));
                if let Some(fam) = self.saved.families.iter().find(|f| same(&f.client_id, &client.id) && f.old.iter().any(|o| same(o, &h))).map(|f| f.id.clone()) {
                    self.revoke_family(&fam, "an old refresh token was used again");
                    return Err(problem(400, "invalid_grant", "this refresh token was already used: access revoked, connect again"));
                }
                let Some(fam) = self.saved.families.iter_mut().find(|f| same(&f.refresh, &h)) else {
                    return Err(problem(400, "invalid_grant", "unknown refresh token"));
                };
                if fam.revoked.is_some() || now > fam.refresh_exp {
                    return Err(problem(400, "invalid_grant", "access revoked or expired: connect again"));
                }
                if !same(&fam.client_id, &client.id) {
                    return Err(problem(400, "invalid_grant", "this refresh token is another client's"));
                }
                if fam.resource != self.resource {
                    return Err(problem(400, "invalid_grant", "this token was for another address of this server"));
                }
                let access = format!("mra_{}", random_hex(32));
                let refresh = format!("mrr_{}", random_hex(32));
                let old = std::mem::replace(&mut fam.refresh, hash(&refresh));
                fam.old.push(old);
                fam.refresh_exp = (now + REFRESH_TTL).min(fam.created + ACCESS_LIFE);
                fam.access.push((hash(&access), now + ACCESS_TTL));
                if fam.access.len() > 3 {
                    fam.access.remove(0);
                }
                fam.used = now;
                Ok(json!({ "access_token": access, "token_type": "Bearer", "expires_in": ACCESS_TTL / 1000, "refresh_token": refresh, "scope": "mosaik" }))
            }
            "" => Err(problem(400, "invalid_request", "grant_type is missing")),
            _ => Err(problem(400, "unsupported_grant_type", "authorization_code or refresh_token")),
        }
    }

    /// RFC 7009: revokes the family a token belongs to (if it is this client's). Always fine.
    pub fn revoke(&mut self, f: &HashMap<String, String>, basic: Option<(String, String)>, now: i64) -> Result<(), Problem> {
        self.prune(now);
        let client = self.client_auth(f, basic)?;
        let h = hash(f.get("token").map(String::as_str).unwrap_or(""));
        let fam = self.saved.families.iter().find(|x| same(&x.client_id, &client.id) && (same(&x.refresh, &h) || x.old.iter().any(|o| same(o, &h)) || x.access.iter().any(|(a, _)| same(a, &h)))).map(|x| x.id.clone());
        if let Some(id) = fam {
            self.revoke_family(&id, "revoked by the client");
        }
        Ok(())
    }

    /// The access an MCP request's bearer token gives: (grant, family id).
    pub fn check(&mut self, token: &str, now: i64) -> Option<(Grant, String)> {
        let h = hash(token);
        let resource = self.resource.clone();
        let f = self.saved.families.iter_mut().find(|f| f.revoked.is_none() && f.resource == resource && f.access.iter().any(|(a, exp)| same(a, &h) && now < *exp))?;
        f.used = now;
        let name = format!("remote:{}", f.client_name);
        Some((f.choice.grant(&name), f.id.clone()))
    }

    // ---- Management (the CLI) ----

    /// The clients that hold an access, and the others.
    pub fn list(&mut self, now: i64) -> Value {
        self.prune(now);
        let fams: Vec<Value> = self
            .saved
            .families
            .iter()
            .map(|f| {
                json!({
                    "id": f.id, "client": f.client_name, "client_id": f.client_id, "access": f.choice.describe(),
                    "since": crate::text::time(f.created), "last_used": crate::text::time(f.used),
                    "state": match &f.revoked { Some(w) => format!("revoked ({w})"), None if f.resource != self.resource => "for an older address".into(), None => "active".into() },
                })
            })
            .collect();
        json!({ "accesses": fams, "registered_clients": self.saved.clients.len() })
    }

    /// Revokes every access of a client (its name, its client_id or an access id). How many.
    pub fn revoke_client(&mut self, who: &str, now: i64) -> usize {
        self.prune(now);
        let ids: Vec<String> = self.saved.families.iter().filter(|f| f.revoked.is_none() && (f.id == who || f.client_id == who || f.client_name.eq_ignore_ascii_case(who) || who == "all")).map(|f| f.id.clone()).collect();
        for id in &ids {
            self.revoke_family(id, "revoked on this computer");
        }
        ids.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISS: &str = "https://relay.example/u/0123456789abcdef0123456789abcdef";
    const VERIFIER: &str = "a-very-long-verifier-of-the-right-shape-0123456789";

    fn challenge(v: &str) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(v.as_bytes()))
    }

    fn q(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn registered(a: &mut Auth) -> String {
        let r = a.register(&json!({ "client_name": "ChatGPT", "redirect_uris": ["https://chatgpt.com/connector_platform_oauth_redirect"] }), 0).unwrap();
        r["client_id"].as_str().unwrap().to_string()
    }

    /// The browser part: authorize, consent, the user's approve, the code. The code.
    fn code_for(a: &mut Auth, client: &str, profile: &str, now: i64) -> String {
        let p = a
            .authorize(&q(&[("response_type", "code"), ("client_id", client), ("redirect_uri", "https://chatgpt.com/connector_platform_oauth_redirect"), ("code_challenge", &challenge(VERIFIER)), ("code_challenge_method", "S256"), ("state", "xyz"), ("resource", &format!("{ISS}/mcp"))]), now)
            .unwrap();
        a.consent(&p.id, &p.browser, &p.csrf, Some(Choice { profile: profile.into(), ..Default::default() }), now).unwrap();
        let Wait::Code(c) = a.wait(&p.id, &p.browser, now) else { panic!("waiting") };
        a.approve(&c, None, true, now).unwrap();
        let Wait::Go(url) = a.wait(&p.id, &p.browser, now) else { panic!("approved") };
        assert!(url.starts_with("https://chatgpt.com/connector_platform_oauth_redirect?code=mco_"), "{url}");
        assert!(url.contains("&state=xyz&iss=https%3A%2F%2Frelay.example%2Fu%2F"));
        let f = form(url.split_once('?').unwrap().1);
        f["code"].clone()
    }

    fn exchange(a: &mut Auth, client: &str, code: &str, now: i64) -> Result<Value, Problem> {
        a.token(&q(&[("grant_type", "authorization_code"), ("code", code), ("client_id", client), ("redirect_uri", "https://chatgpt.com/connector_platform_oauth_redirect"), ("code_verifier", VERIFIER)]), None, now)
    }

    fn refresh(a: &mut Auth, client: &str, r: &str, now: i64) -> Result<Value, Problem> {
        a.token(&q(&[("grant_type", "refresh_token"), ("refresh_token", r), ("client_id", client)]), None, now)
    }

    #[test]
    fn the_whole_flow() {
        let mut a = Auth::new(Saved::default(), ISS);
        assert_eq!(a.server_metadata()["code_challenge_methods_supported"], json!(["S256"]));
        assert_eq!(a.resource_metadata()["resource"], json!(format!("{ISS}/mcp")));
        let client = registered(&mut a);
        let code = code_for(&mut a, &client, "read", 1000);
        let t = exchange(&mut a, &client, &code, 2000).unwrap();
        let access = t["access_token"].as_str().unwrap();
        assert_eq!(t["expires_in"], 3600);
        let (g, _) = a.check(access, 3000).unwrap();
        assert!(g.read_only && g.name == "remote:ChatGPT");
        // Kept as hashes only.
        let saved = serde_json::to_string(&a.saved).unwrap();
        assert!(!saved.contains(access) && !saved.contains(t["refresh_token"].as_str().unwrap()));
        // An hour later the access token is done; the refresh gives new ones.
        assert!(a.check(access, 2000 + ACCESS_TTL + 1).is_none());
        let t2 = refresh(&mut a, &client, t["refresh_token"].as_str().unwrap(), 2000 + ACCESS_TTL + 1).unwrap();
        assert!(a.check(t2["access_token"].as_str().unwrap(), 2000 + ACCESS_TTL + 2).is_some());
        assert_ne!(t2["refresh_token"], t["refresh_token"]);
        // Revoked by the client: nothing works any more.
        a.revoke(&q(&[("token", t2["refresh_token"].as_str().unwrap()), ("client_id", &client)]), None, 5000).unwrap();
        assert!(a.check(t2["access_token"].as_str().unwrap(), 5001).is_none());
        assert!(refresh(&mut a, &client, t2["refresh_token"].as_str().unwrap(), 5002).is_err());
    }

    #[test]
    fn refresh_reuse_revokes_the_family() {
        let mut a = Auth::new(Saved::default(), ISS);
        let client = registered(&mut a);
        let code = code_for(&mut a, &client, "full", 0);
        let t = exchange(&mut a, &client, &code, 0).unwrap();
        let r1 = t["refresh_token"].as_str().unwrap().to_string();
        let t2 = refresh(&mut a, &client, &r1, 10).unwrap();
        // r1 again (copied by someone): the whole family goes, the new tokens too.
        let e = refresh(&mut a, &client, &r1, 20).unwrap_err();
        assert_eq!(e.1["error"], "invalid_grant");
        assert!(a.check(t2["access_token"].as_str().unwrap(), 30).is_none());
        assert!(refresh(&mut a, &client, t2["refresh_token"].as_str().unwrap(), 40).is_err());
        assert!(a.list(50)["accesses"][0]["state"].as_str().unwrap().starts_with("revoked"));
    }

    #[test]
    fn codes_are_single_use_short_and_bound() {
        let mut a = Auth::new(Saved::default(), ISS);
        let client = registered(&mut a);
        let other = registered(&mut a);
        // Expired after 60 s.
        let code = code_for(&mut a, &client, "read", 0);
        assert_eq!(exchange(&mut a, &client, &code, CODE_TTL + 1).unwrap_err().1["error"], "invalid_grant");
        // Another client can't use it.
        let code = code_for(&mut a, &client, "read", 0);
        assert!(exchange(&mut a, &other, &code, 1).is_err());
        // A wrong verifier, a wrong redirect_uri.
        let code = code_for(&mut a, &client, "read", 0);
        let bad = a.token(&q(&[("grant_type", "authorization_code"), ("code", &code), ("client_id", &client), ("redirect_uri", "https://chatgpt.com/connector_platform_oauth_redirect"), ("code_verifier", "x".repeat(50).as_str())]), None, 1);
        assert_eq!(bad.unwrap_err().1["error_description"], "PKCE verification failed");
        let code = code_for(&mut a, &client, "read", 0);
        let bad = a.token(&q(&[("grant_type", "authorization_code"), ("code", &code), ("client_id", &client), ("redirect_uri", "https://chatgpt.com/other"), ("code_verifier", VERIFIER)]), None, 1);
        assert!(bad.is_err());
        // Used twice: the tokens of the first use are revoked.
        let code = code_for(&mut a, &client, "read", 0);
        let t = exchange(&mut a, &client, &code, 1).unwrap();
        assert!(exchange(&mut a, &client, &code, 2).is_err());
        assert!(a.check(t["access_token"].as_str().unwrap(), 3).is_none());
        // Another client holding a code can neither burn it nor revoke what it gave.
        let code = code_for(&mut a, &client, "read", 10);
        assert!(exchange(&mut a, &other, &code, 11).is_err());
        let t = exchange(&mut a, &client, &code, 12).unwrap();
        assert!(exchange(&mut a, &other, &code, 13).is_err());
        assert!(a.check(t["access_token"].as_str().unwrap(), 14).is_some());
        // Nor reuse its old refresh token to revoke it.
        let r1 = t["refresh_token"].as_str().unwrap().to_string();
        let t2 = refresh(&mut a, &client, &r1, 15).unwrap();
        assert!(refresh(&mut a, &other, &r1, 16).is_err());
        assert!(a.check(t2["access_token"].as_str().unwrap(), 17).is_some());
    }

    #[test]
    fn an_access_ends_after_180_days_however_often_refreshed() {
        let mut a = Auth::new(Saved::default(), ISS);
        let client = registered(&mut a);
        let code = code_for(&mut a, &client, "read", 0);
        let mut r = exchange(&mut a, &client, &code, 1).unwrap()["refresh_token"].as_str().unwrap().to_string();
        let mut now = 1;
        while now < ACCESS_LIFE - 20 * 86_400_000 {
            now += 20 * 86_400_000;
            r = refresh(&mut a, &client, &r, now).unwrap()["refresh_token"].as_str().unwrap().to_string();
        }
        assert!(refresh(&mut a, &client, &r, ACCESS_LIFE + 2).is_err());
    }

    #[test]
    fn unknown_profiles_give_the_least() {
        let read = Choice { profile: "read".into(), ..Default::default() }.grant("x");
        let odd = Choice { profile: "everything".into(), ..Default::default() }.grant("x");
        assert!(read.read_only && odd.read_only && odd.tools == read.tools);
        let mut a = Auth::new(Saved::default(), ISS);
        let client = registered(&mut a);
        let p = a.authorize(&q(&[("response_type", "code"), ("client_id", &client), ("code_challenge", &challenge(VERIFIER)), ("code_challenge_method", "S256")]), 0).unwrap();
        a.consent(&p.id, &p.browser, &p.csrf, Some(Choice { profile: "read".into(), ..Default::default() }), 1).unwrap();
        let c = a.waiting(2)[0].code6.clone().unwrap();
        assert!(a.approve(&c, Some(Choice { profile: "everything".into(), ..Default::default() }), true, 3).is_err());
    }

    #[test]
    fn nothing_without_the_users_approval() {
        let mut a = Auth::new(Saved::default(), ISS);
        let client = registered(&mut a);
        let p = a.authorize(&q(&[("response_type", "code"), ("client_id", &client), ("code_challenge", &challenge(VERIFIER)), ("code_challenge_method", "S256")]), 0).unwrap();
        // The page alone (a click) gives no code.
        assert_eq!(a.wait(&p.id, &p.browser, 1), Wait::Gone("choose what to allow first".into()));
        a.consent(&p.id, &p.browser, &p.csrf, Some(Choice { profile: "full".into(), ..Default::default() }), 1).unwrap();
        assert!(matches!(a.wait(&p.id, &p.browser, 2), Wait::Code(_)));
        assert!(matches!(a.wait(&p.id, &p.browser, 3), Wait::Code(_)));
        // Another browser (no cookie), a forged form (no csrf): refused.
        assert!(matches!(a.wait(&p.id, "other", 4), Wait::Gone(_)));
        assert!(a.consent(&p.id, &p.browser, "forged", None, 4).is_err());
        // A wrong code.
        let c = a.waiting(5)[0].code6.clone().unwrap();
        assert!(a.approve(if c == "000000" { "111111" } else { "000000" }, None, true, 5).is_err());
        assert!(a.approve("12345", None, true, 5).is_err());
        // The user says no on the computer.
        a.approve(&format!("{} {}", &c[..3], &c[3..]), None, false, 6).unwrap();
        let Wait::Go(url) = a.wait(&p.id, &p.browser, 7) else { panic!() };
        assert!(url.contains("error=access_denied"));
        // Ten minutes: gone.
        let p = a.authorize(&q(&[("response_type", "code"), ("client_id", &client), ("code_challenge", &challenge(VERIFIER)), ("code_challenge_method", "S256")]), 0).unwrap();
        assert!(matches!(a.wait(&p.id, &p.browser, PENDING_TTL + 1), Wait::Gone(_)));
    }

    #[test]
    fn redirect_uris_are_exact_and_safe() {
        for ok in ["https://chatgpt.com/connector_platform_oauth_redirect", "https://claude.ai/api/mcp/auth_callback", "http://localhost:6274/oauth/callback", "http://127.0.0.1:33418/cb", "http://[::1]:8080/cb"] {
            assert!(redirect_ok(ok), "{ok}");
        }
        for bad in ["http://evil.example/cb", "https://a.example/cb#frag", "javascript:alert(1)", "https://user@evil.example/", "https://", "ftp://x/", "https://a b/", "http://localhost.evil.example/cb", "http://127.0.0.1.evil.example/", "data:text/html,x", "//evil.example"] {
            assert!(!redirect_ok(bad), "{bad}");
        }
        let mut a = Auth::new(Saved::default(), ISS);
        assert!(a.register(&json!({ "redirect_uris": ["http://evil.example/cb"] }), 0).is_err());
        assert!(a.register(&json!({ "redirect_uris": [] }), 0).is_err());
        assert!(a.register(&json!({ "redirect_uris": ["https://ok.example/cb"], "grant_types": ["implicit"] }), 0).is_err());
        let r = a.register(&json!({ "redirect_uris": ["https://ok.example/cb", "https://ok.example/cb2"] }), 0).unwrap();
        let client = r["client_id"].as_str().unwrap();
        let ch = challenge(VERIFIER);
        let base = [("response_type", "code"), ("client_id", client), ("code_challenge", ch.as_str()), ("code_challenge_method", "S256")];
        let with = |extra: &[(&'static str, &'static str)]| {
            let mut v = base.to_vec();
            v.extend_from_slice(extra);
            q(&v)
        };
        // Not registered, a prefix, a different path: a page, never a redirect.
        for r in ["https://evil.example/cb", "https://ok.example/cb/../evil", "https://ok.example/cb?x=1", "https://ok.example/c"] {
            assert!(matches!(a.authorize(&with(&[("redirect_uri", r)]), 0), Err(Refusal::Page(_))), "{r}");
        }
        // Two registered: which one must be said.
        assert!(matches!(a.authorize(&with(&[]), 0), Err(Refusal::Page(_))));
        // An unknown client: a page.
        assert!(matches!(a.authorize(&q(&[("client_id", "mc_nope"), ("redirect_uri", "https://ok.example/cb")]), 0), Err(Refusal::Page(_))));
        // No PKCE, plain, another resource: back to the client with an error.
        let mut v = with(&[("redirect_uri", "https://ok.example/cb")]);
        v.insert("code_challenge_method".into(), "plain".into());
        assert!(matches!(a.authorize(&v, 0), Err(Refusal::Redirect(u)) if u.starts_with("https://ok.example/cb?error=invalid_request")));
        let v = with(&[("redirect_uri", "https://ok.example/cb"), ("resource", "https://other.example/mcp")]);
        assert!(matches!(a.authorize(&v, 0), Err(Refusal::Redirect(u)) if u.contains("error=invalid_target")));
        // A parameter given twice.
        let f = form("client_id=a&client_id=b");
        assert!(matches!(a.authorize(&f, 0), Err(Refusal::Page(_))));
    }

    #[test]
    fn another_users_token_or_address_gets_nothing() {
        // Two users of the same relay: each has their own server and store.
        let mut alice = Auth::new(Saved::default(), ISS);
        let mut bob = Auth::new(Saved::default(), "https://relay.example/u/ffffffffffffffffffffffffffffffff");
        let c = registered(&mut alice);
        let code = code_for(&mut alice, &c, "full", 0);
        let t = exchange(&mut alice, &c, &code, 0).unwrap();
        let access = t["access_token"].as_str().unwrap();
        assert!(bob.check(access, 1).is_none());
        assert!(refresh(&mut bob, &c, t["refresh_token"].as_str().unwrap(), 1).is_err());
        // Alice's own address changes (a new relay key): her old tokens stop.
        alice.set_issuer("https://relay.example/u/eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee");
        assert!(alice.check(access, 2).is_none());
        assert!(refresh(&mut alice, &c, t["refresh_token"].as_str().unwrap(), 2).is_err());
    }

    #[test]
    fn confidential_clients_need_their_secret() {
        let mut a = Auth::new(Saved::default(), ISS);
        let r = a.register(&json!({ "redirect_uris": ["https://chatgpt.com/connector_platform_oauth_redirect"], "token_endpoint_auth_method": "client_secret_post" }), 0).unwrap();
        let (id, secret) = (r["client_id"].as_str().unwrap().to_string(), r["client_secret"].as_str().unwrap().to_string());
        let code = code_for(&mut a, &id, "read", 0);
        assert_eq!(exchange(&mut a, &id, &code, 1).unwrap_err().0, 401);
        let code = code_for(&mut a, &id, "read", 0);
        let ok = a.token(&q(&[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", "https://chatgpt.com/connector_platform_oauth_redirect"), ("code_verifier", VERIFIER)]), Some((id.clone(), secret)), 1);
        assert!(ok.is_ok());
        assert!(!serde_json::to_string(&a.saved).unwrap().contains(r["client_secret"].as_str().unwrap()));
    }

    #[test]
    fn grants_follow_the_choice() {
        let g = Choice { profile: "chat".into(), networks: vec!["whatsapp".into()], ..Default::default() }.grant("remote:x");
        assert!(g.allows_tool("send_message") && !g.allows_tool("call") && !g.allows_tool("mosaik_call"));
        assert!(!g.allows_chat("!a", "telegram"));
        let g = Choice { profile: "reply".into(), ..Default::default() }.grant("remote:x");
        assert!(g.allows_tool("send_message") && !["manage_chat", "manage_message", "start_chat", "call", "run_script", "login_start"].iter().any(|t| g.allows_tool(t)));
        let g = Choice { profile: "full".into(), ..Default::default() }.grant("remote:x");
        assert!(g.is_full());
        let g = Choice { profile: "read".into(), ..Default::default() }.grant("remote:x");
        assert!(g.read_only && !g.allows_tool("send_message"));
    }

    #[test]
    fn forms_and_pkce() {
        let f = form("a=1+2&b=%2Fx%3F&c=&d");
        assert_eq!((f["a"].as_str(), f["b"].as_str(), f["c"].as_str(), f["d"].as_str()), ("1 2", "/x?", "", ""));
        assert_eq!(decode("%zz%4"), "%zz%4");
        assert_eq!(encode("a b/é"), "a%20b%2F%C3%A9");
        // RFC 7636 appendix B.
        assert!(pkce_ok("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(!pkce_ok("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXl", "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(!pkce_ok("short", &challenge("short")));
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
    }
}
