//! Prints what the engine answers on its demo data (seed_demo), to check the UI's models
//! against the real JSON: `cargo run --example demo_dump -- /tmp/mosaik-demo`.

use std::sync::Arc;

use omnicore::{ChangeListener, Engine};

struct Quiet;
impl ChangeListener for Quiet {
    fn on_change(&self, _change_json: String) {}
}

fn pretty(s: &str) -> String {
    serde_json::from_str::<serde_json::Value>(s).map(|v| serde_json::to_string_pretty(&v).unwrap()).unwrap_or_else(|_| s.to_string())
}

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "/tmp/mosaik-demo".into());
    let e = Engine::open(dir, Arc::new(Quiet)).expect("open");
    e.seed_demo().expect("seed");
    println!("== networks\n{}", pretty(&e.networks().unwrap()));
    let rooms = e.list_rooms(String::new(), 200, false).unwrap();
    println!("== list_rooms\n{}", pretty(&rooms));
    let v: serde_json::Value = serde_json::from_str(&rooms).unwrap();
    for r in v.as_array().unwrap().iter().take(3) {
        let id = r["id"].as_str().unwrap().to_string();
        println!("== timeline {id}\n{}", pretty(&e.timeline(id.clone(), 0, 30).unwrap()));
        println!("== room_info {id}\n{}", pretty(&e.room_info(id.clone()).unwrap_or_default()));
    }
    println!("== statuses\n{}", pretty(&e.statuses().unwrap_or_default()));
    println!("== ghost\n{}", pretty(&e.ghost().unwrap_or_default()));
    println!("== premium_status\n{}", pretty(&e.premium_status().unwrap_or_default()));
    println!("== search\n{}", pretty(&e.search("a".into(), 5).unwrap_or_default()));
    println!("== start_login whatsapp\n{}", pretty(&e.start_login("whatsapp".into(), "phone".into()).unwrap_or_default()));
}
