//! Events, the same for every network, kept in the data folder and sent to webhooks:
//!
//! - `message.received` (a new message, `from_me` when the user wrote it on another device or
//!   through mosaik-mcp), `message.updated` (edited, deleted, a poll's votes), `message.reaction`,
//!   `message.status` (sent, delivered, read, failed), `message.read` (the other side read the chat);
//! - `call.ringing`, `call.connected`, `call.ended`;
//! - `account.status` (`connected`, `connecting`, `needs_login`, `error`, `removed`), with what to
//!   do when the user must sign in again;
//! - `chat.deleted`.
//!
//! Each has a `seq` (growing, never reused), a `type`, a `time` and its `data`. The journal
//! (`events.jsonl`, 7 days) survives restarts: `events {after}` and `GET /v1/events?after=` read
//! it, and each webhook keeps its own cursor, so what happened while a webhook's server was down
//! (or mosaik-mcp was stopped) is sent once it is back, in order, at least once.
//!
//! Webhooks (MCP Agent) are signed: `X-Mosaik-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256 of
//! "<t>.<body>" with the webhook's secret>`; `X-Mosaik-Event` names the type and
//! `X-Mosaik-Delivery` the seq (to drop a duplicate). A failing server is tried again after 2 s,
//! 10 s, 1 min, 5 min, then every 15 min, for 3 days; the events are then skipped (said in
//! `webhook list`).

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::core::Core;

const FILE: &str = "events.jsonl";
const HOOKS: &str = "webhooks.json";
const KEEP_MS: i64 = 7 * 86_400_000;

pub const TYPES: [&str; 11] = [
    "message.received", "message.updated", "message.reaction", "message.status", "message.read",
    "call.ringing", "call.connected", "call.ended", "account.status", "chat.deleted", "webhook.test",
];

/// The journal: the file, and the last events in memory.
pub struct Journal {
    file: PathBuf,
    state: Mutex<(u64, VecDeque<Value>)>,
    signal: Condvar,
    /// Why the last event couldn't be written to the file (a full or read-only disk): said to
    /// those who read the journal, since a restart then loses what is only in memory.
    write_error: Mutex<Option<String>>,
}

impl Journal {
    pub fn open(dir: &Path) -> Journal {
        let file = dir.join(FILE);
        let mut last = VecDeque::new();
        let mut seq = 0;
        if let Ok(f) = std::fs::File::open(&file) {
            for line in std::io::BufReader::new(f).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    seq = seq.max(v["seq"].as_u64().unwrap_or(0));
                    last.push_back(v);
                    if last.len() > 2000 {
                        last.pop_front();
                    }
                }
            }
        }
        // Never below this start's time: a cursor from a journal that was removed still sees what comes.
        let seq = seq.max(crate::text::now_ms().max(0) as u64 * 1000);
        Journal { file, state: Mutex::new((seq, last)), signal: Condvar::new(), write_error: Mutex::new(None) }
    }

    /// Adds an event; its seq.
    pub fn append(&self, kind: &str, data: Value) -> u64 {
        let mut s = self.state.lock().unwrap();
        s.0 += 1;
        let now = crate::text::now_ms();
        let ev = json!({ "seq": s.0, "type": kind, "time": crate::text::time(now), "ts": now, "data": data });
        let written = std::fs::OpenOptions::new().create(true).append(true).open(&self.file).and_then(|mut f| {
            writeln!(f, "{ev}")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&self.file, std::fs::Permissions::from_mode(0o600));
            }
            Ok(())
        });
        let mut err = self.write_error.lock().unwrap();
        match written {
            Ok(()) => *err = None,
            Err(e) => {
                if err.is_none() {
                    log::warn!("events journal not written ({}): {e}", self.file.display());
                }
                *err = Some(e.to_string());
            }
        }
        drop(err);
        s.1.push_back(ev);
        if s.1.len() > 2000 {
            s.1.pop_front();
        }
        let seq = s.0;
        drop(s);
        self.signal.notify_all();
        seq
    }

    /// Why the journal's file isn't written now, if it isn't: the events since are in memory
    /// only (the last 2,000), lost at the next restart.
    pub fn write_error(&self) -> Option<String> {
        self.write_error.lock().unwrap().clone()
    }

    pub fn head(&self) -> u64 {
        self.state.lock().unwrap().0
    }

    /// Up to `limit` events after `after` whose type matches `filter`, waiting up to `wait` for the first.
    pub fn after(&self, after: u64, limit: usize, filter: &[String], wait: Duration) -> Vec<Value> {
        self.after_with(wait, || self.read_after(after, limit, filter))
    }

    fn after_with(&self, wait: Duration, mut read: impl FnMut() -> Vec<Value>) -> Vec<Value> {
        let deadline = std::time::Instant::now() + wait;
        loop {
            let head_before_read = self.head();
            let found = read();
            if !found.is_empty() {
                return found;
            }
            let s = self.state.lock().unwrap();
            let now = std::time::Instant::now();
            if now >= deadline {
                return vec![];
            }
            // An append between reading and acquiring this lock has already signalled.
            // Read again rather than sleeping behind a notification we missed.
            if s.0 != head_before_read {
                drop(s);
                continue;
            }
            let _ = self.signal.wait_timeout_while(s, deadline - now, |s| s.0 == head_before_read).unwrap();
        }
    }

    fn read_after(&self, after: u64, limit: usize, filter: &[String]) -> Vec<Value> {
        let ok = |v: &Value| v["seq"].as_u64().unwrap_or(0) > after && wanted(filter, v["type"].as_str().unwrap_or(""));
        let (first, recent) = {
            let s = self.state.lock().unwrap();
            let recent: Vec<Value> = s.1.iter().filter(|v| ok(v)).take(limit).cloned().collect();
            let first = s.1.front().map_or(0, |f| f["seq"].as_u64().unwrap_or(0));
            // In memory when the oldest kept there is at or before the cursor.
            if first <= after.saturating_add(1) {
                return recent;
            }
            (first, recent)
        };
        // The older ones from the file, then those in memory: the file may lack some of them
        // (it couldn't be written), or not open at all.
        let mut out: Vec<Value> = match std::fs::File::open(&self.file) {
            Ok(f) => std::io::BufReader::new(f)
                .lines()
                .map_while(Result::ok)
                .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
                .filter(|v| ok(v) && v["seq"].as_u64().unwrap_or(0) < first)
                .take(limit)
                .collect(),
            Err(_) => vec![],
        };
        out.extend(recent);
        out.truncate(limit);
        out
    }

    /// Drops what is older than 7 days (the file rewritten).
    pub fn trim(&self) {
        let cut = crate::text::now_ms() - KEEP_MS;
        let mut s = self.state.lock().unwrap();
        // Those in memory too (they are read first); the last one stays as the cursor's anchor.
        while s.1.len() > 1 && s.1.front().is_some_and(|v| v["ts"].as_i64().unwrap_or(0) < cut) {
            s.1.pop_front();
        }
        let Ok(f) = std::fs::File::open(&self.file) else { return };
        let lines: Vec<String> = std::io::BufReader::new(f).lines().map_while(Result::ok).collect();
        let kept: Vec<&String> = lines.iter().filter(|l| serde_json::from_str::<Value>(l).is_ok_and(|v| v["ts"].as_i64().unwrap_or(0) >= cut)).collect();
        if kept.len() == lines.len() {
            return;
        }
        let body: String = kept.iter().map(|l| format!("{l}\n")).collect();
        let _ = crate::fsx::write_private(&self.file, body.as_bytes());
    }
}

