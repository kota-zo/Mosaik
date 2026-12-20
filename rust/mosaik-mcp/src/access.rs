//! Who may do what over HTTP: named access tokens, each with what it may touch (as `mosaik-mcp
//! token create` makes them). Read-only unless the token says otherwise; limited to some
//! networks or chats if it says so; some tools only if it lists them. Kept in `tokens.json` as
//! SHA-256 hashes (a token is shown once, when it is made).
//!
//! And the audit log: every action that changes something (a message sent, a call placed, a
//! setting changed), by which access, in `audit.log` (JSON lines).

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::server::READ_TOOLS;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Grant {
    pub name: String,
    /// SHA-256 of the token, hex.
    pub hash: String,
    /// Only the tools that read (the default).
    #[serde(default = "yes")]
    pub read_only: bool,
    /// Only these tools (empty: every tool its read_only allows).
    #[serde(default)]
    pub tools: Vec<String>,
    /// Only these networks (empty: all).
    #[serde(default)]
    pub networks: Vec<String>,
    /// Only these chats (empty: all, within the networks).
    #[serde(default)]
    pub chats: Vec<String>,
    /// May send files of this computer by their path (`--files`); otherwise only the file's bytes.
    #[serde(default)]
    pub files: bool,
    /// A token for flows started by incoming messages (`--incoming`): always handled as such,
    /// whatever its requests' headers say; `allow` is the most they may do beyond replying.
    #[serde(default)]
    pub incoming: bool,
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub created: i64,
}

impl Default for Grant {
    /// Read-only, everything else open: what a token gives unless it says more.
    fn default() -> Grant {
        Grant { name: String::new(), hash: String::new(), read_only: true, tools: vec![], networks: vec![], chats: vec![], files: false, incoming: false, allow: vec![], created: 0 }
    }
}

fn yes() -> bool {
    true
}

/// The tools that reach everything at once: never with a token limited to some chats or networks.
/// `events` too: its journal and webhooks reach every chat and network.
const UNSCOPED: [&str; 7] = ["mosaik_call", "run_script", "automations", "broadcast", "explore", "voice", "events"];

/// What `reply` adds to reading: answers in the chats already there, nothing else.
const REPLY: [&str; 5] = ["send_message", "send_file", "react", "mark_read", "voice_message"];
/// What `chat` adds to `reply`: new chats, and managing them (forward, edit, delete, block…).
const MANAGE: [&str; 3] = ["start_chat", "manage_message", "manage_chat"];
/// Connecting an account. The user signs in, by a code or on Mosaik's page: given with a named
/// profile to the app on this computer (stdio), whose first step it is; never over HTTP.
const SIGN_IN: [&str; 3] = ["login_start", "login_continue", "login_status"];

/// A profile for an app on this computer: a named one can connect an account too.
pub fn local_profile(p: &str) -> Result<Option<Vec<String>>, String> {
    let named = matches!(p.trim(), "read" | "readonly" | "read_only" | "reply" | "chat" | "calls");
    Ok(profile(p)?.map(|mut t| {
        if named {
            t.extend(SIGN_IN.map(str::to_string));
        }
        t
    }))
}

/// The tool sets a client can ask for, to keep its context small: `read`, `reply`, `chat`,
/// `calls`, `full`, or a list of tool names (comma-separated).
pub fn profile(p: &str) -> Result<Option<Vec<String>>, String> {
    let p = p.trim();
    let list: Vec<&str> = match p {
        "" | "full" | "all" => return Ok(None),
        "read" | "readonly" | "read_only" => READ_TOOLS.to_vec(),
        "reply" => READ_TOOLS.iter().chain(REPLY.iter()).copied().collect(),
        "chat" => READ_TOOLS.iter().chain(REPLY.iter()).chain(MANAGE.iter()).copied().collect(),
        "calls" => READ_TOOLS.iter().chain(REPLY.iter()).chain(MANAGE.iter()).chain(["call", "voice"].iter()).copied().collect(),
        _ => p.split(',').map(str::trim).filter(|x| !x.is_empty()).collect(),
    };
    if list.is_empty() {
        return Err(format!("unknown tool profile {p:?}: read, reply, chat, calls, full, or tool names"));
    }
    Ok(Some(list.into_iter().map(str::to_string).collect()))
}

impl Grant {
    /// The same access, limited to a profile's tools too.
    pub fn narrowed(mut self, tools: Option<Vec<String>>) -> Grant {
        if let Some(t) = tools {
            self.tools = if self.tools.is_empty() { t } else { self.tools.into_iter().filter(|x| t.contains(x)).collect() };
            if self.tools.is_empty() {
                self.tools = vec!["get_status".into()];
            }
        }
        self
    }
}

