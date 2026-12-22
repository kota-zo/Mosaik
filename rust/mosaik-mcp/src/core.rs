//! The engine, opened once for the process: its own data folder (never the desktop app's, which
//! keeps its own sessions), its data key in the system keyring, and a feed of the messages that
//! arrive, for `wait_for_messages`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use omnicore::{ChangeListener, Engine};
use serde_json::{Value, json};

const SERVICE: &str = "Mosaik";
/// Not the desktop app's key: the two keep apart data.
const USER: &str = "mcp-vault";

/// Where the engine keeps its data: `--data-dir`, else MOSAIK_MCP_DATA, else the user's data
/// folder (`~/.local/share/mosaik-mcp`, `%APPDATA%\mosaik-mcp`, `~/Library/Application Support/mosaik-mcp`).
pub fn data_dir(flag: Option<PathBuf>) -> PathBuf {
    if let Some(d) = flag.or_else(|| std::env::var_os("MOSAIK_MCP_DATA").filter(|v| !v.is_empty()).map(PathBuf::from)) {
        // Absolute: setup writes it into AI apps' settings, which start from other folders.
        return std::path::absolute(&d).unwrap_or(d);
    }
    data_dir_default()
}

/// The data folder when nothing chooses another.
pub fn data_dir_default() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    base.unwrap_or_else(|| PathBuf::from(".")).join("mosaik-mcp")
}

/// A message (or other change to a chat) that came in, as the engine announced it.
#[derive(Clone, Debug)]
pub struct Arrival {
    pub seq: u64,
    pub room_id: String,
    pub event_id: String,
    pub network: String,
    /// When it came here (ms): a message is judged new or old by it, not by when it is read.
    pub at: i64,
}

/// The last changes, for `wait_for_messages`.
pub struct Feed {
    /// The first seq of this start.
    born: u64,
    state: Mutex<(u64, VecDeque<Arrival>)>,
    signal: Condvar,
}

impl Default for Feed {
    /// Numbered from this start's time (ms × 1000, under 2^53): a cursor kept from before a
    /// restart is below every new change, so none is missed.
    fn default() -> Self {
        let born = crate::text::now_ms().max(0) as u64 * 1000;
        Feed { born, state: Mutex::new((born, VecDeque::new())), signal: Condvar::new() }
    }
}

impl Feed {
    /// Whether changes after `after` may be missing: the cursor is from before this start (what
    /// came meanwhile isn't here), or more came than the 500 kept.
    pub fn gap(&self, after: u64) -> bool {
        let s = self.state.lock().unwrap();
        after < self.born || s.1.front().is_some_and(|f| after + 1 < f.seq)
    }

    fn push(&self, room_id: String, event_id: String, network: String) {
        let mut s = self.state.lock().unwrap();
        s.0 += 1;
        let seq = s.0;
        s.1.push_back(Arrival { seq, room_id, event_id, network, at: crate::text::now_ms() });
        while s.1.len() > 500 {
            s.1.pop_front();
        }
        self.signal.notify_all();
    }

    /// The sequence number of the newest change.
    pub fn head(&self) -> u64 {
        self.state.lock().unwrap().0
    }

    /// The changes after `after`, waiting up to `timeout` for the first one.
    pub fn wait_after(&self, after: u64, timeout: Duration) -> Vec<Arrival> {
        let deadline = Instant::now() + timeout;
        let mut s = self.state.lock().unwrap();
        loop {
            let found: Vec<Arrival> = s.1.iter().filter(|a| a.seq > after).cloned().collect();
            if !found.is_empty() {
                return found;
            }
            let now = Instant::now();
            if now >= deadline {
                return vec![];
            }
            s = self.signal.wait_timeout(s, deadline - now).unwrap().0;
        }
    }
}

/// The calls as the engine last told them (`{id, network, state, name, outgoing, video, reason}`),
/// ended ones kept a while so their end can be read.
#[derive(Default)]
pub struct CallBoard {
    state: Mutex<(u64, std::collections::HashMap<String, Value>)>,
    signal: Condvar,
}