/// Whether `kind` is one of `filter` ("message.*", "call.ended"…; empty: all).
pub fn wanted(filter: &[String], kind: &str) -> bool {
    filter.is_empty() || filter.iter().any(|f| f == "*" || f == kind || f.strip_suffix('*').is_some_and(|p| kind.starts_with(p)))
}

// ---- From the engine's changes to events ----

/// Turns the engine's changes into events, for as long as the process runs.
pub fn start(core: Arc<Core>, journal: Arc<Journal>, rx: std::sync::mpsc::Receiver<Value>) {
    let j = journal.clone();
    let held = core.clone();
    std::thread::Builder::new()
        .name("events".into())
        .spawn(move || {
            let mut accounts: HashMap<String, String> = account_states(&core);
            let mut calls: HashMap<String, String> = HashMap::new();
            let mut trimmed = std::time::Instant::now();
            j.trim();
            loop {
                let change = match rx.recv_timeout(Duration::from_secs(3600)) {
                    Ok(c) => c,
                    // Nothing new for an hour: old events still go after their 7 days.
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        j.trim();
                        trimmed = std::time::Instant::now();
                        continue;
                    }
                    Err(_) => break,
                };
                for (kind, data) in event_of(&core, &change, &mut accounts, &mut calls) {
                    crate::wake::on_event(&core.dir, kind, &data);
                    j.append(kind, data);
                }
                if trimmed.elapsed() > Duration::from_secs(3600) {
                    j.trim();
                    trimmed = std::time::Instant::now();
                }
            }
        })
        .expect("events thread");
    let hooks = Arc::new(Hooks::load(&journal.file.parent().map(Path::to_path_buf).unwrap_or_default()));
    let hold: Hold = Arc::new(move || {
        if let Some(why) = crate::guard::paused(&held.dir) {
            return Some(format!("sending stopped ({why})"));
        }
        (held.engine.mcp_tier() < omnicore::McpTier::Agent).then(|| "the plan isn't MCP Agent".to_string())
    });
    std::thread::Builder::new().name("webhooks".into()).spawn(move || deliver(journal, hooks, hold)).expect("webhooks thread");
}

