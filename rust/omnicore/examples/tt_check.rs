//! Lab check of the TikTok client: the Cookie header in TT_COOKIES; prints counts and shapes
//! only (no names, no message text).
use std::sync::Arc;

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _change_json: String) {}
}

fn main() {
    let dir = std::env::args().nth(1).expect("dir");
    let engine = omnicore::Engine::open(dir, Arc::new(Quiet)).expect("engine");
    let cookies = std::env::var("TT_COOKIES").expect("TT_COOKIES");
    let step: serde_json::Value = serde_json::from_str(&engine.start_login("tiktok".into(), String::new()).expect("start")).unwrap();
    let sid = step["session_id"].as_str().unwrap().to_string();
    let mut input = serde_json::Map::new();
    for part in cookies.split("; ") {
        if let Some((k, v)) = part.split_once('=') {
            input.insert(k.to_string(), serde_json::json!(v));
        }
    }
    let done = engine.submit_login(sid, serde_json::Value::Object(input).to_string());
    println!("login: {}", done.as_ref().map(|s| s.contains("complete")).unwrap_or(false));
    if let Err(e) = done {
        println!("error: {e:?}");
        return;
    }
    std::thread::sleep(std::time::Duration::from_secs(25));
    let rooms: Vec<serde_json::Value> = serde_json::from_str(&engine.list_rooms("tiktok".into(), 200, false).unwrap()).unwrap();
    let named = rooms.iter().filter(|r| !r["name"].as_str().unwrap_or("").is_empty()).count();
    let pics = rooms.iter().filter(|r| r["avatar"].as_str().unwrap_or("").starts_with("https://")).count();
    let dms = rooms.iter().filter(|r| r["is_dm"].as_bool().unwrap_or(false)).count();
    let unread = rooms.iter().filter(|r| r["unread"].as_i64().unwrap_or(0) > 0 || r["has_unread"].as_bool().unwrap_or(false)).count();
    println!("chats {} (dm {dms}), named {named}, with picture {pics}, unread {unread}", rooms.len());
    if let Some(r) = rooms.first() {
        let keys: Vec<&String> = r.as_object().unwrap().keys().collect();
        println!("room keys: {keys:?}");
        let id = r["id"].as_str().or(r["room_id"].as_str()).unwrap_or("").to_string();
        let msgs: Vec<serde_json::Value> = serde_json::from_str(&engine.timeline(id, 0, 50).unwrap_or("[]".into())).unwrap_or_default();
        let kinds: std::collections::BTreeMap<String, usize> = msgs.iter().fold(Default::default(), |mut m, x| {
            *m.entry(x["content"]["msgtype"].as_str().or(x["msgtype"].as_str()).unwrap_or("?").to_string()).or_default() += 1;
            m
        });
        println!("first chat: {} messages {kinds:?}", msgs.len());
    }
    engine.stop();
}
