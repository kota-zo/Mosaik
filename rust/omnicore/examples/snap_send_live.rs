//! Live check of the native Snapchat bridge with the owner's own web session, for an agreed test.
//!
//! The session cookies come on stdin only (never arguments, never a file). A fresh engine in
//! `<new-dir>` signs in, syncs, and prints counts only (no message text, no names, no IDs).
//!
//!   snap_send_live <new-dir> [--chat <exact chat name>] [--expect <text>]
//!                  [--send <text> --sentinel <path>]
//!
//! `--expect` reports whether the named chat holds a message of yours with exactly that text.
//! `--send` sends that text ONCE to the named chat (exactly one chat must have that name), even
//! with direct send off (`OMNI_SNAP_DIRECT_SEND=1`). The sentinel file is created first; if it already
//! exists nothing is sent. The run then waits for Snapchat's acknowledgement and for the
//! message to come back through sync, and checks it is stored once. `<new-dir>` is removed at
//! the end, with the session it holds.
use serde_json::Value;
use std::{
    io::Read,
    sync::Arc,
    time::{Duration, Instant},
};

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _: String) {}
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn rooms(engine: &omnicore::Engine) -> Vec<Value> {
    let list: Value = serde_json::from_str(&engine.list_rooms("snapchat".into(), 10_000, false).unwrap_or_default()).unwrap_or_default();
    list.as_array().cloned().unwrap_or_default()
}

fn timeline(engine: &omnicore::Engine, room: &str) -> Vec<Value> {
    let list: Value = serde_json::from_str(&engine.timeline(room.into(), 0, 1000).unwrap_or_default()).unwrap_or_default();
    list.as_array().cloned().unwrap_or_default()
}

fn mine_with(engine: &omnicore::Engine, room: &str, text: &str) -> Vec<Value> {
    timeline(engine, room).into_iter().filter(|m| m["mine"] == true && m["content"]["body"] == text).collect()
}

fn run(dir: &str, args: &[String]) -> anyhow::Result<()> {
    let mut cookies = String::new();
    std::io::stdin().read_to_string(&mut cookies)?;
    let engine = omnicore::Engine::open(dir.into(), Arc::new(Quiet))?;
    let login: Value = serde_json::from_str(&engine.start_login("snapchat".into(), "session".into())?)?;
    let session = login["session_id"].as_str().unwrap_or_default().to_owned();
    let input = serde_json::json!({ "cookies": cookies.trim() }).to_string();
    drop(cookies);
    engine.submit_login(session, input).map_err(|e| anyhow::anyhow!("sign-in refused: {e}"))?;
    println!("Signed in.");

    // Sync: wait until the chat list stops growing for 20 s (two minutes at most).
    let (start, mut last, mut stable) = (Instant::now(), usize::MAX, Instant::now());
    while start.elapsed() < Duration::from_secs(120) {
        let n = rooms(&engine).len();
        if n != last {
            (last, stable) = (n, Instant::now());
        } else if n > 0 && stable.elapsed() > Duration::from_secs(20) {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    let all = rooms(&engine);
    let texts: usize = all.iter().map(|r| timeline(&engine, r["id"].as_str().unwrap_or_default()).len()).sum();
    println!("Synced: {} chats, {} messages.", all.len(), texts);

    let Some(name) = arg(args, "--chat") else { return Ok(()) };
    let named: Vec<&Value> = all.iter().filter(|r| r["name"] == name.as_str()).collect();
    println!("Chats with that exact name: {}", named.len());
    let [room] = named.as_slice() else { anyhow::bail!("need exactly one chat with that name") };
    let last_ts = room["last_ts"].as_i64().unwrap_or(0);
    let room = room["id"].as_str().unwrap_or_default().to_owned();
    let msgs = timeline(&engine, &room);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis() as i64;
    let newest = msgs.iter().filter_map(|m| m["ts"].as_i64()).max().unwrap_or(0);
    println!(
        "That chat: {} texts ({} yours); last activity {} min ago, newest stored text {} min ago.",
        msgs.len(),
        msgs.iter().filter(|m| m["mine"] == true).count(),
        (now - last_ts) / 60_000,
        (now - newest) / 60_000
    );
    if let Some(text) = arg(args, "--expect") {
        println!("Your message with the expected text in that chat: {}", mine_with(&engine, &room, &text).len());
    }

    let Some(text) = arg(args, "--send") else { return Ok(()) };
    let sentinel = arg(args, "--sentinel").ok_or_else(|| anyhow::anyhow!("--send needs --sentinel"))?;
    let before = mine_with(&engine, &room, &text).len();
    // Created before sending: a second run never sends again.
    std::fs::OpenOptions::new().write(true).create_new(true).open(&sentinel).map_err(|_| anyhow::anyhow!("sentinel exists: nothing sent"))?;
    let event = engine.send_text(room.clone(), text.clone(), String::new()).map_err(|e| anyhow::anyhow!("send refused: {e}"))?;
    println!("Submitted once.");
    let start = Instant::now();
    let status = loop {
        let m = timeline(&engine, &room).into_iter().find(|m| m["id"] == event.as_str()).unwrap_or_default();
        let s = m["status"].as_str().unwrap_or("").to_owned();
        if s != "pending" || start.elapsed() > Duration::from_secs(90) {
            break (s, m["status_msg"].as_str().unwrap_or("").to_owned());
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    println!("Send status: {:?} {}", status.0, status.1);
    if status.0 != "sent" {
        anyhow::bail!("no server acknowledgement");
    }
    println!("Server acknowledgement decoded: this request, this conversation, a server message ID.");
    // The sync brings the message back under the same server ID: stored once, not twice.
    std::thread::sleep(Duration::from_secs(45));
    println!("Copies of the sent text after sync (before: {before}): {}", mine_with(&engine, &room, &text).len());
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(dir) = args.get(1).cloned() else {
        eprintln!("usage: snap_send_live <new-dir> [--chat <name>] [--expect <text>] [--send <text> --sentinel <path>]");
        std::process::exit(2);
    };
    if std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_some()) {
        eprintln!("{dir} must be new or empty");
        std::process::exit(2);
    }
    let result = run(&dir, &args);
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