fn parse(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

/// Each account's state ("whatsapp/<id>" → state).
fn account_states(core: &Core) -> HashMap<String, String> {
    let n = core.engine.networks().map(|s| parse(&s)).unwrap_or(Value::Null);
    let mut out = HashMap::new();
    for net in n.as_array().into_iter().flatten() {
        for l in net["logins"].as_array().into_iter().flatten() {
            out.insert(format!("{}/{}", net["id"].as_str().unwrap_or(""), l["id"].as_str().unwrap_or("")), l["state"].as_str().unwrap_or("").to_string());
        }
    }
    out
}

/// The engine's account state, said the same way for every network.
fn account_status(state: &str) -> &'static str {
    match state.to_ascii_uppercase().as_str() {
        "CONNECTED" | "RUNNING" | "OK" => "connected",
        "CONNECTING" | "STARTING" | "LOGGING_IN" | "RECONNECTING" | "TRANSIENT_DISCONNECT" | "PHONE_OFFLINE" => "connecting",
        "BAD_CREDENTIALS" | "LOGGED_OUT" | "NEEDS_LOGIN" | "UNAUTHORIZED" | "EXPIRED" => "needs_login",
        "" => "removed",
        _ => "error",
    }
}

/// One message as read_messages shows it (from the chat's last ones), or its ids only.
/// One message of a chat as the engine keeps it, by its id, wherever it is in the chat (a burst
/// may have come after it), with the chat's last messages up to it. Never asks the network for
/// history (pages under 20).
pub fn find_message(core: &Core, room: &str, event: &str) -> Option<(Value, Vec<Value>)> {
    let mut tl = crate::text::timeline(&parse(&core.engine.timeline(room.to_string(), 0, 19).unwrap_or_default()));
    if !tl.iter().any(|m| m["id"] == event) {
        let ts = core.engine.message_info(room.to_string(), event.to_string()).ok().and_then(|i| parse(&i)["sent"].as_i64()).filter(|t| *t > 0)?;
        tl = crate::text::timeline(&parse(&core.engine.timeline(room.to_string(), ts + 1, 19).unwrap_or_default()));
    }
    let m = tl.iter().find(|m| m["id"] == event)?.clone();
    Some((m, tl))
}

fn message(core: &Core, room: &str, event: &str) -> Value {
    match find_message(core, room, event).map(|(m, _)| m).as_ref() {
        Some(m) => {
            let mut out = crate::text::message(m);
            out["from_me"] = json!(m["mine"] == true);
            // Sent long before it came here: history (fetched, synced), not a new message.
            if crate::text::now_ms() - m["ts"].as_i64().unwrap_or(0) > 15 * 60_000 {
                out["history"] = json!(true);
            }
            if let Some(r) = m.get("reactions") {
                out["reactions"] = r.clone();
            }
            if m["redacted"] == true {
                out["deleted"] = json!(true);
            }
            if m["edited"] == true {
                out["edited"] = json!(true);
            }
            if let Some(s) = m.get("status") {
                out["status"] = s.clone();
            }
            out
        }
        // Not a message kept here (a hidden or system event): its id only.
        None => json!({ "id": event, "unavailable": true }),
    }
}

fn chat(core: &Core, room: &str) -> Value {
    let r = parse(&core.engine.get_room(room.to_string()).unwrap_or_default());
    json!({ "chat_id": room, "name": r["name"], "network": r["network"], "account": r["login_id"], "group": r["is_dm"] != true })
}

/// Notes a call's state; whether it is a change to tell. An ended call is remembered (the last
/// ones), so a second "ended" isn't a second event; connected and active are the same.
fn call_moved(calls: &mut HashMap<String, String>, id: &str, state: &str) -> bool {
    let state = if state == "active" { "connected" } else { state };
    if calls.get(id).is_some_and(|s| s == state) {
        return false;
    }
    if calls.len() >= 500 {
        calls.retain(|_, s| s != "ended");
    }
    calls.insert(id.to_string(), state.to_string());
    true
}

fn event_of(core: &Core, change: &Value, accounts: &mut HashMap<String, String>, calls: &mut HashMap<String, String>) -> Vec<(&'static str, Value)> {
    let s = |k: &str| change[k].as_str().unwrap_or_default().to_string();
    let (room, event) = (s("room_id"), s("event_id"));
    let with = |kind: &'static str| -> Vec<(&'static str, Value)> {
        let mut d = chat(core, &room);
        d["message"] = message(core, &room, &event);
        vec![(kind, d)]
    };
    match change["kind"].as_str().unwrap_or("") {
        "event" if !room.is_empty() && !event.is_empty() => with("message.received"),
        "event_update" if !room.is_empty() && !event.is_empty() => with("message.updated"),
        "reaction" if !room.is_empty() && !event.is_empty() => with("message.reaction"),
        "message_status" if !room.is_empty() && !event.is_empty() => with("message.status"),
        "receipt" if !room.is_empty() => vec![("message.read", chat(core, &room))],
        "room_deleted" if !room.is_empty() => vec![("chat.deleted", json!({ "chat_id": room, "network": change["network"] }))],
        "call" => {
            let d = &change["data"];
            let id = d["id"].as_str().unwrap_or_default().to_string();
            let state = d["state"].as_str().unwrap_or_default().to_string();
            if id.is_empty() || !call_moved(calls, &id, &state) {
                return vec![];
            }
            let kind = match state.as_str() {
                "ringing" => "call.ringing",
                "connected" | "active" => "call.connected",
                "ended" => "call.ended",
                _ => return vec![],
            };
            vec![(kind, json!({ "call_id": id, "network": change["network"], "who": d["name"], "outgoing": d["outgoing"], "video": d["video"], "reason": d["reason"] }))]
        }
        "bridge_state" | "accounts" => {
            let now = account_states(core);
            let mut out = vec![];
            for (k, state) in &now {
                if accounts.get(k) != Some(state) {
                    let (net, id) = k.split_once('/').unwrap_or((k, ""));
                    let status = account_status(state);
                    let mut d = json!({ "network": net, "account": id, "status": status, "engine_state": state });
                    if status == "needs_login" {
                        d["action"] = json!(format!("sign in again: mosaik-mcp login {net} (or the connection page)"));
                    }
                    out.push(("account.status", d));
                }
            }
            for k in accounts.keys().filter(|k| !now.contains_key(*k)) {
                let (net, id) = k.split_once('/').unwrap_or((k, ""));
                out.push(("account.status", json!({ "network": net, "account": id, "status": "removed" })));
            }
            *accounts = now;
            out
        }
        _ => vec![],
    }
}