pub fn hash(token: &str) -> String {
    Sha256::digest(token.trim().as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

impl Grant {
    /// The full access of the main token.
    pub fn full(name: &str) -> Grant {
        Grant { name: name.into(), read_only: false, files: true, ..Default::default() }
    }

    pub fn read(name: &str) -> Grant {
        Grant { name: name.into(), read_only: true, ..Default::default() }
    }

    /// The full scope: writes, every tool, every chat (the main token, or one made so).
    pub fn is_full(&self) -> bool {
        !self.read_only && self.tools.is_empty() && !self.scoped() && !self.incoming
    }

/// The owner's access: full scope and this computer's files (the main token, or a token made
    /// with --write --files and nothing narrower). Only it sees billing and the licence key.
    pub fn is_owner(&self) -> bool {
        self.is_full() && self.files
    }

    pub fn scoped(&self) -> bool {
        !self.networks.is_empty() || !self.chats.is_empty()
    }

    pub fn allows_tool(&self, tool: &str) -> bool {
        if self.read_only && !READ_TOOLS.contains(&tool) {
            return false;
        }
        if self.scoped() && UNSCOPED.contains(&tool) {
            return false;
        }
        self.tools.is_empty() || self.tools.iter().any(|t| t == tool) || (tool == "get_status" && !self.scoped())
    }

    /// Whether a chat (and its network) is within reach.
    pub fn allows_chat(&self, chat_id: &str, network: &str) -> bool {
        (self.chats.is_empty() || self.chats.iter().any(|c| c == chat_id)) && (self.networks.is_empty() || self.networks.iter().any(|n| n == network))
    }

    pub fn describe(&self) -> Value {
        json!({
            "name": self.name, "read_only": self.read_only,
            "tools": if self.tools.is_empty() { json!("all it may use") } else { json!(self.tools) },
            "networks": if self.networks.is_empty() { json!("all") } else { json!(self.networks) },
            "chats": if self.chats.is_empty() { json!("all") } else { json!(self.chats) },
            "files_by_path": self.files,
            "incoming_flows": if self.incoming { json!({ "allow": self.allow }) } else { json!(false) },
            "created": crate::text::time(self.created),
        })
    }
}

fn file(dir: &Path) -> std::path::PathBuf {
    dir.join("tokens.json")
}

pub fn load(dir: &Path) -> Vec<Grant> {
    read(dir).unwrap_or_default()
}

/// The tokens, or why tokens.json can't be read (then it isn't overwritten).
fn read(dir: &Path) -> Result<Vec<Grant>, String> {
    match std::fs::read(file(dir)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("tokens.json can't be read: {e}")),
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("tokens.json can't be read ({e}): fix it or move it away; nothing was changed")),
    }
}

fn save(dir: &Path, grants: &[Grant]) -> Result<(), String> {
    crate::fsx::write_private(&file(dir), &serde_json::to_vec_pretty(grants).unwrap()).map_err(|e| e.to_string())
}

/// Makes a token; returns it (shown once).
pub fn create(dir: &Path, g: Grant) -> Result<String, String> {
    // Read, changed and written under a lock: a revoke at the same moment isn't lost.
    crate::fsx::locked(dir, "tokens", || create_locked(dir, g)).map_err(|e| e.to_string())?
}

