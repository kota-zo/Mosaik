//! Lab: logs in an Instagram account (IG_COOKIES, flow "cookies") and runs the engine a while,
//! to see its call signalling connect. Calls nobody. usage: ig_call_check <dir> <seconds>
use std::sync::Arc;
struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _c: String) {}
}
struct Stderr;
impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool { m.level() <= log::Level::Info }
    fn log(&self, r: &log::Record) {
        let t = r.args().to_string();
        if t.contains("call") || t.contains("page config") || r.level() <= log::Level::Warn {
            eprintln!("[{}] {}", r.level(), t.chars().take(220).collect::<String>());
        }
    }
    fn flush(&self) {}
}
fn main() {
    let _ = log::set_logger(&Stderr).map(|()| log::set_max_level(log::LevelFilter::Info));
    let a: Vec<String> = std::env::args().collect();
    let engine = omnicore::Engine::open(a[1].clone(), Arc::new(Quiet)).expect("engine");
    let cookies = std::env::var("IG_COOKIES").expect("IG_COOKIES");
    let step: serde_json::Value = serde_json::from_str(&engine.start_login("instagram".into(), "cookies".into()).unwrap()).unwrap();
    let sid = step["session_id"].as_str().unwrap().to_string();
    let mut input = serde_json::Map::new();
    for part in cookies.split("; ") {
        if let Some((k, v)) = part.split_once('=') {
            input.insert(k.to_string(), serde_json::json!(v));
        }
    }
    println!("login: {:?}", engine.submit_login(sid, serde_json::Value::Object(input).to_string()).map(|s| s.contains("complete")));
    std::thread::sleep(std::time::Duration::from_secs(a[2].parse().unwrap()));
    engine.stop();
}