// ---- Webhooks ----

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Hook {
    pub id: String,
    pub url: String,
    /// The types it gets ("message.*", "call.ended"…); empty: all.
    #[serde(default)]
    pub events: Vec<String>,
    pub secret: String,
    /// The last seq delivered (or skipped).
    #[serde(default)]
    pub cursor: u64,
    #[serde(default)]
    pub created: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_error: String,
    /// Since when it fails (ms), 0 when it works.
    #[serde(default)]
    pub failing_since: i64,
    #[serde(default)]
    pub skipped: u64,
    #[serde(default)]
    pub delivered: u64,
    /// The events given up after 3 days of failures (their seq; 1000 at most), sent again by
    /// `webhook replay` while the journal still has them (7 days).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dead: Vec<u64>,
    /// The events put aside that were gone from the journal (over 7 days) when a replay came.
    #[serde(default)]
    pub lost: u64,
    /// When a replay was last asked for (ms; by the CLI or the tool), and the last one done by the
    /// process that delivers: a replay is done once, whatever the order the two write the file in.
    #[serde(default)]
    pub replay_asked: i64,
    #[serde(default)]
    pub replay_done: i64,
}

pub struct Hooks {
    dir: PathBuf,
    file: PathBuf,
    list: Mutex<Vec<Hook>>,
}

/// The webhooks file: absent is none; there but unreadable is an error (never taken for none,
/// which a save would then make true).
fn read_hooks(file: &Path) -> Result<Vec<Hook>, String> {
    match std::fs::read(file) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} can't be read ({e}); fix or remove it.", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("{} can't be read ({e}).", file.display())),
    }
}

impl Hooks {
    pub fn load(dir: &Path) -> Hooks {
        let file = dir.join(HOOKS);
        let list = read_hooks(&file).unwrap_or_default();
        Hooks { dir: dir.to_path_buf(), file, list: Mutex::new(list) }
    }

    fn save(&self, list: &[Hook]) -> Result<(), String> {
        crate::fsx::write_private(&self.file, &serde_json::to_vec_pretty(list).unwrap_or_default()).map_err(|e| format!("{}: {e}", self.file.display()))
    }

    /// The hooks as kept on disk now (another process may have changed them). False when the
    /// file can't be read: the list in memory is kept as it was.
    fn reload(&self) -> bool {
        let Ok(disk) = read_hooks(&self.file) else { return false };
        let mut list = self.list.lock().unwrap();
        // Kept: this process's cursors and errors for the hooks still there.
        let mine: HashMap<String, Hook> = list.drain(..).map(|h| (h.id.clone(), h)).collect();
        *list = disk
            .into_iter()
            .map(|d| match mine.get(&d.id) {
                Some(m) if m.cursor >= d.cursor => Hook { url: d.url, events: d.events, secret: d.secret, replay_asked: d.replay_asked.max(m.replay_asked), replay_done: d.replay_done.max(m.replay_done), ..m.clone() },
                _ => d,
            })
            .collect();
        true
    }

    /// This process's state written, merged with the file under the lock other processes use too.
    fn persist(&self) {
        let r = crate::fsx::locked(&self.dir, HOOKS, || {
            if self.reload() {
                let all = self.list.lock().unwrap().clone();
                if let Err(e) = self.save(&all) {
                    log::warn!("webhooks not saved: {e}");
                }
            }
        });
        if let Err(e) = r {
            log::warn!("webhooks not saved: {e}");
        }
    }
}

/// A change to the webhooks file by itself (CLI, tool): read, changed and written under the lock.
fn change<T>(dir: &Path, f: impl FnOnce(&mut Vec<Hook>) -> Result<T, String>) -> Result<T, String> {
    let file = dir.join(HOOKS);
    crate::fsx::locked(dir, HOOKS, || {
        let mut list = read_hooks(&file)?;
        let out = f(&mut list)?;
        crate::fsx::write_private(&file, &serde_json::to_vec_pretty(&list).unwrap_or_default()).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(out)
    })
    .map_err(|e| e.to_string())?
}