impl CallBoard {
    fn set(&self, data: Value) {
        let Some(id) = data["id"].as_str().map(str::to_string) else { return };
        let mut s = self.state.lock().unwrap();
        s.0 += 1;
        let mut data = data;
        data["changed"] = json!(crate::text::now_ms());
        s.1.insert(id, data);
        // Ended calls go after 10 minutes.
        let now = crate::text::now_ms();
        s.1.retain(|_, c| c["state"] != "ended" || now - c["changed"].as_i64().unwrap_or(0) < 600_000);
        self.signal.notify_all();
    }

    pub fn get(&self, id: &str) -> Option<Value> {
        self.state.lock().unwrap().1.get(id).cloned()
    }

    pub fn all(&self) -> Vec<Value> {
        self.state.lock().unwrap().1.values().cloned().collect()
    }

    pub fn head(&self) -> u64 {
        self.state.lock().unwrap().0
    }

    /// Waits up to `timeout` for a change after `after`.
    pub fn wait_after(&self, after: u64, timeout: Duration) -> u64 {
        let s = self.state.lock().unwrap();
        let (s, _) = self.signal.wait_timeout_while(s, timeout, |s| s.0 <= after).unwrap();
        s.0
    }
}

struct Listener {
    feed: Arc<Feed>,
    calls: Arc<CallBoard>,
    /// Every change, for the events journal (events.rs).
    raw: std::sync::mpsc::Sender<Value>,
}

impl ChangeListener for Listener {
    fn on_change(&self, change_json: String) {
        let Ok(v) = serde_json::from_str::<Value>(&change_json) else { return };
        if v["private"] != true && matches!(v["kind"].as_str(), Some("event" | "event_update" | "reaction" | "message_status" | "receipt" | "room_deleted" | "call" | "bridge_state" | "accounts")) {
            let _ = self.raw.send(v.clone());
        }
        if v["kind"] == "call" && v["private"] != true {
            self.calls.set(v["data"].clone());
            // Wakes wait_for_messages: a call rings (no chat, no message).
            self.feed.push(String::new(), String::new(), v["network"].as_str().unwrap_or_default().to_string());
            return;
        }
        if v["kind"] != "event" {
            return;
        }
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        if !s("room_id").is_empty() {
            self.feed.push(s("room_id"), s("event_id"), s("network"));
        }
    }
}

pub struct Core {
    pub engine: Arc<Engine>,
    pub feed: Arc<Feed>,
    pub calls: Arc<CallBoard>,
    pub dir: PathBuf,
    /// What was sent, held to the send limits (tools and broadcasts alike).
    pub sends: crate::guard::Sends,
    /// Why the data is kept unencrypted, when the keyring can't be used.
    pub keyring_note: Option<String>,
    /// The events journal (message.received, call.ended, account.status…), kept in the folder.
    pub events: Arc<crate::events::Journal>,
    /// The engine's changes for the journal, taken once by events::start.
    pub raw: Mutex<Option<std::sync::mpsc::Receiver<Value>>>,
}

