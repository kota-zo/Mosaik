//! Lab check of the Reels feed, likes, comments and reposts on the Instagram lab account
//! (which the user lent for this): everything it does it undoes (unlike, delete
//! the test comments, take the repost back). Prints statuses and counts only.
//! Usage: cargo run --example ig_social_check -- <data dir> <cookie file>
use serde_json::Value;
use std::sync::Arc;

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _change_json: String) {}
}

fn ok<T>(what: &str, r: Result<T, omnicore::EngineError>) -> Option<T> {
    match r {
        Ok(v) => {
            println!("ok    {what}");
            Some(v)
        }
        Err(e) => {
            println!("FAIL  {what}: {e}");
            None
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let e = omnicore::Engine::open(args[1].clone(), Arc::new(Quiet)).expect("open");
    let cookies = std::fs::read_to_string(&args[2]).expect("cookies");
    let start: Value = serde_json::from_str(&e.start_login("instagram".into(), "cookies".into()).expect("start")).unwrap();
    let mut input = serde_json::Map::new();
    for part in cookies.split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            input.insert(k.to_string(), Value::String(v.to_string()));
        }
    }
    let sid = start["session_id"].as_str().unwrap().to_string();
    ok("login", e.submit_login(sid, Value::Object(input).to_string())).expect("login");
    let l = String::new();
    let j = |s: String| serde_json::from_str::<Value>(&s).unwrap();

    // The feed, two pages.
    let p1 = j(ok("reels feed page 1", e.instagram_reels_feed(l.clone(), String::new())).unwrap_or_default());
    let posts = p1["posts"].as_array().cloned().unwrap_or_default();
    println!("      {} reels, {} with video, next: {}", posts.len(), posts.iter().filter(|p| p["video"] != "" && !p["video"].is_null()).count(), p1["next"] != "");
    if let Some(n) = p1["next"].as_str().filter(|n| !n.is_empty()) {
        let p2 = j(ok("reels feed page 2", e.instagram_reels_feed(l.clone(), n.into())).unwrap_or_default());
        let ids1: Vec<&Value> = posts.iter().map(|p| &p["id"]).collect();
        let p2posts = p2["posts"].as_array().cloned().unwrap_or_default();
        println!("      {} reels, {} already on page 1", p2posts.len(), p2posts.iter().filter(|p| ids1.contains(&&p["id"])).count());
    }
    // The most commented reel of the page.
    let Some(reel) = posts.iter().max_by_key(|p| p["comments"].as_i64().unwrap_or(0)).cloned() else { return };
    let id = reel["id"].as_str().unwrap().to_string();
    println!("      reel with {} comments, liked: {}", reel["comments"], reel["liked"]);

    // Who liked it (an empty list when the author hides it).
    let likers = j(ok("likers", e.instagram_likers(l.clone(), id.clone())).unwrap_or_else(|| "[]".into()));
    println!("      {} likers shown", likers.as_array().map(|a| a.len()).unwrap_or(0));

    // Like, read back, unlike.
    ok("like", e.instagram_like_media(l.clone(), id.clone(), true));
    let m = j(ok("read media", e.instagram_media(l.clone(), id.clone())).unwrap_or_default());
    println!("      liked now: {}", m["liked"]);
    ok("unlike", e.instagram_like_media(l.clone(), id.clone(), false));
    let m = j(e.instagram_media(l.clone(), id.clone()).unwrap_or_default());
    println!("      liked after unlike: {}", m["liked"]);

    // Comments: two pages, replies of the first comment that has some.
    let c1 = j(ok("comments page 1", e.instagram_comments(l.clone(), id.clone(), String::new())).unwrap_or_default());
    let cs = c1["comments"].as_array().cloned().unwrap_or_default();
    println!("      {} comments, next: {}", cs.len(), c1["next"] != "");
    if let Some(n) = c1["next"].as_str().filter(|n| !n.is_empty()) {
        let c2 = j(ok("comments page 2", e.instagram_comments(l.clone(), id.clone(), n.into())).unwrap_or_default());
        println!("      {} more", c2["comments"].as_array().map(|a| a.len()).unwrap_or(0));
    }
    if let Some(parent) = cs.iter().find(|c| c["replies"].as_i64().unwrap_or(0) > 0) {
        let r = j(ok("replies", e.instagram_comment_replies(l.clone(), parent["id"].as_str().unwrap().into(), String::new())).unwrap_or_default());
        println!("      {} of {} replies", r["comments"].as_array().map(|a| a.len()).unwrap_or(0), parent["replies"]);
    }
    // Like a comment and take it back.
    if let Some(c) = cs.first() {
        let cid = c["id"].as_str().unwrap().to_string();
        ok("like comment", e.instagram_like_comment(l.clone(), cid.clone(), true));
        ok("unlike comment", e.instagram_like_comment(l.clone(), cid, false));
    }
    // Write a comment and a reply to it, then delete both.
    if let Some(mine) = ok("comment", e.instagram_comment(l.clone(), id.clone(), "Test Mosaik".into(), String::new())).map(j) {
        let cid = mine["id"].as_str().unwrap_or("").to_string();
        println!("      new comment mine: {}, text ok: {}", mine["mine"], mine["text"] == "Test Mosaik");
        if let Some(reply) = ok("reply", e.instagram_comment(l.clone(), id.clone(), "Test Mosaik réponse".into(), cid.clone())).map(j) {
            ok("delete reply", e.instagram_delete_comment(l.clone(), id.clone(), reply["id"].as_str().unwrap_or("").into()));
        }
        ok("delete comment", e.instagram_delete_comment(l.clone(), id.clone(), cid));
    }
    // Repost and take it back.
    if let Some(r) = ok("repost", e.instagram_repost(l.clone(), id.clone())) {
        let m = j(e.instagram_media(l.clone(), id.clone()).unwrap_or_default());
        println!("      media knows the repost: {}", m["repost_id"] == r.as_str());
        ok("unrepost", e.instagram_unrepost(l.clone(), id.clone(), String::new()));
    }
    // A test reply left by the website capture of 29 Nov (its comment was deleted).
    if args.len() > 3 {
        ok("delete old reply", e.instagram_delete_comment(l.clone(), args[3].clone(), args[4].clone()));
    }
}
