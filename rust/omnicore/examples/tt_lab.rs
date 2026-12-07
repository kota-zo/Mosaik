//! Lab check of TikTok chats between the lab account and the user's own account (with his
//! agreement): TT_COOKIES = the Cookie header of the lab account's tiktok.com session. Prints
//! counts, statuses and lab texts only (never the text of anyone else).
//!
//! usage: tt_lab <dir> [steps…], in order:
//!   wait <s>                      let the engine run
//!   chat <name part>              the chat to use (its name contains this)
//!   send "Test Mosaik…"           sends it
//!   react "Test Mosaik…" <emoji>  reacts on that message (the same emoji again removes it)
//!   unsend "Test Mosaik…"         takes that message of ours back
//!   reactions                     the reactions on the chat's messages (emoji and count)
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
        if r.target().starts_with("omnicore") {
            eprintln!("[{}] {}", r.level(), r.args());
        }
    }
    fn flush(&self) {}
}

fn rooms(engine: &omnicore::Engine) -> Vec<Value> {
    serde_json::from_str(&engine.list_rooms("tiktok".into(), 200, false).unwrap_or_default()).unwrap_or_default()
}

fn timeline(engine: &omnicore::Engine, room: &str) -> Vec<Value> {
    serde_json::from_str(&engine.timeline(room.to_string(), 0, 50).unwrap_or_default()).unwrap_or_default()
}

fn find<'a>(msgs: &'a [Value], text: &str) -> Option<&'a Value> {
    msgs.iter().find(|m| m["content"]["body"].as_str() == Some(text))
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
        match args[i].as_str() {
            "wait" => {
                std::thread::sleep(Duration::from_secs(args[i + 1].parse().unwrap()));
                i += 2;
                println!("chats: {}", rooms(&engine).len());
            }
            "chat" => {
                let part = args[i + 1].to_lowercase();
                i += 2;
                room = rooms(&engine)
                    .iter()
                    .find(|r| r["name"].as_str().unwrap_or("").to_lowercase().contains(&part))
                    .and_then(|r| r["id"].as_str().or(r["room_id"].as_str()))
                    .unwrap_or("")
                    .to_string();
                println!("chat found: {}, {} messages", !room.is_empty(), timeline(&engine, &room).len());
            }
            "send" => {
                let text = args[i + 1].clone();
                i += 2;
                assert!(text.starts_with("Test Mosaik"));
                println!("send: {:?}", engine.send_text(room.clone(), text.clone(), String::new()).map(|_| "queued"));
                std::thread::sleep(Duration::from_secs(8));
                let msgs = timeline(&engine, &room);
                match find(&msgs, &text) {
                    Some(m) => println!("sent: status {} error {}", m["status"], m["error"]),
                    None => println!("sent message not in the timeline"),
                }
            }
            "react" => {
                let (text, emoji) = (args[i + 1].clone(), args[i + 2].clone());
                i += 3;
                assert!(text.starts_with("Test Mosaik"));
                let msgs = timeline(&engine, &room);
                let Some(m) = find(&msgs, &text) else {
                    println!("react: message not found");
                    continue;
                };
                let id = m["id"].as_str().unwrap_or("").to_string();
                println!("react: {:?}", engine.react(room.clone(), id, emoji).map(|_| "ok"));
                std::thread::sleep(Duration::from_secs(6));
            }
            "unsend" => {
                let text = args[i + 1].clone();
                i += 2;
                assert!(text.starts_with("Test Mosaik"));
                let msgs = timeline(&engine, &room);
                let Some(m) = find(&msgs, &text) else {
                    println!("unsend: message not found");
                    continue;
                };
                let id = m["id"].as_str().unwrap_or("").to_string();
                println!("unsend: {:?}", engine.redact(room.clone(), id).map(|_| "ok"));
                std::thread::sleep(Duration::from_secs(4));
            }
            "reactions" => {
                i += 1;
                for m in timeline(&engine, &room) {
                    if let Some(r) = m["reactions"].as_array().filter(|r| !r.is_empty()) {
                        let lab = m["content"]["body"].as_str().filter(|b| b.starts_with("Test Mosaik")).unwrap_or("(other message)");
                        let list: Vec<String> = r.iter().map(|x| format!("{}×{}", x["key"].as_str().unwrap_or(""), x["count"])).collect();
                        println!("reactions on {lab}: {list:?}");
                    }
                }
            }
            other => panic!("unknown step {other}"),
        }
    }
    engine.stop();
    std::thread::sleep(Duration::from_millis(500));
}
