//! Lab check of publishing on the Instagram lab account (lent for this; its username in IG_USER): a photo
//! post, a reel and a video story, each read back then deleted; and the sound of the feed's
//! reels, with one sound's page. Prints statuses only.
//! Usage: cargo run --example ig_publish_check -- <data dir> <cookie file> <photo.jpg> <video.mp4> <cover.jpg> [old ids to delete…]
use serde_json::Value;
use std::sync::Arc;

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _change_json: String) {}
}

fn ok<T>(what: &str, r: Result<T, omnicore::EngineError>) -> Option<T> {
    match r {
        Ok(v) => { println!("ok    {what}"); Some(v) }
        Err(e) => { println!("FAIL  {what}: {e}"); None }
    }
}

/// Whether the dir already holds an Instagram login (then it is used as it is: the same browser
/// and device as every run, never a new login made from the cookies).
fn has_login(e: &omnicore::Engine) -> bool {
    serde_json::from_str::<Value>(&e.networks().unwrap_or_default()).ok().and_then(|n| {
        n.as_array()?.iter().find(|x| x["id"] == "instagram").map(|x| x["logins"].as_array().is_some_and(|l| !l.is_empty()))
    }).unwrap_or(false)
}

/// Waits (60 s at most) for the login to be connected.
fn wait_connected(e: &omnicore::Engine) {
    for _ in 0..120 {
        let n: Value = serde_json::from_str(&e.networks().unwrap_or_default()).unwrap_or(Value::Null);
        let st = n.as_array().and_then(|a| a.iter().find(|x| x["id"] == "instagram")).and_then(|x| x["logins"][0]["state"].as_str().map(String::from));
        if st.as_deref() == Some("CONNECTED") {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let e = omnicore::Engine::open(a[1].clone(), Arc::new(Quiet)).expect("open");
    // The saved logins connect as when the app starts.
    let _ = e.start();
    if !has_login(&e) {
        let cookies = std::fs::read_to_string(&a[2]).expect("cookies");
        let start: Value = serde_json::from_str(&e.start_login("instagram".into(), "cookies".into()).expect("start")).unwrap();
        let mut input = serde_json::Map::new();
        for part in cookies.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                input.insert(k.to_string(), Value::String(v.to_string()));
            }
        }
        if let Err(err) = e.submit_login(start["session_id"].as_str().unwrap().into(), Value::Object(input).to_string()) {
            if !err.to_string().contains("already connected") { panic!("login: {err}") }
        }
    }
    wait_connected(&e);
    let l = String::new();
    let j = |s: String| serde_json::from_str::<Value>(&s).unwrap_or(Value::Null);

    if let Ok(ids) = std::env::var("CHECK") {
        for id in ids.split(',') {
            match e.instagram_media(l.clone(), id.into()) { Ok(m) => { let m = j(m); println!("media {id}: exists, kind {} caption {}", m["kind"], m["caption"]) } Err(err) => println!("media {id}: {err}") }
        }
    }
    if std::env::var("REEL").is_ok() {
        match e.instagram_post_video(l.clone(), a[4].clone(), a[5].clone(), 720, 1280, 5000, "Test Mosaik".into(), false) {
            Ok(id) => { println!("ok    reel {id}"); ok("delete reel", e.instagram_delete_post(l.clone(), id)); }
            Err(err) => println!("FAIL  reel: {err}"),
        }
        let p = j(e.instagram_posts(l.clone(), std::env::var("IG_USER").expect("IG_USER").into(), String::new()).unwrap_or_default());
        for x in p["posts"].as_array().into_iter().flatten() { println!("left post {}", x["id"]); }
        return;
    }
    if std::env::var("STORY").is_ok() {
        let photo = ok("post photo story", e.instagram_post_story(l.clone(), a[3].clone()));
        let video = ok("post video story", e.instagram_post_video(l.clone(), a[4].clone(), a[5].clone(), 720, 1280, 5000, String::new(), true));
        println!("      ids photo {:?} video {:?}", photo, video);
        for i in 0..6 {
            std::thread::sleep(std::time::Duration::from_secs(10));
            let st = j(e.instagram_story_items(l.clone(), std::env::var("IG_STORY_OWNER").expect("IG_STORY_OWNER: the account's numeric id")).unwrap_or_default());
            let ids: Vec<String> = st.as_array().into_iter().flatten().map(|x| format!("{}:{}", x["id"], x["kind"])).collect();
            println!("      after {}s: {:?}", (i + 1) * 10, ids);
            if ids.len() >= 2 { break }
        }
        for id in [photo, video].into_iter().flatten() {
            ok(&format!("delete story {id}"), e.instagram_delete_post(l.clone(), id));
        }
        let st = j(e.instagram_story_items(l.clone(), std::env::var("IG_STORY_OWNER").expect("IG_STORY_OWNER: the account's numeric id")).unwrap_or_default());
        println!("      left: {}", st.as_array().map(|a| a.len()).unwrap_or(0));
        return;
    }
    if std::env::var("LIST").is_ok() {
        let p = j(e.instagram_posts(l.clone(), std::env::var("IG_USER").expect("IG_USER").into(), String::new()).unwrap_or_default());
        for x in p["posts"].as_array().into_iter().flatten() { println!("post {} {} {}", x["id"], x["kind"], x["caption"]); }
        let me = j(e.instagram_profile(l.clone(), std::env::var("IG_USER").expect("IG_USER").into()).unwrap_or_default());
        println!("me keys {:?}", me.as_object().map(|o| o.keys().take(12).cloned().collect::<Vec<_>>()));
        let st = j(e.instagram_story_items(l.clone(), std::env::var("IG_STORY_OWNER").expect("IG_STORY_OWNER: the account's numeric id")).unwrap_or_default());
        for x in st.as_array().into_iter().flatten() { println!("story {} {}", x["id"], x["media_id"]); }
        return;
    }
    for old in a.iter().skip(6) {
        ok(&format!("delete old {old}"), e.instagram_delete_post(l.clone(), old.clone()));
    }
    // Sounds of the feed, and one sound's page.
    if let Some(feed) = ok("reels feed", e.instagram_reels_feed(l.clone(), String::new())).map(j) {
        let posts = feed["posts"].as_array().cloned().unwrap_or_default();
        let with: Vec<&Value> = posts.iter().filter(|p| p["music"].is_object()).collect();
        println!("      {} of {} reels say their sound ({} songs)", with.len(), posts.len(), with.iter().filter(|p| p["music"]["original"] == false).count());
        if let Some(p) = with.first() {
            let m = &p["music"];
            println!("      sound: title {}, artist {}, audio {}", m["title"] != "", m["artist"] != "", m["audio"] != "");
            if let Some(page) = ok("sound page", e.instagram_audio(l.clone(), m["id"].as_str().unwrap_or("").into(), m["asset_id"].as_str().unwrap_or("").into(), String::new())).map(j) {
                println!("      {} reels ({}), music known: {}, next: {}", page["posts"].as_array().map(|x| x.len()).unwrap_or(0), page["count"], page["music"].is_object(), page["next"] != "");
            }
        }
    }
    if std::env::var("ONLY_DELETE").is_ok() { return }
    // A photo post.
    if let Some(id) = ok("post photo", e.instagram_post_photo(l.clone(), a[3].clone(), "Test Mosaik (publié puis supprimé par le test)".into())) {
        let m = j(e.instagram_media(l.clone(), id.clone()).unwrap_or_default());
        println!("      read back: caption ok {}", m["caption"].as_str().is_some_and(|c| c.starts_with("Test Mosaik")));
        ok("delete photo", e.instagram_delete_post(l.clone(), id));
    }
    // A reel.
    if let Some(id) = ok("post reel", e.instagram_post_video(l.clone(), a[4].clone(), a[5].clone(), 720, 1280, 5000, "Test Mosaik".into(), false)) {
        let m = j(e.instagram_media(l.clone(), id.clone()).unwrap_or_default());
        println!("      read back: kind {}", m["kind"]);
        ok("delete reel", e.instagram_delete_post(l.clone(), id));
    }
    // A video story.
    if let Some(id) = ok("post video story", e.instagram_post_video(l.clone(), a[4].clone(), a[5].clone(), 720, 1280, 5000, String::new(), true)) {
        ok("delete story", e.instagram_delete_post(l.clone(), id));
    }
}
