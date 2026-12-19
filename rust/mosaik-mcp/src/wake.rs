//! A command of the user's, run on this computer when a call rings, to wake whatever should take
//! it: an AI agent at the terminal (Claude Code, Codex…), a script, a home automation. MCP can't
//! wake an AI app by itself; Claude Code's channels (channel.rs) reach an open session only, and
//! webhooks need a server. This needs neither.
//!
//! Set at the terminal only (`mosaik-mcp wake set '<command>'`), never by an agent or a tool: it
//! runs a program. The event comes on its standard input as JSON and in MOSAIK_* variables, never
//! written into the command: a caller's name can't become a part of it.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The same call doesn't run it again within this time (a ring repeated by the network).
const AGAIN: Duration = Duration::from_secs(20);

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Wake {
    pub command: String,
    /// The PATH of the terminal it was set in: a background service's own is often shorter, and
    /// the agent's program wouldn't be found.
    #[serde(default)]
    pub path: String,
}

fn file(dir: &Path) -> PathBuf {
    dir.join("wake.json")
}

pub fn load(dir: &Path) -> Option<Wake> {
    let w: Wake = serde_json::from_slice(&std::fs::read(file(dir)).ok()?).ok()?;
    (!w.command.trim().is_empty()).then_some(w)
}

pub fn set(dir: &Path, command: &str) -> Result<(), String> {
    if command.trim().is_empty() {
        return Err("wake set '<command>'".into());
    }
    let w = Wake { command: command.trim().into(), path: std::env::var("PATH").unwrap_or_default() };
    crate::fsx::write_private(&file(dir), serde_json::to_string_pretty(&w).unwrap_or_default().as_bytes()).map_err(|e| e.to_string())
}

/// False when none was set.
pub fn off(dir: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(file(dir)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether this event is one to wake for: a call from someone else that starts ringing.
fn wakes(kind: &str, data: &Value) -> bool {
    kind == "call.ringing" && data["outgoing"] != true
}

/// An event of the journal, in the process that runs the engine. Returns at once.
pub fn on_event(dir: &Path, kind: &str, data: &Value) {
    if !wakes(kind, data) || crate::guard::paused(dir).is_some() {
        return;
    }
    let Some(w) = load(dir) else { return };
    static LAST: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    {
        let mut last = LAST.get_or_init(Mutex::default).lock().unwrap();
        last.retain(|_, t| t.elapsed() < AGAIN);
        if last.insert(data["call_id"].as_str().unwrap_or_default().to_string(), Instant::now()).is_some() {
            return;
        }
    }
    let (dir, data) = (dir.to_path_buf(), data.clone());
    let _ = std::thread::Builder::new().name("wake".into()).spawn(move || match run(&dir, &w, &data) {
        Ok(code) => log::info!("wake command ended ({code})"),
        Err(e) => log::warn!("wake command: {e}"),
    });
}

/// Runs the command on an event and waits for its end; what it prints goes to logs/wake.log.
pub fn run(dir: &Path, w: &Wake, data: &Value) -> Result<String, String> {
    let logs = dir.join("logs");
    crate::fsx::private_dir(&logs).map_err(|e| e.to_string())?;
    // One run's output only: it may hold what people said.
    let log = logs.join("wake.log");
    crate::fsx::write_private(&log, b"").map_err(|e| e.to_string())?;
    let out = std::fs::OpenOptions::new().append(true).open(&log).map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut c = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", &w.command]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", &w.command]);
        c
    };
    let s = |k: &str| data[k].as_str().unwrap_or_default().replace(['\0', '\n', '\r'], " ");
    if !w.path.is_empty() {
        c.env("PATH", &w.path);
    }
    c.env("MOSAIK_EVENT", "call.ringing")
        .env("MOSAIK_CALL_ID", s("call_id"))
        .env("MOSAIK_NETWORK", s("network"))
        .env("MOSAIK_CALLER", s("who"))
        .stdin(Stdio::piped())
        .stdout(out)
        .stderr(err);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    if let Some(mut i) = child.stdin.take() {
        // A command that doesn't read it is fine.
        let _ = writeln!(i, "{}", json!({ "type": "call.ringing", "data": data }));
    }
    child.wait().map(|s| s.to_string()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_calls_that_ring_here_wake() {
        assert!(wakes("call.ringing", &json!({ "outgoing": false })));
        assert!(!wakes("call.ringing", &json!({ "outgoing": true })));
        assert!(!wakes("call.ended", &json!({ "outgoing": false })));
    }

    #[test]
    fn set_kept_and_removed() {
        let d = std::env::temp_dir().join(format!("mosaik-wake-{}", std::process::id()));
        assert!(load(&d).is_none());
        assert!(set(&d, "  ").is_err());
        set(&d, " echo hi ").unwrap();
        assert_eq!(load(&d).unwrap().command, "echo hi");
        assert!(off(&d).unwrap() && !off(&d).unwrap() && load(&d).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A caller's name reaches the command as a value, never as a part of it.
    #[cfg(unix)]
    #[test]
    fn a_callers_name_is_never_run() {
        let d = std::env::temp_dir().join(format!("mosaik-wake-run-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let trap = d.join("trap");
        let who = format!("$(touch {}) `id`", trap.display());
        let w = Wake { command: "printf '%s|%s|' \"$MOSAIK_CALLER\" \"$MOSAIK_CALL_ID\"; cat".into(), path: String::new() };
        run(&d, &w, &json!({ "call_id": "c1", "network": "instagram", "who": who })).unwrap();
        let log = std::fs::read_to_string(d.join("logs/wake.log")).unwrap();
        assert!(log.starts_with(&format!("{who}|c1|{{")), "{log}");
        assert!(!trap.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