/// Opens the engine (blocking: call it off the async runtime).
pub fn open(dir: PathBuf) -> Result<Core, String> {
    crate::fsx::private_dir(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    // Sessions and keys live here: this user only, also for a folder made by an older version.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    // Sign-in windows' profiles (cookies) left by a run that was killed.
    crate::browser::sweep(&dir, Duration::from_secs(3600));
    omnicore::set_app_version(format!("mcp-{}", env!("CARGO_PKG_VERSION")));
    let (key, keyring_note) = match vault_key() {
        Ok(k) => (Some(k), None),
        Err(e) => (None, Some(e)),
    };
    // A new folder isn't started unencrypted because the keyring is missing or still locked (a
    // service that starts before the session is unlocked): only when the user says so.
    if key.is_none() && !dir.join("inbox.db").exists() && std::env::var_os("MOSAIK_MCP_NO_KEYRING").is_none() {
        return Err(format!(
            "{}. Nothing was created. Unlock the system keyring (or start its service) and try again; on a server without one, set MOSAIK_MCP_NO_KEYRING=1 to keep the data unencrypted (protected by the folder's permissions only).",
            keyring_note.as_deref().unwrap_or("system keyring unavailable").trim_end_matches(": data kept unencrypted")
        ));
    }
    if let Some(bytes) = key.as_deref().and_then(key_bytes)
        && let Err(e) = omnicore::set_storage_key(bytes.to_vec())
    {
        log::warn!("data key refused: {e}");
    }
    // Licences tied to this computer: a copied install-id and premium.json are for another one.
    if let Some(bytes) = key.as_deref().and_then(key_bytes) {
        omnicore::bind_install(bytes);
    }
    let feed = Arc::new(Feed::default());
    let calls = Arc::new(CallBoard::default());
    let (raw_tx, raw_rx) = std::sync::mpsc::channel();
    let engine = Engine::open(dir.to_string_lossy().to_string(), Arc::new(Listener { feed: feed.clone(), calls: calls.clone(), raw: raw_tx })).map_err(|e| {
        let e = e.to_string();
        if key.is_none() && e.contains(omnicore::at_rest::LOCKED) {
            "The system keyring is locked or unavailable, and mosaik-mcp's data is encrypted with its key. Nothing was deleted: unlock the keyring (or start its service), then try again.".to_string()
        } else {
            e
        }
    })?;
    engine.set_locale(locale());
    match &key {
        Some(k) => {
            if let Err(e) = engine.link_set_vault_key(k.clone()) {
                log::warn!("vault key refused: {e}");
            }
        }
        None if engine.has_sealed_logins() => {
            return Err("The system keyring is locked or unavailable, and the stored logins are sealed with its key. Unlock it, then try again.".into());
        }
        None => {}
    }
    engine.link_set_name(format!("{} (AI)", device_name()));
    let sends = crate::guard::Sends::load(&dir);
    let events = Arc::new(crate::events::Journal::open(&dir));
    Ok(Core { engine, feed, calls, dir, sends, keyring_note, events, raw: Mutex::new(Some(raw_rx)) })
}

/// An engine on an empty folder for the tests: no keyring touched, no account.
#[cfg(test)]
pub fn open_test(name: &str) -> Core {
    let dir = std::env::temp_dir().join(format!("mosaik-core-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (feed, calls) = (Arc::new(Feed::default()), Arc::new(CallBoard::default()));
    let (raw_tx, raw_rx) = std::sync::mpsc::channel();
    let engine = Engine::open(dir.to_string_lossy().to_string(), Arc::new(Listener { feed: feed.clone(), calls: calls.clone(), raw: raw_tx })).unwrap();
    let sends = crate::guard::Sends::load(&dir);
    let events = Arc::new(crate::events::Journal::open(&dir));
    Core { engine, feed, calls, dir, sends, keyring_note: None, events, raw: Mutex::new(Some(raw_rx)) }
}

/// The key (64 hex digits) from the keyring, made the first time.
fn vault_key() -> Result<String, String> {
    // Servers without a keyring (headless, containers) and tests.
    if std::env::var_os("MOSAIK_MCP_NO_KEYRING").is_some() {
        return Err("MOSAIK_MCP_NO_KEYRING set: data kept unencrypted".into());
    }
    let entry = keyring::Entry::new(SERVICE, USER).map_err(|e| format!("system keyring unavailable ({e}): data kept unencrypted"))?;
    match entry.get_password() {
        Ok(k) if k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(k),
        Ok(_) => Err("the keyring's key for mosaik-mcp is not one it made: data kept unencrypted".into()),
        Err(keyring::Error::NoEntry) => {
            let mut b = [0u8; 32];
            getrandom::getrandom(&mut b).map_err(|e| e.to_string())?;
            let k: String = b.iter().map(|x| format!("{x:02x}")).collect();
            entry.set_password(&k).map_err(|e| format!("could not keep a key in the system keyring ({e}): data kept unencrypted"))?;
            Ok(k)
        }
        Err(e) => Err(format!("system keyring unavailable ({e}): data kept unencrypted")),
    }
}

fn key_bytes(hex: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    (hex.len() == 64).then_some(out)
}

/// This computer's name, as the paired phones list it.
fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "Mosaik".into())
}

/// The system's language as a BCP 47 tag ("fr-FR").
fn locale() -> String {
    for k in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(k) {
            let tag = v.split(['.', '@']).next().unwrap_or("").replace('_', "-");
            if !tag.is_empty() && tag != "C" && tag != "POSIX" {
                return tag;
            }
        }
    }
    "en-US".into()
}

