//! Lab check of a TikTok chat's sound and pin, both ways, with the lab account
//! (TT_COOKIES = the Cookie header of its tiktok.com session). It changes only the account's own
//! settings of one chat (nobody sees them) and puts them back. Prints states and counts only,
//! never a name or a text: the chat is shown by a short hash of its name.
//!
//! usage: tt_state_check <dir> [steps…], in order:
//!   wait <s>          let the engine run (its first sync, a change sent)
//!   chat <n>          the chat to use: the n-th by name (0 for the first)
//!   show              the chat's pin and sound here
//!   pin 0|1           pins it (or not) here, and so on TikTok
//!   mute 0|1          mutes it (or not) for good here, and so on TikTok
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _change_json: String) {}
}

struct Stderr;
impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record) {
        let t = r.args().to_string();
        if r.target().starts_with("omnicore") && (t.contains("tiktok") || r.level() <= log::Level::Warn) {
            eprintln!("[{}] {t}", r.level());
        }
    }
    fn flush(&self) {}
}

fn rooms(engine: &omnicore::Engine) -> Vec<Value> {
    let mut all: Vec<Value> = Vec::new();
    for archived in [false, true] {
        let list: Vec<Value> = serde_json::from_str(&engine.list_rooms("tiktok".into(), 500, archived).unwrap_or_default()).unwrap_or_default();
        all.extend(list);
    }
    all.sort_by(|a, b| a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or("")));
    all.dedup_by(|a, b| a["id"] == b["id"]);
    all
}

fn tag(name: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    format!("{:06x}", h.finish() & 0xff_ffff)
}

fn main() {
    let _ = log::set_logger(&Stderr).map(|()| log::set_max_level(log::LevelFilter::Info));
    let args: Vec<String> = std::env::args().collect();
    let engine = omnicore::Engine::open(args[1].clone(), Arc::new(Quiet)).expect("engine");
    let nets: Value = serde_json::from_str(&engine.networks().unwrap()).unwrap();
    let logged = nets.as_array().and_then(|a| a.iter().find(|n| n["id"] == "tiktok")).is_some_and(|n| n["logins"].as_array().is_some_and(|l| !l.is_empty()));
    if logged {
        engine.start().unwrap();
        println!("already logged in: started");
    } else {
        let cookies = std::env::var("TT_COOKIES").expect("TT_COOKIES");
        let step: Value = serde_json::from_str(&engine.start_login("tiktok".into(), String::new()).expect("start")).unwrap();
        let sid = step["session_id"].as_str().unwrap().to_string();
        let mut input = serde_json::Map::new();
        for part in cookies.split("; ") {
            if let Some((k, v)) = part.split_once('=') {
                input.insert(k.to_string(), serde_json::json!(v));
            }
        }
        println!("login: {:?}", engine.submit_login(sid, Value::Object(input).to_string()).map(|s| s.contains("complete")));
    }
    let mut room = String::new();
    let mut i = 2;
    while i < args.len() {
        let arg = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "wait" => {
                std::thread::sleep(Duration::from_secs(arg.parse().unwrap()));
                println!("chats: {}", rooms(&engine).len());
            }
            "chat" => {
                let list = rooms(&engine);
                let r = &list[arg.parse::<usize>().unwrap()];
                room = r["id"].as_str().unwrap().to_string();
                println!("chat {}", tag(r["name"].as_str().unwrap_or("")));
            }
            "show" => {
                let r: Value = rooms(&engine).into_iter().find(|r| r["id"] == room.as_str()).unwrap_or_default();
                let pinned = r["tags"].as_array().is_some_and(|t| t.iter().any(|x| x == "m.favourite"));
                println!("chat {}: pinned {pinned}, muted {}", tag(r["name"].as_str().unwrap_or("")), r["muted"]);
                i += 1;
                continue;
            }
            "pin" => {
                println!("pin {arg}: {:?}", engine.set_pinned(room.clone(), arg == "1"));
            }
            "mute" => {
                println!("mute {arg}: {:?}", engine.set_muted(room.clone(), if arg == "1" { -1 } else { 0 }));
            }
            other => panic!("unknown step {other}"),
        }
        i += 2;
    }
    std::thread::sleep(Duration::from_secs(2));
}