fn create_locked(dir: &Path, mut g: Grant) -> Result<String, String> {
    let mut all = read(dir)?;
    if g.name.trim().is_empty() || all.iter().any(|x| x.name == g.name) {
        return Err(format!("A token needs a new name ({:?} is taken or empty).", g.name));
    }
    let mut b = [0u8; 24];
    getrandom::getrandom(&mut b).map_err(|e| e.to_string())?;
    let token = format!("mk_{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>());
    g.hash = hash(&token);
    g.created = crate::text::now_ms();
    all.push(g);
    save(dir, &all)?;
    Ok(token)
}

pub fn revoke(dir: &Path, name: &str) -> Result<(), String> {
    crate::fsx::locked(dir, "tokens", || revoke_locked(dir, name)).map_err(|e| e.to_string())?
}

fn revoke_locked(dir: &Path, name: &str) -> Result<(), String> {
    let mut all = read(dir)?;
    let before = all.len();
    all.retain(|g| g.name != name);
    if all.len() == before {
        return Err(format!("No token named {name:?}."));
    }
    save(dir, &all)
}

/// The access a token gives, if any (the tokens made with `token create`).
pub fn find(dir: &Path, token: &str) -> Option<Grant> {
    let h = hash(token);
    load(dir).into_iter().find(|g| crate::http::same(&g.hash, &h))
}

// ---- Audit ----

/// Notes an action that changes something.
pub fn audit(dir: &Path, access: &str, tool: &str, args: &serde_json::Map<String, Value>, ok: bool) {
    // What it touched, not what it said: the chat, the action, the sizes.
    // Only what names the target (ids, the action, the method, the network); anything else, a
    // text, a path, a question, a name, only as its size.
    const KEPT: [&str; 17] = ["chat_id", "to_chat_id", "message_id", "call_id", "poll_id", "broadcast_id", "action", "method", "network", "account", "room_id", "event_id", "video", "record", "muted", "stop", "model"];
    let mut what = serde_json::Map::new();
    let mut add = |k: &str, v: &Value| match v {
        Value::String(s) if KEPT.contains(&k) => drop(what.insert(k.to_string(), json!(s.chars().take(200).collect::<String>()))),
        Value::Number(_) | Value::Bool(_) if KEPT.contains(&k) => drop(what.insert(k.to_string(), v.clone())),
        Value::String(s) => drop(what.insert(format!("{k}_chars"), json!(s.chars().count()))),
        Value::Array(a) => drop(what.insert(format!("{k}_count"), json!(a.len()))),
        _ => {}
    };
    for (k, v) in args {
        add(k, v);
    }
    // mosaik_call's own arguments: the same way.
    if let Some(inner) = args.get("args").and_then(Value::as_object) {
        for (k, v) in inner {
            add(k, v);
        }
    }
    let line = json!({ "time": crate::text::time(crate::text::now_ms()), "ts": crate::text::now_ms(), "access": access, "tool": tool, "ok": ok, "args": what });
    let path = dir.join("audit.log");
    // Kept to the last ~5 MB.
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 5 << 20) {
        let _ = std::fs::rename(&path, dir.join("audit.log.1"));
    }
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let written = o.open(&path).and_then(|mut f| {
        use std::io::Write;
        writeln!(f, "{line}")
    });
    if let Err(e) = written {
        log::warn!("audit.log can't be written: {e}");
    }
}

