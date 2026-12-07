//! Lab check of TikTok's feed and comments as the engine reads them (the lab's test account's
//! session; TT_COOKIES = a Cookie header file). Prints counts and shapes only.
//! usage: tt_social_check <dir> <cookies file>
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _: String) {}
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let e = omnicore::Engine::open(a[1].clone(), Arc::new(Quiet)).expect("open");
    let cookies = std::fs::read_to_string(&a[2]).expect("cookies");
    let start: Value = serde_json::from_str(&e.start_login("tiktok".into(), "cookies".into()).unwrap()).unwrap();
    let mut input = serde_json::Map::new();
    for part in cookies.split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            input.insert(k.into(), Value::String(v.into()));
        }
    }
    e.submit_login(start["session_id"].as_str().unwrap().into(), Value::Object(input).to_string()).expect("login");
    std::thread::sleep(Duration::from_secs(3));
    let mut ok = true;
    let mut check = |name: &str, good: bool, detail: String| {
        println!("{} {name} {detail}", if good { "ok" } else { "FAIL" });
        ok &= good;
    };
    let feed_raw = e.tiktok_feed(String::new()).unwrap_or_else(|x| { eprintln!("feed: {x}"); String::new() });
    let feed: Value = serde_json::from_str(&feed_raw).unwrap_or(Value::Null);
    let posts = feed["posts"].as_array().cloned().unwrap_or_default();
    check("tiktok feed", !posts.is_empty(), format!("{} videos, next {:?}", posts.len(), feed["next"].as_str().unwrap_or("")));
    let with_music = posts.iter().filter(|p| p["music"]["id"].as_str().is_some_and(|s| !s.is_empty())).count();
    check("tiktok feed sounds", with_music > 0, format!("{with_music} with a sound"));
    let cookie = e.tiktok_video_cookie();
    check("tiktok video cookie", cookie.starts_with("tt_chain_token="), String::new());
    if let Some(p) = posts.iter().find(|p| p["comments"].as_i64().unwrap_or(0) > 3) {
        let id = p["id"].as_str().unwrap_or("").to_string();
        let c: Value = serde_json::from_str(&e.tiktok_comments(id.clone(), String::new(), String::new()).unwrap_or_default()).unwrap_or(Value::Null);
        let list = c["comments"].as_array().cloned().unwrap_or_default();
        check("tiktok comments", !list.is_empty(), format!("{} comments, more {}", list.len(), !c["next"].as_str().unwrap_or("").is_empty()));
        if let Some(top) = list.iter().find(|x| x["replies"].as_i64().unwrap_or(0) > 0) {
            let r: Value = serde_json::from_str(&e.tiktok_comments(id, top["id"].as_str().unwrap_or("").into(), String::new()).unwrap_or_default()).unwrap_or(Value::Null);
            let n = r["comments"].as_array().map(|l| l.len()).unwrap_or(0);
            check("tiktok replies", n > 0, format!("{n} replies"));
        }
    }
    std::process::exit(if ok { 0 } else { 1 });
}
