//! Lab: what the engine stores for TikTok chats (TT_COOKIES). Prints shapes only: per chat,
//! message types, notices still holding "{{", rows marked unsupported. No names, no texts.
use std::sync::Arc;
struct Quiet;
impl omnicore::ChangeListener for Quiet { fn on_change(&self, _c: String) {} }
struct Err;
impl log::Log for Err {
    fn enabled(&self, m: &log::Metadata) -> bool { m.level() <= log::Level::Info && m.target().contains("tt") }
    fn log(&self, r: &log::Record) { if self.enabled(r.metadata()) { eprintln!("{}", r.args()); } }
    fn flush(&self) {}
}
fn main() {
    static L: Err = Err;
    log::set_logger(&L).ok();
    log::set_max_level(log::LevelFilter::Info);
    let dir = std::env::args().nth(1).expect("dir");
    let engine = omnicore::Engine::open(dir, Arc::new(Quiet)).expect("engine");
    if std::env::var("TT_FRESH").is_ok() {
        let cookies = std::env::var("TT_COOKIES").expect("TT_COOKIES");
        let step: serde_json::Value = serde_json::from_str(&engine.start_login("tiktok".into(), String::new()).unwrap()).unwrap();
        let sid = step["session_id"].as_str().unwrap().to_string();
        let mut input = serde_json::Map::new();
        for part in cookies.split("; ") { if let Some((k, v)) = part.split_once('=') { input.insert(k.into(), serde_json::json!(v)); } }
        println!("login ok: {}", engine.submit_login(sid, serde_json::Value::Object(input).to_string()).is_ok());
    }
    std::thread::sleep(std::time::Duration::from_secs(30));
    let rooms: Vec<serde_json::Value> = serde_json::from_str(&engine.list_rooms("tiktok".into(), 200, false).unwrap()).unwrap();
    for (i, r) in rooms.iter().enumerate() {
        let id = r["id"].as_str().or(r["room_id"].as_str()).unwrap_or("").to_string();
        let msgs: Vec<serde_json::Value> = serde_json::from_str(&engine.timeline(id, 0, 200).unwrap_or("[]".into())).unwrap_or_default();
        let mut kinds = std::collections::BTreeMap::<String, usize>::new();
        let (mut braces, mut unsup, mut read) = (0, 0, 0);
        for m in &msgs {
            *kinds.entry(m["content"]["msgtype"].as_str().unwrap_or("?").to_string()).or_default() += 1;
            let c = m["content"].to_string();
            if c.contains("{{") { braces += 1; }
            if c.contains("com.omnichat.unsupported") { unsup += 1; }
            if m["read"].as_bool() == Some(true) { read += 1; }
        }
        println!("chat {i}: {} msgs {kinds:?} braces {braces} unsupported {unsup} read-marked {read}", msgs.len());
    }
    engine.stop();
}
