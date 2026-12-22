//! Lab check of the engine's Instagram: logs in with cookies from a file, then prints counts
//! only. Usage: cargo run --example igsmoke -- <data dir> <cookie file>
use std::sync::Arc;

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _change_json: String) {}
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let e = omnicore::Engine::open(args[1].clone(), Arc::new(Quiet)).expect("open");
    let cookies = std::fs::read_to_string(&args[2]).expect("cookies");
    let start: serde_json::Value = serde_json::from_str(&e.start_login("instagram".into(), "cookies".into()).expect("start")).unwrap();
    let mut input = serde_json::Map::new();
    for part in cookies.split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            input.insert(k.to_string(), serde_json::Value::String(v.to_string()));
        }
    }
    let sid = start["session_id"].as_str().unwrap().to_string();
    match e.submit_login(sid, serde_json::Value::Object(input).to_string()) {
        Ok(_) => println!("login: ok"),
        Err(err) => {
            println!("login: {err}");
            return;
        }
    }
    let count = |r: Result<String, omnicore::EngineError>| match r {
        Ok(s) => match serde_json::from_str::<serde_json::Value>(&s) {
            Ok(serde_json::Value::Array(a)) => format!("{} items", a.len()),
            Ok(v) => format!("object with {} keys", v.as_object().map(|o| o.len()).unwrap_or(0)),
            Err(_) => "not json".into(),
        },
        Err(err) => format!("error: {err}"),
    };
    std::thread::sleep(std::time::Duration::from_secs(20));
    let rooms = e.list_rooms("instagram".into(), 0, false);
    let copy = rooms.as_ref().map(|s| s.clone()).map_err(|e| omnicore::EngineError::msg(e.to_string()));
    println!("rooms: {}", count(copy));
    if let Ok(r) = rooms {
        let v: serde_json::Value = serde_json::from_str(&r).unwrap();
        if let Some(id) = v[0]["id"].as_str() {
            println!("timeline of first room: {}", count(e.timeline(id.into(), 0, 50)));
            println!("pinned: {}", count(e.instagram_pinned(id.into())));
        }
    }
    println!("stories: {}", count(e.instagram_stories(String::new())));
    println!("notes: {}", count(e.instagram_notes(String::new())));
    println!("requests: {}", count(e.instagram_requests(String::new())));
    println!("follow requests: {}", count(e.instagram_follow_requests(String::new())));
    println!("own profile: {}", count(e.instagram_profile(String::new(), e.my_profile("instagram".into(), String::new()).ok().and_then(|p| serde_json::from_str::<serde_json::Value>(&p).ok()).and_then(|p| p["login_id"].as_str().map(String::from)).unwrap_or_default())));
    println!("search: {}", count(e.search_users("instagram".into(), "instagram".into())));
    if let Ok(t) = e.instagram_stories(String::new()) {
        let t: serde_json::Value = serde_json::from_str(&t).unwrap();
        if let Some(uid) = t[0]["user_id"].as_str() {
            let items = e.instagram_story_items(String::new(), uid.into());
            println!("story items: {}", count(items.as_ref().map(|s| s.clone()).map_err(|x| omnicore::EngineError::msg(x.to_string()))));
            if let Ok(items) = items {
                let items: serde_json::Value = serde_json::from_str(&items).unwrap();
                if let Some(img) = items[0]["image"].as_str() {
                    println!("story image download: {}", e.media_path(img.into()).map(|p| std::fs::metadata(p).map(|m| m.len() > 1000).unwrap_or(false)).unwrap_or(false));
                }
            }
        }
    }
    if std::env::var("IG_WRITE").is_ok() {
        // Only the note this run made is deleted: a new one of ours with this run's words.
        let words = format!("test {}", std::process::id());
        let mut mine = None;
        match e.instagram_set_note(String::new(), words.clone()) {
            Ok(()) => {
                let notes: serde_json::Value = serde_json::from_str(&e.instagram_notes(String::new()).unwrap_or_default()).unwrap_or_default();
                mine = notes.as_array().and_then(|a| a.iter().find(|n| n["mine"] == true && n["text"] == words.as_str())).cloned();
            }
            Err(x) => println!("set note: {x}"),
        }
        println!("own note listed: {}", mine.is_some());
        if let Some(n) = mine {
            println!("delete note: {:?}", e.instagram_delete_note(String::new(), n["id"].as_str().unwrap_or_default().into()).map_err(|x| x.to_string()));
        }
    }
    println!("networks: {}", e.networks().map(|n| n.contains("\"CONNECTED\"")).unwrap_or(false));
}
