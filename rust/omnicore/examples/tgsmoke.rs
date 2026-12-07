//! Lab check of the engine's Telegram with a saved session: prints counts only.
//! Usage: cargo run --example tgsmoke -- <data dir holding telegram.session.json>
use std::sync::Arc;

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _change_json: String) {}
}

fn main() {
    let dir = std::env::args().nth(1).expect("dir");
    let e = omnicore::Engine::open(dir, Arc::new(Quiet)).expect("open");
    e.start().expect("start");
    std::thread::sleep(std::time::Duration::from_secs(25));
    let rooms = e.list_rooms("telegram".into(), 0, false).unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&rooms).unwrap_or_default();
    println!("rooms: {}", v.as_array().map(|a| a.len()).unwrap_or(0));
    let n: serde_json::Value = serde_json::from_str(&e.networks().unwrap_or_default()).unwrap_or_default();
    for x in n.as_array().unwrap() { if x["id"] == "telegram" { println!("telegram: logins {} flows {}", x["logins"].as_array().map(|a| a.len()).unwrap_or(0), x["flows"].as_array().map(|a| a.len()).unwrap_or(0)); if let Some(l) = x["logins"].get(0) { println!("state: {}", l["state"]); } } }
    if let Some(id) = v[0]["id"].as_str() {
        let tl: serde_json::Value = serde_json::from_str(&e.timeline(id.into(), 0, 20).unwrap_or_default()).unwrap_or_default();
        println!("timeline of first room: {}", tl.as_array().map(|a| a.len()).unwrap_or(0));
        // A file of the newest chats, fetched from Telegram.
        let mut fetched = None;
        for r in v.as_array().unwrap().iter().take(15) {
            let tl: serde_json::Value = serde_json::from_str(&e.timeline(r["id"].as_str().unwrap().into(), 0, 20).unwrap_or_default()).unwrap_or_default();
            if let Some(url) = tl.as_array().and_then(|a| a.iter().find_map(|m| m["content"]["url"].as_str().map(String::from))) {
                fetched = Some(e.media_path(url).map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)).map_err(|x| x.to_string()));
                break;
            }
        }
        println!("media download: {:?}", fetched.map(|r| r.map(|n| n > 0)));
    }
}
