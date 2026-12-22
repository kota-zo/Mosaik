//! Lab check of Slack on a test workspace: opens the engine on a data folder of its own, then
//! runs the methods given on standard input, one per line, as the desktop app calls them.
//!
//! usage: slack_lab <dir>
//!   <method> {"arg": …}   calls it and prints its answer
//!   wait <s>              lets the engine run
//!   quit
use std::io::BufRead;
use std::sync::Arc;
use std::time::{Duration, Instant};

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
        if r.target().starts_with("omnicore") && (t.contains("slack") || r.level() <= log::Level::Warn) {
            eprintln!("[{}] {}", r.level(), t.chars().take(300).collect::<String>());
        }
    }
    fn flush(&self) {}
}

fn main() {
    let _ = log::set_logger(&Stderr).map(|()| log::set_max_level(log::LevelFilter::Info));
    let dir = std::env::args().nth(1).expect("usage: slack_lab <dir>");
    let engine = omnicore::Engine::open(dir, Arc::new(Quiet)).expect("engine");
    engine.start().expect("start");
    println!("ready");
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let (method, args) = line.trim().split_once(' ').unwrap_or((line.trim(), "{}"));
        match method {
            "" => {}
            "quit" => break,
            "wait" => std::thread::sleep(Duration::from_secs(args.parse().unwrap_or(1))),
            _ => {
                let began = Instant::now();
                let answer = match serde_json::from_str(args) {
                    Ok(args) => omnicore::dispatch::dispatch(&engine, method, &args),
                    Err(e) => Err(format!("arguments: {e}")),
                };
                let took = began.elapsed().as_millis();
                match answer {
                    Ok(v) => println!("ok {method} {took}ms {v}"),
                    Err(e) => println!("ERR {method} {took}ms {e}"),
                }
            }
        }
    }
}
