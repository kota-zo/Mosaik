//! Lab check of RCS with the user's own phone (with his agreement): pairs this engine with
//! Google Messages (the QR code written as a picture), then reads. Prints states and counts
//! only, never a name or a text.
//!
//! usage: rcs_lab <dir> <qr.pbm | cookies.json> [steps…] (a JSON file of the Google session's
//! cookies pairs through the Google account: the emoji to pick is printed), then in order:
//!   wait <s>              let the engine run
//!   count                 chats, and messages here (theirs and ours)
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
        if r.target().starts_with("omnicore") && (t.contains("google messages") || t.contains("rcs") || r.level() <= log::Level::Warn) {
            eprintln!("[{}] {}", r.level(), t.chars().take(300).collect::<String>());
        }
    }
    fn flush(&self) {}
}

fn rooms(engine: &omnicore::Engine) -> Vec<Value> {
    serde_json::from_str(&engine.list_rooms("rcs".into(), 500, false).unwrap_or_default()).unwrap_or_default()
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
    let logged = nets.as_array().and_then(|a| a.iter().find(|n| n["id"] == "rcs")).is_some_and(|n| n["logins"].as_array().is_some_and(|l| !l.is_empty()));
    engine.start().unwrap();
    if logged {
        println!("already paired: started");
    } else {
        let google = args[2].ends_with(".json");
        let first: Value = serde_json::from_str(&engine.start_login("rcs".into(), if google { "google".into() } else { String::new() }).expect("start")).unwrap();
        let sid = first["session_id"].as_str().unwrap().to_string();
        let mut step = first["step"].clone();
        if google {
            let cookies = std::fs::read_to_string(&args[2]).expect("cookies");
            match engine.submit_login(sid.clone(), cookies) {
                Ok(s) => step = serde_json::from_str::<Value>(&s).unwrap()["step"].clone(),
                Err(e) => {
                    println!("login: {e}");
                    return;
                }
            }
        }
        let start = Instant::now();
        loop {
            match step["step_id"].as_str().unwrap_or("") {
                "qr" => {
                    write_qr(step["display_and_wait"]["data"].as_str().unwrap(), &args[2]);
                    println!("QR written ({} s)", start.elapsed().as_secs());
                }
                "history" => println!("history: {}", step["display_and_wait"]),
                "emoji" => println!("EMOJI {}", step["display_and_wait"]["data"].as_str().unwrap_or("")),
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
        let mut i = 3;
    while i < args.len() {
        let arg = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "wait" => {
                std::thread::sleep(Duration::from_secs(arg.parse().unwrap()));
                println!("chats: {}", rooms(&engine).len());
            }
            "count" => {
                let list = rooms(&engine);
                let (mut theirs, mut ours) = (0, 0);
                for r in &list {
                    let tl: Vec<Value> = serde_json::from_str(&engine.timeline(r["id"].as_str().unwrap().to_string(), 0, 200).unwrap_or_default()).unwrap_or_default();
                    for m in tl {
                        if m["mine"] == true { ours += 1 } else { theirs += 1 }
                    }
                }
                println!("chats {}, messages: theirs {theirs}, ours {ours}", list.len());
                i += 1;
                continue;
            }
            other => panic!("unknown step {other}"),
        }
        i += 2;
    }
    std::thread::sleep(Duration::from_secs(3));
}