/// The last `n` actions.
pub fn audit_tail(dir: &Path, n: usize) -> Vec<Value> {
    let text = std::fs::read_to_string(dir.join("audit.log")).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Drops from a tool's answer everything out of reach of a limited access: a chat (or a message,
/// a hit) of a chat it can't reach; an account, a status or a call of a network it can't reach;
/// and, for an access limited to some chats, the calls (a call isn't tied to a chat here).
pub fn filter(v: &mut Value, g: &Grant) {
    let net_ok = |n: &str| g.networks.is_empty() || g.networks.iter().any(|x| x.eq_ignore_ascii_case(n));
    match v {
        Value::Array(items) => {
            items.retain(|x| {
                let net = x.get("network").and_then(Value::as_str);
                match x.get("chat_id").and_then(Value::as_str) {
                    Some(c) => g.allows_chat(c, net.unwrap_or("")),
                    None if x.get("call_id").is_some() && !g.chats.is_empty() => false,
                    None => net.is_none_or(net_ok),
                }
            });
            items.iter_mut().for_each(|x| filter(x, g));
        }
        Value::Object(o) => {
            // stories list: each network's part.
            for (k, net) in [("whatsapp_statuses", "whatsapp"), ("instagram_tray", "instagram")] {
                if o.contains_key(k) && (!net_ok(net) || !g.chats.is_empty()) {
                    o.remove(k);
                }
            }
            o.values_mut().for_each(|x| filter(x, g));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_say_what_they_give() {
        let reply = profile("reply").unwrap().unwrap();
        for t in ["start_chat", "manage_chat", "manage_message", "call", "login_start"] {
            assert!(!reply.iter().any(|x| x == t), "reply gives {t}");
        }
        assert!(reply.iter().any(|x| x == "send_message"));
        // The first account can be connected from a limited app on this computer, not over HTTP.
        for p in ["read", "reply", "chat", "calls"] {
            assert!(local_profile(p).unwrap().unwrap().iter().any(|x| x == "login_start"), "{p}");
            assert!(!profile(p).unwrap().unwrap().iter().any(|x| x == "login_start"), "{p}");
        }
        assert_eq!(local_profile("get_status").unwrap().unwrap(), ["get_status"], "a list is taken as it is");
        assert!(local_profile("full").unwrap().is_none());
    }

    #[test]
    fn audit_scope_and_owner() {
        // A token limited to some chats or networks reaches no journal or webhook.
        let scoped = Grant { read_only: false, chats: vec!["!a".into()], ..Default::default() };
        assert!(!scoped.allows_tool("events"));
        let net = Grant { read_only: false, networks: vec!["whatsapp".into()], ..Default::default() };
        assert!(!net.allows_tool("events"));
        // A plain --write token isn't the owner: no billing, no licence key, no files.
        let write = Grant { read_only: false, ..Default::default() };
        assert!(write.is_full() && !write.is_owner() && !write.files);
        assert!(Grant::full("main").is_owner());
        assert!(Grant { files: true, ..write }.is_owner());
    }

    #[test]
    fn grants() {
        let g = Grant { name: "n8n".into(), read_only: true, networks: vec!["whatsapp".into()], ..Default::default() };
        assert!(g.allows_tool("read_messages") && !g.allows_tool("send_message") && !g.allows_tool("mosaik_call"));
        assert!(g.allows_chat("!a", "whatsapp") && !g.allows_chat("!a", "instagram"));
        let s = Grant { name: "bot".into(), read_only: false, tools: vec!["send_message".into()], chats: vec!["!a".into()], ..Default::default() };
        assert!(s.allows_tool("send_message") && !s.allows_tool("call") && !s.allows_tool("run_script"));
        let mut v = json!({ "chats": [{ "chat_id": "!a", "network": "whatsapp" }, { "chat_id": "!b", "network": "whatsapp" }] });
        filter(&mut v, &s);
        assert_eq!(v["chats"].as_array().unwrap().len(), 1);
    }

    /// What has no chat_id is filtered too: accounts, calls, statuses.
    #[test]
    fn nothing_out_of_reach() {
        let wa = Grant { name: "wa".into(), networks: vec!["whatsapp".into()], ..Default::default() };
        let mut st = json!({ "connected": [{ "network": "whatsapp", "accounts": [{ "id": "1" }] }, { "network": "instagram", "accounts": [{ "id": "2" }] }] });
        filter(&mut st, &wa);
        assert_eq!(st["connected"].as_array().unwrap().len(), 1);
        let mut calls = json!({ "calls": [{ "call_id": "a", "network": "whatsapp" }, { "call_id": "b", "network": "telegram" }] });
        filter(&mut calls, &wa);
        assert_eq!(calls["calls"].as_array().unwrap().len(), 1);
        let mut stories = json!({ "whatsapp_statuses": [], "instagram_tray": [{ "user": "x" }] });
        filter(&mut stories, &wa);
        assert!(stories.get("instagram_tray").is_none() && stories.get("whatsapp_statuses").is_some());
        // Limited to one chat: no calls at all, no statuses.
        let one = Grant { name: "one".into(), chats: vec!["!a".into()], ..Default::default() };
        let mut ring = json!({ "calls_ringing": [{ "call_id": "a", "network": "whatsapp", "who": "Eve" }], "messages": [{ "chat_id": "!b", "network": "whatsapp" }, { "chat_id": "!a", "network": "whatsapp" }] });
        filter(&mut ring, &one);
        assert!(ring["calls_ringing"].as_array().unwrap().is_empty());
        assert_eq!(ring["messages"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn tokens_on_disk() {
        let dir = std::env::temp_dir().join(format!("mosaik-tok-{}", std::process::id()));
        let t = create(&dir, Grant { name: "a".into(), ..Default::default() }).unwrap();
        assert!(find(&dir, &t).is_some_and(|g| g.read_only));
        assert!(!std::fs::read_to_string(dir.join("tokens.json")).unwrap().contains(&t));
        assert!(create(&dir, Grant { name: "a".into(), ..Default::default() }).is_err());
        revoke(&dir, "a").unwrap();
        assert!(find(&dir, &t).is_none());
        // An unreadable tokens.json is never overwritten.
        std::fs::write(dir.join("tokens.json"), "{ broken").unwrap();
        assert!(create(&dir, Grant { name: "b".into(), ..Default::default() }).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("tokens.json")).unwrap(), "{ broken");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_audit_keeps_no_words_or_paths() {
        let dir = std::env::temp_dir().join(format!("mosaik-audit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let args = json!({ "chat_id": "!a", "text": "secret words", "path": "/home/me/private.pdf", "question": "who?", "args": { "room_id": "!b", "caption": "x" } });
        audit(&dir, "bot", "send_file", args.as_object().unwrap(), true);
        let line = std::fs::read_to_string(dir.join("audit.log")).unwrap();
        assert!(line.contains("!a") && line.contains("!b") && line.contains("path_chars"));
        assert!(!line.contains("secret") && !line.contains("private.pdf") && !line.contains("who?"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
