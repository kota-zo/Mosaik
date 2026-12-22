//! Lab check of Signal with the user's own account (with his agreement): links this engine as
//! one of the account's devices (the QR code written as a picture), then sends only to "Note
//! to Self". Prints states and counts only, never the text of anyone else.
//!
//! usage: sg_lab <dir> <qr.pbm> [steps…], in order:
//!   wait <s>              let the engine run
//!   self                  the chat to use: Note to Self
//!   room <id>             the chat to use, by its ID here (Note to Self's)
//!   send "<text>"         sends it there (\n for new lines)
//!   long <n>              sends a lab text of n characters there
//!   show <n>              the n last messages of ours there: status, length, preview, file
use std::sync::Arc;
use std::time::{Duration, Instant};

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
        if r.target().starts_with("omnicore") && (t.contains("signal") || r.level() <= log::Level::Warn) {
            eprintln!("[{}] {}", r.level(), t.chars().take(300).collect::<String>());
        }
    }
    fn flush(&self) {}
}

fn rooms(engine: &omnicore::Engine) -> Vec<Value> {
    serde_json::from_str(&engine.list_rooms("signal".into(), 500, false).unwrap_or_default()).unwrap_or_default()
}

fn write_qr(data: &str, path: &str) {
    let code = qrcode::QrCode::new(data.as_bytes()).expect("qr");
    let w = code.width();
    let (scale, margin) = (8, 4);
    let size = (w + 2 * margin) * scale;
    let mut out = format!("P1\n{size} {size}\n");
    for y in 0..size {
        for x in 0..size {
            let (cx, cy) = ((x / scale) as isize - margin as isize, (y / scale) as isize - margin as isize);
            let dark = cx >= 0 && cy >= 0 && (cx as usize) < w && (cy as usize) < w && code[(cx as usize, cy as usize)] == qrcode::Color::Dark;
            out.push_str(if dark { "1 " } else { "0 " });
        }
        out.push('\n');
    }
    std::fs::write(path, out).unwrap();
}

fn main() {
    let _ = log::set_logger(&Stderr).map(|()| log::set_max_level(log::LevelFilter::Info));
    let args: Vec<String> = std::env::args().collect();
    let engine = omnicore::Engine::open(args[1].clone(), Arc::new(Quiet)).expect("engine");
    let nets: Value = serde_json::from_str(&engine.networks().unwrap()).unwrap();
    let logged = nets.as_array().and_then(|a| a.iter().find(|n| n["id"] == "signal")).is_some_and(|n| n["logins"].as_array().is_some_and(|l| !l.is_empty()));
    engine.start().unwrap();
    if logged {
        println!("already linked: started");
    } else {
        let first: Value = serde_json::from_str(&engine.start_login("signal".into(), String::new()).expect("start")).unwrap();
        let sid = first["session_id"].as_str().unwrap().to_string();
        let mut step = first["step"].clone();
        let start = Instant::now();
        loop {
            match step["step_id"].as_str().unwrap_or("") {
                "qr" => {
                    write_qr(step["display_and_wait"]["data"].as_str().unwrap(), &args[2]);
                    println!("QR written ({} s)", start.elapsed().as_secs());
                }
                "history" => println!("history: {}", step["display_and_wait"]),
                "done" => {
                    println!("linked");
                    break;
                }
                other => {
                    println!("step {other}: {}", step);
                    if step["type"] == "error" || other.is_empty() {
                        return;
                    }
                }
            }
            match engine.wait_login(sid.clone()) {
                Ok(s) => step = serde_json::from_str::<Value>(&s).unwrap()["step"].clone(),
                Err(e) => {
                    println!("login: {e}");
                    return;
                }
            }
        }
    }
    let mut room = String::new();
    let mut i = 3;
    while i < args.len() {
        let arg = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "wait" => {
                std::thread::sleep(Duration::from_secs(arg.parse().unwrap()));
                println!("chats: {}", rooms(&engine).len());
            }
            "room" => {
                room = arg.clone();
                println!("chat set");
            }
            "self" => {
                let list = rooms(&engine);
                // Its exact name only, and one chat: another chat must never be taken for it.
                room.clear();
                let named: Vec<_> = list.iter().filter(|r| r["is_dm"] == true && r["name"].as_str().is_some_and(|n| ["Note to Self", "Note à moi-même"].contains(&n))).collect();
                let r = list.iter().find(|r| r["is_self"] == true || r["note_to_self"] == true).or(if named.len() == 1 { Some(named[0]) } else { None });
                match r {
                    Some(r) => {
                        room = r["id"].as_str().unwrap().to_string();
                        println!("Note to Self found");
                    }
                    None => println!("no Note to Self (keys of a chat: {:?})", list.first().and_then(Value::as_object).map(|o| o.keys().cloned().collect::<Vec<_>>())),
                }
                i += 1;
                continue;
            }
            "send" => {
                let text = arg.replace("\\n", "\n");
                println!("send: {:?}", engine.send_text(room.clone(), text, String::new()).map(|_| "ok"));
            }
            "long" => {
                let n: usize = arg.parse().unwrap();
                let mut t = String::from("Test Mosaik, long text: ");
                let mut k = 0;
                while t.chars().count() < n {
                    k += 1;
                    t.push_str(&format!("line {k} of a long lab text. "));
                }
                let t: String = t.chars().take(n).collect();
                println!("long {n}: {:?}", engine.send_text(room.clone(), t, String::new()).map(|_| "ok"));
            }
            "show" => {
                let n: usize = arg.parse().unwrap();
                let tl: Vec<Value> = serde_json::from_str(&engine.timeline(room.clone(), 0, 30).unwrap_or_default()).unwrap_or_default();
                for m in tl.iter().filter(|m| m["mine"] == true).rev().take(n) {
                    let c = &m["content"];
                    println!(
                        "ours: status {}, {} chars, type {}, preview {}, file {}",
                        m["status"],
                        c["body"].as_str().map(|b| b.chars().count()).unwrap_or(0),
                        c["msgtype"],
                        c.get("preview").or(c.get("link_preview")).map(|p| p["title"].as_str().unwrap_or("(no title)").to_string()).unwrap_or("-".into()),
                        c.get("info").map(|_| "yes").unwrap_or("no"),
                    );
                }
            }
            other => panic!("unknown step {other}"),
        }
        i += 2;
    }
    std::thread::sleep(Duration::from_secs(3));
}
