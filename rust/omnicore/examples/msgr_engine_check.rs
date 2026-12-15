//! Lab check of Messenger as an engine network: MSGR_COOKIES = the Cookie header of a
//! messenger.com session. Prints counts and shapes only (no names, no one else's text).
//!
//! usage: msgr_engine_check <dir> [steps…], steps run in order:
//!   wait <s>            let the engine run
//!   peer <fbid>         the chat to look at (its room has this member)
//!   find "Test Mosaik…" whether the chat's timeline holds this text (lab texts only)
//!   send "Test Mosaik…" sends it in the chat
//!   logout              logs out (the encrypted-chat device is removed)
//! A login that gets the backup PIN step tries a malformed PIN, a well-formed test PIN (the
//! engine stops before Meta's HSM, no attempt used) and an empty one (skip).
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
    serde_json::from_str(&engine.list_rooms("messenger".into(), 200, false).unwrap_or_default()).unwrap_or_default()
}

fn room_id(r: &Value) -> String {
    r["id"].as_str().or(r["room_id"].as_str()).unwrap_or("").to_string()
}

fn main() {
    let _ = log::set_logger(&Stderr).map(|()| log::set_max_level(log::LevelFilter::Info));
    let args: Vec<String> = std::env::args().collect();
    let dir = args.get(1).expect("dir").clone();
    let engine = omnicore::Engine::open(dir, Arc::new(Quiet)).expect("engine");
    // MSGR_LAB=1: the Labs restore of encrypted history on (off by default in the app).
    if std::env::var("MSGR_LAB").as_deref() == Ok("1") {
        engine.set_lab("messenger_backup".into(), true).expect("labs");
    }
    let nets: Value = serde_json::from_str(&engine.networks().unwrap()).unwrap();
    let state = |nets: &Value| {
        nets.as_array().and_then(|a| a.iter().find(|n| n["id"] == "messenger")).map(|n| n["logins"].clone()).unwrap_or(Value::Null)
    };
    let logged = state(&nets).as_array().is_some_and(|a| !a.is_empty());
    if !logged {
        let cookies = std::env::var("MSGR_COOKIES").expect("MSGR_COOKIES");
        let step: Value = serde_json::from_str(&engine.start_login("messenger".into(), String::new()).expect("start")).unwrap();
        println!("login step: {}", step["step"]["type"]);
        let sid = step["session_id"].as_str().unwrap().to_string();
        let mut input = serde_json::Map::new();
        for part in cookies.split("; ") {
            if let Some((k, v)) = part.split_once('=') {
                input.insert(k.to_string(), serde_json::json!(v));
            }
        }
        let t0 = std::time::Instant::now();
        match engine.submit_login(sid.clone(), Value::Object(input).to_string()) {
            Ok(s) => {
                println!("login: {} in {} ms", s.contains("complete"), t0.elapsed().as_millis());
                let step: Value = serde_json::from_str(&s).unwrap_or_default();
                if step["step"]["step_id"] == "pin" {
                    // The backup PIN step. Never a real PIN here: a malformed one, a well-formed
                    // test one (the engine stops before Meta's HSM, so no attempt is used), then skip.
                    let field = &step["step"]["user_input"]["fields"][0];
                    println!("pin step: field type {}, id {}", field["type"], field["id"]);
                    // MSGR_PIN: the lab account's own PIN, tried once (its history then comes back).
                    let real = std::env::var("MSGR_PIN").ok();
                    let tests: Vec<&str> = match real.as_deref() {
                        Some(p) => vec![p],
                        None => vec!["12", "000000", ""],
                    };
                    for test in tests {
                        let r = engine.submit_login(sid.clone(), serde_json::json!({ "pin": test }).to_string());
                        match r {
                            Ok(s) => println!("pin {:?} digits: {}", test.len(), if s.contains("complete") { "complete" } else { "other step" }),
                            Err(e) => println!("pin {:?} digits: error {e}", test.len()),
                        }
                    }
                }
            }
            Err(e) => {
                println!("login error: {e:?}");
                return;
            }
        }
    } else {
        engine.start().unwrap();
        println!("already logged in: started");
    }
    let mut peer = String::new();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "wait" => {
                let s: u64 = args[i + 1].parse().unwrap();
                std::thread::sleep(Duration::from_secs(s));
                i += 2;
                let nets: Value = serde_json::from_str(&engine.networks().unwrap()).unwrap();
                let st = state(&nets);
                println!("state: {}", st.get(0).map(|l| l["state"].to_string()).unwrap_or_default());
                let rs = rooms(&engine);
                let named = rs.iter().filter(|r| !r["name"].as_str().unwrap_or("").is_empty()).count();
                let pics = rs.iter().filter(|r| !r["avatar"].as_str().unwrap_or("").is_empty()).count();
                let dms = rs.iter().filter(|r| r["is_dm"].as_bool().unwrap_or(false)).count();
                let unread = rs.iter().filter(|r| r["unread"].as_i64().unwrap_or(0) > 0).count();
                println!("chats {} (dm {dms}), named {named}, with picture {pics}, unread {unread}", rs.len());
                if let Some(r) = rs.first() {
                    let keys: Vec<&String> = r.as_object().unwrap().keys().collect();
                    println!("room keys: {keys:?}");
                }
            }
            "peer" => {
                let fbid = args[i + 1].clone();
                i += 2;
                let user = format!("messenger_{fbid}");
                peer = rooms(&engine)
                    .iter()
                    .map(room_id)
                    .find(|id| engine.room_info(id.clone()).is_ok_and(|info| info.contains(&user)))
                    .unwrap_or_default();
                println!("peer chat found: {}", !peer.is_empty());
                if peer.is_empty() && rooms(&engine).len() == 1 {
                    peer = room_id(&rooms(&engine)[0]);
                    println!("the only chat is taken instead");
                }
                if !peer.is_empty() {
                    let msgs: Vec<Value> = serde_json::from_str(&engine.timeline(peer.clone(), 0, 50).unwrap_or("[]".into())).unwrap_or_default();
                    println!("peer chat: {} messages in its timeline", msgs.len());
                }
            }
            "find" => {
                let text = args[i + 1].clone();
                i += 2;
                assert!(text.starts_with("Test Mosaik"));
                let raw = engine.timeline(peer.clone(), 0, 50).unwrap_or_default();
                let msgs: Vec<Value> = serde_json::from_str(&raw).unwrap_or_default();
                let hit = msgs.iter().find(|m| m["content"]["body"].as_str() == Some(text.as_str()));
                println!(
                    "find: {} (mine {}, {} messages)",
                    hit.is_some(),
                    hit.map(|m| m["sender"] == "@me:omni.local" || m["mine"] == true).unwrap_or(false),
                    msgs.len()
                );
            }
            "send" => {
                let text = args[i + 1].clone();
                i += 2;
                assert!(text.starts_with("Test Mosaik"), "lab messages start with \"Test Mosaik\"");
                let ev = engine.send_text(peer.clone(), text.clone(), String::new());
                println!("send queued: {}", ev.is_ok());
                std::thread::sleep(Duration::from_secs(8));
                let raw = engine.timeline(peer.clone(), 0, 20).unwrap_or_default();
                let msgs: Vec<Value> = serde_json::from_str(&raw).unwrap_or_default();
                if let Some(m) = msgs.iter().find(|m| m["content"]["body"].as_str() == Some(text.as_str())) {
                    let keys: Vec<&String> = m.as_object().map(|o| o.keys().collect()).unwrap_or_default();
                    println!("sent message: status {} error {} keys {keys:?}", m["status"], m["error"]);
                } else {
                    println!("sent message not in the timeline");
                }
            }
            "sendfile" => {
                let path = args[i + 1].clone();
                let caption = args[i + 2].clone();
                i += 3;
                assert!(caption.starts_with("Test Mosaik"));
                let ev = engine.send_file(peer.clone(), path, caption.clone());
                println!("file queued: {}", ev.is_ok());
                std::thread::sleep(Duration::from_secs(15));
                let raw = engine.timeline(peer.clone(), 0, 20).unwrap_or_default();
                let msgs: Vec<Value> = serde_json::from_str(&raw).unwrap_or_default();
                match msgs.iter().find(|m| m["content"]["body"].as_str() == Some(caption.as_str())) {
                    Some(m) => println!("sent file: status {} error {}", m["status"], m["error"]),
                    None => println!("sent file not in the timeline"),
                }
            }
            "edit" | "unsend" => {
                // The message of ours with this lab text: edited to the next argument, or unsent.
                let step = args[i].clone();
                let text = args[i + 1].clone();
                assert!(text.starts_with("Test Mosaik"));
                let new_text = if step == "edit" { args[i + 2].clone() } else { String::new() };
                i += if step == "edit" { 3 } else { 2 };
                let raw = engine.timeline(peer.clone(), 0, 30).unwrap_or_default();
                let msgs: Vec<Value> = serde_json::from_str(&raw).unwrap_or_default();
                let Some(m) = msgs.iter().find(|m| m["content"]["body"].as_str() == Some(text.as_str())) else {
                    println!("{step}: message not found");
                    continue;
                };
                let id = m["event_id"].as_str().or(m["id"].as_str()).unwrap_or("").to_string();
                let r = if step == "edit" {
                    assert!(new_text.starts_with("Test Mosaik"));
                    engine.edit(peer.clone(), id, new_text)
                } else {
                    engine.redact(peer.clone(), id)
                };
                println!("{step}: {:?}", r.map(|_| "ok"));
                std::thread::sleep(Duration::from_secs(4));
            }
            "media" => {
                // The newest attachment of the chat: downloaded and decrypted by the engine; only
                // its kind, size and first bytes' file type are printed.
                i += 1;
                let raw = engine.timeline(peer.clone(), 0, 50).unwrap_or_default();
                let msgs: Vec<Value> = serde_json::from_str(&raw).unwrap_or_default();
                let media: Vec<&Value> = msgs.iter().filter(|m| m["content"]["url"].as_str().is_some_and(|u| u.starts_with("mxc://"))).collect();
                println!("media messages: {}", media.len());
                if let Some(m) = media.last() {
                    let uri = m["content"]["url"].as_str().unwrap().to_string();
                    println!("newest: {} {}", m["content"]["msgtype"], m["content"]["info"]["mimetype"]);
                    match engine.media_path(uri) {
                        Ok(path) => {
                            let data = std::fs::read(&path).unwrap_or_default();
                            let magic = match data.get(..4) {
                                Some([0xff, 0xd8, ..]) => "jpeg",
                                Some([0x89, b'P', b'N', b'G']) => "png",
                                Some([b'R', b'I', b'F', b'F']) => "webp/riff",
                                Some([b'O', b'g', b'g', b'S']) => "ogg",
                                _ if data.get(4..8) == Some(b"ftyp") => "mp4",
                                _ => "other",
                            };
                            println!("downloaded: {} bytes, file type {magic}", data.len());
                        }
                        Err(e) => println!("download error: {e:?}"),
                    }
                }
            }
            "logout" => {
                i += 1;
                let me = state(&serde_json::from_str(&engine.networks().unwrap()).unwrap()).get(0).map(|l| l["id"].as_str().unwrap_or("").to_string()).unwrap_or_default();
                let r = engine.logout("messenger".into(), me);
                println!("logout: {}", r.is_ok());
                println!("chats left {}", rooms(&engine).len());
            }
            other => panic!("unknown step {other}"),
        }
    }
    engine.stop();
    std::thread::sleep(Duration::from_millis(500));
}
