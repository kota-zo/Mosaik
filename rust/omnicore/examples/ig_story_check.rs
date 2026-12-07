//! Lab check of story mentions and reshares between the two Instagram lab accounts.
//! usage: ig_story_check <dir> <cookies file> post <photo> <extra fields JSON>   (prints the story's media keys)
//!        ig_story_check <dir> <cookies file> delete <id>
//!        ig_story_check <dir> <cookies file> music <query> | suggest <for_you|trending> | who <name> | story <story JSON>
//!        ig_story_check <dir> <cookies file> profile <username>             (pk)
//!        ig_story_check <dir> <cookies file> stories <username>             (story items of a user ID, as the app reads them)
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
    let logged = |e: &omnicore::Engine| {
        let nets: Value = serde_json::from_str(&e.networks().unwrap()).unwrap();
        nets.as_array().unwrap().iter().any(|n| n["id"] == "instagram" && n["logins"].as_array().is_some_and(|l| !l.is_empty()))
    };
    // Logs in with the cookies the first time only (the dir keeps the login).
    if !logged(&e) {
        let cookies = std::fs::read_to_string(&a[2]).expect("cookies");
        let start: Value = serde_json::from_str(&e.start_login("instagram".into(), "cookies".into()).unwrap()).unwrap();
        let mut input = serde_json::Map::new();
        for part in cookies.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                input.insert(k.into(), Value::String(v.into()));
            }
        }
        e.submit_login(start["session_id"].as_str().unwrap().into(), Value::Object(input).to_string()).expect("login");
    } else {
        let _ = e.start();
    }
    std::thread::sleep(Duration::from_secs(4));
    let nets: Value = serde_json::from_str(&e.networks().unwrap()).unwrap();
    let login = nets.as_array().unwrap().iter().find(|n| n["id"] == "instagram").and_then(|n| n["logins"][0]["id"].as_str()).unwrap_or("").to_string();
    match a[3].as_str() {
        "post" => match e.instagram_post_story_raw(login, a[4].clone(), a[5].clone()) {
            Ok(r) => {
                let v: Value = serde_json::from_str(&r).unwrap();
                println!("ok id {}", v["id"]);
                let m = &v["media"];
                let mut keys: Vec<&String> = m.as_object().map(|o| o.keys().collect()).unwrap_or_default();
                keys.sort();
                println!("keys {keys:?}");
                for k in ["reel_mentions", "story_music_stickers", "music_metadata", "is_story_image_with_music", "audience", "story_feed_media", "reshared_story_media_author", "story_bloks_stickers", "is_reshare_of_text_post_app_media_in_ig", "reshared_media", "story_app_attribution"] {
                    if !m[k].is_null() {
                        println!("{k}: {}", m[k].to_string().chars().take(400).collect::<String>());
                    }
                }
            }
            Err(x) => println!("FAIL {x}"),
        },
        "music" => println!("{}", e.instagram_music_search(login, a[4].clone()).map(|s| s.chars().take(1500).collect::<String>()).unwrap_or_else(|x| x.to_string())),
        "suggest" => println!("{}", e.instagram_music_suggestions(login, a[4].clone()).map(|s| s.chars().take(1500).collect::<String>()).unwrap_or_else(|x| x.to_string())),
        "who" => println!("{}", e.instagram_mention_search(login, a[4].clone()).unwrap_or_else(|x| x.to_string())),
        // post_story as the app calls it (a story JSON); then the story as the app reads it back.
        "story" => println!("{:?}", e.post_story("instagram".into(), login, a[4].clone())),
        "delete" => println!("{:?}", e.instagram_delete_post(login, a[4].clone())),
        "profile" => {
            let p: Value = serde_json::from_str(&e.instagram_profile(login, a[4].clone()).unwrap_or_default()).unwrap_or(Value::Null);
            println!("pk {}", p["id"]);
        }
        "stories" => println!("{}", e.instagram_story_items(login, a[4].clone()).map(|s| s.chars().take(3000).collect::<String>()).unwrap_or_else(|x| x.to_string())),
        "mention" => println!("{:?}", e.instagram_post_story_mentioning(login, a[4].clone(), format!("[{{\"user_id\":\"{}\",\"x\":0.5,\"y\":0.8,\"width\":0.5,\"height\":0.07}}]", a[5]))),
        "accept" => {
            // Accepts only the follow request of the given user ID (the other lab account).
            let reqs: Value = serde_json::from_str(&e.instagram_follow_requests(login.clone()).unwrap_or_default()).unwrap_or(Value::Null);
            let found = reqs.as_array().into_iter().flatten().any(|u| u["id"].as_str() == Some(a[4].as_str()) || u["pk"].as_str() == Some(a[4].as_str()));
            println!("request found: {found}");
            if found { println!("{:?}", e.instagram_answer_follow(login, a[4].clone(), true)); }
        }
        "tray" => println!("{}", e.instagram_stories(login).map(|s| s.chars().take(1500).collect::<String>()).unwrap_or_else(|x| x.to_string())),
        "likers" => {
            let l: Value = serde_json::from_str(&e.instagram_likers(login, a[4].clone()).unwrap_or_else(|x| { println!("FAIL {x}"); "[]".into() })).unwrap_or(Value::Null);
            let list = l.as_array().cloned().unwrap_or_default();
            println!("{} likers; with picture {}; fields {:?}", list.len(), list.iter().filter(|x| !x["pic"].as_str().unwrap_or("").is_empty()).count(), list.first().and_then(|x| x.as_object()).map(|o| o.keys().cloned().collect::<Vec<_>>()));
        }
        "dm" => {
            let _ = e.start();
            std::thread::sleep(Duration::from_secs(25));
            let rooms: Value = serde_json::from_str(&e.list_rooms("instagram".into(), 100, false).unwrap_or_default()).unwrap_or(Value::Null);
            let room = rooms.as_array().into_iter().flatten().find(|r| r["name"].as_str().unwrap_or("").to_lowercase().contains(&a[4].to_lowercase())).and_then(|r| r["id"].as_str()).unwrap_or("").to_string();
            let tl: Value = serde_json::from_str(&e.timeline(room, 0, 6).unwrap_or_default()).unwrap_or(Value::Null);
            for m in tl.as_array().into_iter().flatten() {
                let c = &m["content"];
                let mut keys: Vec<&String> = c.as_object().map(|o| o.keys().collect()).unwrap_or_default();
                keys.sort();
                println!("{} mine={} type={} body={:?} keys={keys:?}", m["ts"], m["mine"], c["msgtype"], c["body"].as_str().unwrap_or("").chars().take(80).collect::<String>());
                for k in ["com.omnichat.instagram_share", "com.omnichat.share", "com.omnichat.story"] {
                    if !c[k].is_null() { println!("   {k}: {}", c[k].to_string().chars().take(500).collect::<String>()); }
                }
            }
        }
        _ => {}
    }
}