/// http:// only to this computer or the local network: anywhere else the messages would cross
/// the internet unencrypted.
fn local_host(url: &str) -> bool {
    let rest = url.trim_start_matches("http://");
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = host_port.rsplit_once('@').map_or(host_port, |(_, h)| h);
    let host = if let Some(v6) = host_port.strip_prefix('[') { v6.split(']').next().unwrap_or("") } else { host_port.split(':').next().unwrap_or("") }.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host.ends_with(".lan") || host.ends_with(".internal") || host.ends_with(".home.arpa") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local() || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1])),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
        Err(_) => false,
    }
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    // No secure randomness: no secret at all rather than a guessable one.
    getrandom::getrandom(&mut b).expect("the system's secure random numbers");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Adds a webhook from now on (`from_seq`: from that seq instead). Its secret, shown once.
pub fn add(dir: &Path, url: &str, events: Vec<String>, from_seq: u64) -> Result<Hook, String> {
    if !(url.starts_with("https://") || (url.starts_with("http://") && local_host(url))) {
        return Err("The webhook's address must start with https:// (http:// only to this computer or your local network).".into());
    }
    if let Some(bad) = events.iter().find(|e| !(e.as_str() == "*" || TYPES.iter().any(|t| wanted(&[e.to_string()], t)))) {
        return Err(format!("Unknown event {bad:?}: {} (or a prefix with *, like message.*).", TYPES.join(", ")));
    }
    change(dir, |list| {
        if list.len() >= 20 {
            return Err("20 webhooks at most.".into());
        }
        let hook = Hook { id: format!("wh_{}", random_hex(6)), url: url.into(), events, secret: format!("whsec_{}", random_hex(24)), cursor: from_seq, created: crate::text::time(crate::text::now_ms()), ..Default::default() };
        list.push(hook.clone());
        Ok(hook)
    })
}

/// Removes a webhook: Ok(false) when there was none with this id.
pub fn remove(dir: &Path, id: &str) -> Result<bool, String> {
    change(dir, |list| {
        let before = list.len();
        list.retain(|x| x.id != id);
        Ok(list.len() != before)
    })
}

/// The seq of the newest event written in the journal file (0 without one): where a webhook added
/// from another process starts. Never the time-based start of a new Journal, which can be far
/// ahead of the seqs the running mosaik-mcp gives.
pub fn last_seq(dir: &Path) -> u64 {
    let Ok(f) = std::fs::File::open(dir.join(FILE)) else { return 0 };
    std::io::BufReader::new(f).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str::<Value>(&l).ok()?["seq"].as_u64()).max().unwrap_or(0)
}

/// The webhooks as shown: never their secret.
pub fn list(dir: &Path) -> Vec<Value> {
    Hooks::load(dir)
        .list
        .lock()
        .unwrap()
        .iter()
        .map(|h| {
            json!({
                "id": h.id, "url": h.url, "events": if h.events.is_empty() { vec!["*".to_string()] } else { h.events.clone() },
                "delivered": h.delivered, "cursor": h.cursor, "created": h.created, "put_aside": h.dead.len(),
                "failing_since": (h.failing_since > 0).then(|| crate::text::time(h.failing_since)),
                "last_error": (!h.last_error.is_empty()).then(|| h.last_error.clone()),
                "put_aside_ever": h.skipped,
                "replay_waiting": h.replay_asked > h.replay_done,
                "lost_after_7_days": (h.lost > 0).then_some(h.lost),
            })
        })
        .collect()
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> String {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let (mut ipad, mut opad) = ([0x36u8; 64], [0x5cu8; 64]);
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let inner = Sha256::new().chain_update(ipad).chain_update(msg).finalize();
    let out = Sha256::new().chain_update(opad).chain_update(inner).finalize();
    out.iter().map(|b| format!("{b:02x}")).collect()
}

/// The signature header of a body.
pub fn signature(secret: &str, t: i64, body: &str) -> String {
    format!("t={t},v1={}", hmac_sha256(secret.as_bytes(), format!("{t}.{body}").as_bytes()))
}

/// Sends one event; Ok when the server answered 2xx.
fn post(h: &Hook, ev: &Value) -> Result<(), String> {
    let body = ev.to_string();
    let t = crate::text::now_ms() / 1000;
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(15))).build().into();
    let r = agent
        .post(&h.url)
        .header("content-type", "application/json")
        .header("user-agent", concat!("mosaik-mcp/", env!("CARGO_PKG_VERSION")))
        .header("x-mosaik-event", ev["type"].as_str().unwrap_or(""))
        .header("x-mosaik-delivery", &ev["seq"].to_string())
        .header("x-mosaik-signature", &signature(&h.secret, t, &body))
        .send(body)
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    if (200..300).contains(&status) { Ok(()) } else { Err(format!("HTTP {status}")) }
}

/// One test event POSTed to a webhook now.
pub fn test(dir: &Path, id: &str) -> Result<(), String> {
    let h = Hooks::load(dir);
    let hook = h.list.lock().unwrap().iter().find(|x| x.id == id).cloned().ok_or("No such webhook.")?;
    post(&hook, &json!({ "seq": 0, "type": "webhook.test", "time": crate::text::time(crate::text::now_ms()), "data": { "webhook": id } }))
}

const RETRY: [u64; 4] = [2, 10, 60, 300];