#[cfg(all(test, unix))]
mod stdio_tests {
    use super::*;
    use std::io::Write;

    /// Over stdio, stdout is JSON-RPC only. In a child process of its own: stdout taken for the
    /// MCP (main.rs mcp_stdout), then a C library writing to file descriptor 1, a println!, and
    /// whisper.cpp itself loading a model (a fake one: it refuses it, logging why); then one
    /// JSON-RPC line. The child's stdout must have that line and nothing else of ours.
    #[test]
    fn stdout_is_json_rpc_only() {
        if std::env::var_os("MOSAIK_MCP_STDOUT_CHILD").is_some() {
            let out = crate::mcp_stdout().expect("stdout taken");
            // SAFETY: a plain write of a static buffer to descriptor 1.
            unsafe { libc::write(1, b"C noise on fd 1\n".as_ptr().cast(), 16) };
            println!("rust noise");
            let dir = std::env::temp_dir().join(format!("mosaik-stdout-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let model = dir.join("ggml-fake.bin");
            std::fs::write(&model, vec![7u8; 4096]).unwrap();
            let pcm = dir.join("pcm.f32");
            std::fs::write(&pcm, vec![0u8; 16_000 * 4]).unwrap();
            let feed = Arc::new(Feed::default());
            let calls = Arc::new(CallBoard::default());
            eprintln!("step: engine");
            let engine = Engine::open(dir.join("engine").to_string_lossy().to_string(), Arc::new(Listener { feed, calls, raw: std::sync::mpsc::channel().0 })).expect("engine");
            eprintln!("step: whisper");
            let r = engine.mcp_transcribe(model.to_string_lossy().to_string(), pcm.to_string_lossy().to_string(), String::new());
            eprintln!("supported: {}; whisper said: {:?}", engine.transcribe_supported(), r.as_ref().err().map(|e| e.to_string()));
            let _ = std::fs::remove_dir_all(&dir);
            (&out).write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n").unwrap();
            return;
        }
        let o = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "core::stdio_tests::stdout_is_json_rpc_only", "--nocapture", "--test-threads", "1"])
            .env("MOSAIK_MCP_STDOUT_CHILD", "1")
            .output()
            .unwrap();
        let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        // How the child ended (a signal shows as such on Unix): said in every failure below.
        let err = format!("{err}\n[child: {:?}]", o.status);
        // The test harness's own first words ("running 1 test", "test <name> ... ") are printed
        // before the child takes stdout.
        let ours: Vec<&str> = out
            .lines()
            .map(|l| if l.starts_with("test ") { l.split_once(" ... ").map_or(l, |(_, rest)| rest) } else { l })
            .filter(|l| !l.trim().is_empty() && !l.starts_with("running "))
            .collect();
        assert_eq!(ours, vec!["{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}"], "stdout: {out}\nstderr: {err}");
        assert!(err.contains("C noise on fd 1") && err.contains("rust noise"), "the noise went to stderr: {err}");
        if err.contains("supported: true") {
            assert!(err.contains("the model can't be read"), "whisper.cpp ran and refused the fake model: {err}");
        }
    }
}

#[cfg(test)]
mod feed_tests {
    #[test]
    fn a_gap_is_said() {
        let f = super::Feed::default();
        let start = f.head();
        assert!(!f.gap(start), "nothing missed");
        assert!(f.gap(start - 1), "a cursor from before this start");
        for i in 0..600 {
            f.push("!a".into(), format!("${i}"), "whatsapp".into());
        }
        assert!(f.gap(start), "more came than the 500 kept");
        assert!(!f.gap(f.head() - 10));
    }

    #[test]
    fn a_cursor_from_before_a_restart_misses_nothing() {
        let before = super::Feed::default();
        before.push("!a".into(), "$1".into(), "whatsapp".into());
        let cursor = before.head();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let after = super::Feed::default();
        after.push("!a".into(), "$2".into(), "whatsapp".into());
        assert_eq!(after.wait_after(cursor, std::time::Duration::ZERO).len(), 1);
    }
}