/// The events waiting for one webhook, in order, until one fails; then a replay if asked.
/// `go` says, before each send, whether it may go (the hook still there, sending not stopped).
/// Returns the hook as it is now, whether it changed, whether its last try failed.
fn deliver_one(journal: &Journal, mut h: Hook, go: &dyn Fn() -> bool) -> (Hook, bool, bool) {
    let mut changed = false;
    let mut failed = false;
    for ev in journal.read_after(h.cursor, 50, &[]) {
        let seq = ev["seq"].as_u64().unwrap_or(0);
        if !wanted(&h.events, ev["type"].as_str().unwrap_or("")) {
            h.cursor = seq;
            changed = true;
            continue;
        }
        if !go() {
            return (h, changed, false);
        }
        match post(&h, &ev) {
            Ok(()) => {
                h.cursor = seq;
                h.delivered += 1;
                h.failing_since = 0;
                h.last_error.clear();
                changed = true;
                failed = false;
            }
            Err(e) => {
                let now = crate::text::now_ms();
                if h.failing_since == 0 {
                    h.failing_since = now;
                }
                h.last_error = e;
                changed = true;
                // Failing for 3 days: each event is tried once and put aside (webhook replay sends
                // it again), so the newest ones still go as soon as the address answers.
                if now - h.failing_since <= 3 * 86_400_000 {
                    return (h, true, true);
                }
                h.cursor = seq;
                h.skipped += 1;
                h.dead.push(seq);
                if h.dead.len() > 1000 {
                    h.dead.remove(0);
                    h.lost += 1;
                }
                failed = true;
            }
        }
    }
    if h.replay_asked > h.replay_done && !failed {
        changed = true;
        let mut kept = vec![];
        let dead = std::mem::take(&mut h.dead);
        let mut left = dead.into_iter();
        // Stopped by a pause (sending stopped, the hook removed): the replay isn't done, it
        // goes on once deliveries resume.
        let mut paused = false;
        for seq in left.by_ref() {
            if !go() {
                kept.push(seq);
                paused = true;
                break;
            }
            // Gone from the journal (over 7 days): counted as lost.
            let Some(ev) = journal.read_after(seq.saturating_sub(1), 1, &[]).into_iter().find(|e| e["seq"].as_u64() == Some(seq)) else {
                h.lost += 1;
                continue;
            };
            match post(&h, &ev) {
                Ok(()) => h.delivered += 1,
                Err(e) => {
                    // The address fails again: the rest stays put aside for the next replay.
                    h.last_error = e;
                    kept.push(seq);
                    failed = true;
                    break;
                }
            }
        }
        kept.extend(left);
        h.dead = kept;
        if !paused {
            h.replay_done = h.replay_asked;
        }
    }
    (h, changed, failed)
}

/// Asks for the events put aside to be sent again (by the process delivering them). How many.
pub fn replay(dir: &Path, id: &str) -> Result<usize, String> {
    change(dir, |list| {
        let hook = list.iter_mut().find(|x| x.id == id).ok_or("No such webhook.")?;
        let n = hook.dead.len();
        if n > 0 {
            hook.replay_asked = crate::text::now_ms().max(hook.replay_done + 1);
        }
        Ok(n)
    })
}

/// Why deliveries wait now, if they do: sending stopped (mosaik-mcp panic) or the plan no longer
/// MCP Agent. Nothing is lost meanwhile: the events wait in the journal (7 days).
pub type Hold = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// One thread per webhook: a slow or failing address never holds the others back. This one looks
/// at the file every few seconds and starts a thread for each new webhook; a thread ends when its
/// webhook is removed.
fn deliver(journal: Arc<Journal>, hooks: Arc<Hooks>, hold: Hold) {
    let running: Arc<Mutex<std::collections::HashSet<String>>> = Arc::default();
    loop {
        hooks.reload();
        let ids: Vec<String> = hooks.list.lock().unwrap().iter().map(|h| h.id.clone()).collect();
        for id in ids {
            if !running.lock().unwrap().insert(id.clone()) {
                continue;
            }
            let (journal, hooks, hold, running) = (journal.clone(), hooks.clone(), hold.clone(), running.clone());
            let name = format!("webhook {id}");
            let started = std::thread::Builder::new().name(name).spawn({
                let id = id.clone();
                let running = running.clone();
                move || {
                    deliver_to(&journal, &hooks, &hold, &id);
                    running.lock().unwrap().remove(&id);
                }
            });
            if started.is_err() {
                running.lock().unwrap().remove(&id);
            }
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

fn deliver_to(journal: &Journal, hooks: &Hooks, hold: &Hold, id: &str) {
    let mut tries = 0usize;
    let mut next = std::time::Instant::now();
    loop {
        let Some(h) = hooks.list.lock().unwrap().iter().find(|x| x.id == id).cloned() else { return };
        let head = journal.head();
        let due = std::time::Instant::now() >= next && hold().is_none();
        if due {
            let go = || hold().is_none() && hooks.list.lock().unwrap().iter().any(|x| x.id == id);
            let (h, changed, failed) = deliver_one(journal, h, &go);
            if failed {
                next = std::time::Instant::now() + Duration::from_secs(*RETRY.get(tries).unwrap_or(&900));
                tries += 1;
            } else {
                tries = 0;
            }
            {
                let mut all = hooks.list.lock().unwrap();
                let Some(x) = all.iter_mut().find(|x| x.id == id) else { return };
                // What this thread owns; the address, types and replay asked stay as read from the file.
                x.cursor = h.cursor;
                x.delivered = h.delivered;
                x.failing_since = h.failing_since;
                x.last_error = h.last_error;
                x.skipped = h.skipped;
                x.dead = h.dead;
                x.lost = h.lost;
                x.replay_done = x.replay_done.max(h.replay_done);
            }
            if changed {
                hooks.persist();
            }
        }
        // Woken by a new event, or every few seconds (retries, a replay asked, a removal).
        let s = journal.state.lock().unwrap();
        let _ = journal.signal.wait_timeout_while(s, Duration::from_secs(5), |s| s.0 == head).unwrap();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn append_between_scan_and_wait_is_seen_immediately() {
        let dir = std::env::temp_dir().join(format!("mosaik-events-race-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let journal = super::Journal::open(&dir);
        let head = journal.head();
        let started = std::time::Instant::now();
        let mut scans = 0;
        let rows = journal.after_with(std::time::Duration::from_secs(5), || {
            let rows = journal.read_after(head, 10, &[]);
            if scans == 0 {
                assert!(rows.is_empty());
                journal.append("account.status", serde_json::json!({"fixture":true}));
            }
            scans += 1;
            rows
        });
        assert_eq!(scans, 2);
        assert_eq!(rows[0]["seq"], head + 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(dir);
    }

    use super::*;

    #[test]
    fn signature_is_hmac_sha256() {
        // RFC 4231, test case 2.
        assert_eq!(hmac_sha256(b"Jefe", b"what do ya want for nothing?"), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert!(signature("whsec_x", 1700000000, "{}").starts_with("t=1700000000,v1="));
    }

    #[test]
    fn filters_and_the_journal() {
        assert!(wanted(&[], "call.ended"));
        assert!(wanted(&["message.*".into()], "message.read"));
        assert!(!wanted(&["message.*".into()], "call.ended"));
        let dir = std::env::temp_dir().join(format!("mosaik-events-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let j = Journal::open(&dir);
        let a = j.append("message.received", json!({ "n": 1 }));
        let b = j.append("call.ended", json!({ "n": 2 }));
        assert!(b > a);
        assert_eq!(j.after(a, 10, &[], Duration::ZERO).len(), 1);
        assert_eq!(j.after(0, 10, &["message.*".into()], Duration::ZERO).len(), 1);
        // A restart reads the file back: same seqs, and new ones after them.
        let j2 = Journal::open(&dir);
        assert_eq!(j2.after(a, 10, &[], Duration::ZERO)[0]["seq"], b);
        assert!(j2.append("chat.deleted", json!({})) > b);
        assert!(add(&dir, "ftp://x", vec![], 0).is_err());
        assert!(add(&dir, "https://x.example/h", vec!["nope.*".into()], 0).is_err());
        let h = add(&dir, "https://x.example/h", vec!["message.*".into()], 0).unwrap();
        assert!(h.secret.starts_with("whsec_"));
        assert!(list(&dir)[0].get("secret").is_none());
        assert_eq!(remove(&dir, &h.id), Ok(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plain_http_only_nearby() {
        for u in ["http://localhost:8080/h", "http://127.0.0.1/h", "http://192.168.1.20:5678/webhook", "http://10.0.0.2/x", "http://nas.local/h", "http://[::1]:9000/", "http://100.100.1.1/h"] {
            assert!(local_host(u), "{u}");
        }
        for u in ["http://example.com/h", "http://8.8.8.8/h", "http://user@evil.com/h", "http://192.168.1.2.evil.com/"] {
            assert!(!local_host(u), "{u}");
        }
    }

    #[test]
    fn a_webhook_from_the_cli_follows_the_running_journal() {
        let dir = std::env::temp_dir().join(format!("mosaik-events-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The running one, started long ago: its seqs are far below a new start's.
        let running = Journal { file: dir.join(FILE), state: Mutex::new((1_000, VecDeque::new())), signal: Condvar::new(), write_error: Mutex::new(None) };
        running.append("message.received", json!({}));
        let from = last_seq(&dir);
        assert_eq!(from, 1_001);
        let next = running.append("message.received", json!({ "n": 2 }));
        assert_eq!(running.read_after(from, 10, &[]).len(), 1, "the next event is after the cursor");
        assert!(next > from);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_call_ends_once() {
        let mut c = HashMap::new();
        assert!(call_moved(&mut c, "1", "ringing"));
        assert!(call_moved(&mut c, "1", "active"));
        assert!(!call_moved(&mut c, "1", "connected"), "the same as active");
        assert!(call_moved(&mut c, "1", "ended"));
        assert!(!call_moved(&mut c, "1", "ended"));
        for i in 0..2000 {
            call_moved(&mut c, &format!("x{i}"), "ended");
        }
        assert!(c.len() <= 500);
    }

    #[test]
    fn a_replay_stopped_by_a_pause_goes_on_later() {
        let dir = std::env::temp_dir().join(format!("mosaik-events-replay-pause-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let journal = Journal::open(&dir);
        let mut h = add(&dir, "https://x.example/h", vec![], 0).unwrap();
        h.cursor = journal.head();
        h.dead = vec![journal.head().saturating_sub(5)];
        h.replay_asked = 10;
        let (h, _, failed) = deliver_one(&journal, h, &|| false);
        assert!(!failed);
        assert_eq!(h.dead.len(), 1, "nothing sent, nothing lost");
        assert!(h.replay_asked > h.replay_done, "the replay is still asked for");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_journal_that_cannot_be_written_says_so() {
        let dir = std::env::temp_dir().join(format!("mosaik-events-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let j = Journal::open(&dir);
        j.append("chat.deleted", json!({}));
        assert_eq!(j.write_error(), None);
        // The file replaced by a folder: appending to it fails.
        std::fs::remove_file(dir.join(FILE)).unwrap();
        std::fs::create_dir(dir.join(FILE)).unwrap();
        j.append("chat.deleted", json!({}));
        assert!(j.write_error().is_some());
        assert_eq!(j.after(0, 10, &[], Duration::ZERO).len(), 2, "kept in memory all the same");
        std::fs::remove_dir(dir.join(FILE)).unwrap();
        j.append("chat.deleted", json!({}));
        assert_eq!(j.write_error(), None, "said again once it works");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_replay_is_done_once() {
        let dir = std::env::temp_dir().join(format!("mosaik-events-replay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let h = add(&dir, "https://x.example/h", vec![], 0).unwrap();
        change(&dir, |l| {
            l[0].dead = vec![5];
            Ok(())
        })
        .unwrap();
        let hooks = Hooks::load(&dir);
        assert_eq!(replay(&dir, &h.id), Ok(1));
        assert!(hooks.reload());
        let asked = hooks.list.lock().unwrap()[0].replay_asked;
        assert!(asked > 0);
        // The deliverer did it; the file still says asked: done is kept, never done twice.
        hooks.list.lock().unwrap()[0].replay_done = asked;
        assert!(hooks.reload());
        let x = hooks.list.lock().unwrap()[0].clone();
        assert!(x.replay_asked <= x.replay_done);
        hooks.persist();
        assert!(!list(&dir)[0]["replay_waiting"].as_bool().unwrap());
        // An unreadable file is never taken for none.
        std::fs::write(dir.join(HOOKS), b"{oops").unwrap();
        assert!(!hooks.reload());
        assert!(add(&dir, "https://y.example/h", vec![], 0).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn account_states_said_alike() {
        assert_eq!(account_status("CONNECTED"), "connected");
        assert_eq!(account_status("BAD_CREDENTIALS"), "needs_login");
        assert_eq!(account_status("TRANSIENT_DISCONNECT"), "connecting");
        assert_eq!(account_status("PHONE_OFFLINE"), "connecting");
        assert_eq!(account_status("NOT_VERIFIED"), "error");
    }

    #[test]
    fn webhooks_are_signed_retried_and_in_order() {
        use std::io::{BufRead, BufReader, Read, Write};
        let dir = std::env::temp_dir().join(format!("mosaik-hooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A server that fails the first request, then takes the rest.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/hook", l.local_addr().unwrap());
        let got = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));
        let g = got.clone();
        std::thread::spawn(move || {
            for (n, c) in l.incoming().flatten().enumerate() {
                let mut r = BufReader::new(c.try_clone().unwrap());
                let (mut len, mut sig, mut seq) = (0usize, String::new(), String::new());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let lower = h.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    if lower.starts_with("x-mosaik-signature:") {
                        sig = h.split_once(':').unwrap().1.trim().to_string();
                    }
                    if lower.starts_with("x-mosaik-delivery:") {
                        seq = h.split_once(':').unwrap().1.trim().to_string();
                    }
                    if h == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0u8; len];
                r.read_exact(&mut body).unwrap();
                let status = if n == 0 { "500 Internal Server Error" } else { "200 OK" };
                if n > 0 {
                    g.lock().unwrap().push((seq, sig, String::from_utf8(body).unwrap()));
                }
                let mut c = c;
                let _ = write!(c, "HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            }
        });
        let journal = Arc::new(Journal::open(&dir));
        let hook = add(&dir, &url, vec!["message.*".into()], last_seq(&dir)).unwrap();
        let a = journal.append("message.received", json!({ "n": 1 }));
        journal.append("call.ended", json!({}));
        let b = journal.append("message.reaction", json!({ "n": 2 }));
        let hooks = Arc::new(Hooks::load(&dir));
        let j = journal.clone();
        std::thread::spawn(move || deliver(j, hooks, Arc::new(|| None)));
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while got.lock().unwrap().len() < 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        let got = got.lock().unwrap().clone();
        assert_eq!(got.len(), 2, "both messages, after the failed first try; not the call");
        assert_eq!(got[0].0, a.to_string());
        assert_eq!(got[1].0, b.to_string());
        let (t, _) = got[0].1.trim_start_matches("t=").split_once(',').unwrap();
        assert_eq!(got[0].1, signature(&hook.secret, t.parse().unwrap(), &got[0].2), "signed with the secret");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
