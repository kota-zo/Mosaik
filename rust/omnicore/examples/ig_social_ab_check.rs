//! Lab check of likes and comments between two Instagram test accounts, on account A's own
//! posts only: B likes and unlikes A's post, writes a "Test Mosaik" comment and a reply, likes
//! the comment, A (the post's owner) deletes B's reply, B deletes its comment. A carousel of
//! A's (if any) is read to check its slides. Everything it does it undoes. Prints statuses and
//! counts only (no names, no texts of others).
//! Usage: cargo run --example ig_social_ab_check -- <data dir A> <cookies A> <data dir B> <cookies B> <username A>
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

fn login(dir: &str, cookie_file: &str) -> Arc<omnicore::Engine> {
    let e = omnicore::Engine::open(dir.to_string(), Arc::new(Quiet)).expect("open");
    let cookies = std::fs::read_to_string(cookie_file).expect("cookies");
    let start: Value = serde_json::from_str(&e.start_login("instagram".into(), "cookies".into()).expect("start")).unwrap();
    let mut input = serde_json::Map::new();
    for part in cookies.split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            input.insert(k.to_string(), Value::String(v.to_string()));
        }
    }
    let sid = start["session_id"].as_str().unwrap().to_string();
    ok("login", e.submit_login(sid, Value::Object(input).to_string())).expect("login");
    e
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let a = login(&args[1], &args[2]);
    let b = login(&args[3], &args[4]);
    let user_a = args[5].clone();
    let l = String::new();
    let j = |s: String| serde_json::from_str::<Value>(&s).unwrap_or_default();

    let page = j(ok("A's posts", a.instagram_posts(l.clone(), user_a.clone(), String::new())).unwrap_or_default());
    let posts = page["posts"].as_array().cloned().unwrap_or_default();
    println!("      {} posts, kinds: {:?}", posts.len(), posts.iter().map(|p| p["kind"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>());
    if let Some(c) = posts.iter().find(|p| p["kind"] == "carousel") {
        let slides = c["carousel"].as_array().map(|a| a.len()).unwrap_or(0);
        println!("      carousel in the grid: {} slides, partial {}", slides, c["partial"]);
        let full = j(ok("carousel read in full (B)", b.instagram_media(l.clone(), c["id"].as_str().unwrap_or("").into())).unwrap_or_default());
        println!("      {} slides, kinds {:?}", full["carousel"].as_array().map(|a| a.len()).unwrap_or(0),
            full["carousel"].as_array().into_iter().flatten().map(|m| m["kind"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>());
    }
    let Some(post) = posts.iter().find(|p| p["kind"] != "reel").or(posts.first()).cloned() else { return };
    let id = post["id"].as_str().unwrap_or("").to_string();
    let before = j(b.instagram_media(l.clone(), id.clone()).unwrap_or_default());
    println!("      post: {} likes, liked by B: {}, {} comments", before["likes"], before["liked"], before["comments"]);

    // B likes, reads back, unlikes.
    ok("B like", b.instagram_like_media(l.clone(), id.clone(), true));
    let m = j(b.instagram_media(l.clone(), id.clone()).unwrap_or_default());
    println!("      liked: {}, likes {}", m["liked"], m["likes"]);
    ok("B unlike", b.instagram_like_media(l.clone(), id.clone(), false));
    let m = j(b.instagram_media(l.clone(), id.clone()).unwrap_or_default());
    println!("      liked: {}, likes {}", m["liked"], m["likes"]);

    // B comments and replies; likes its comment; A deletes the reply (its own post); B deletes the comment.
    let Some(c) = ok("B comment", b.instagram_comment(l.clone(), id.clone(), "Test Mosaik".into(), String::new())).map(j) else { return };
    let cid = c["id"].as_str().unwrap_or("").to_string();
    println!("      mine {}, text ok {}", c["mine"], c["text"] == "Test Mosaik");
    let reply = ok("B reply", b.instagram_comment(l.clone(), id.clone(), "Test Mosaik reply".into(), cid.clone())).map(j);
    ok("A like B's comment", a.instagram_like_comment(l.clone(), cid.clone(), true));
    let seen = j(a.instagram_comments(l.clone(), id.clone(), String::new()).unwrap_or_default());
    let row = seen["comments"].as_array().into_iter().flatten().find(|x| x["id"] == cid.as_str()).cloned().unwrap_or_default();
    println!("      A sees it: liked {}, likes {}, replies {}, mine {}", row["liked"], row["likes"], row["replies"], row["mine"]);
    let rs = j(a.instagram_comment_replies(l.clone(), cid.clone(), String::new()).unwrap_or_default());
    println!("      {} replies read", rs["comments"].as_array().map(|x| x.len()).unwrap_or(0));
    ok("A unlike B's comment", a.instagram_like_comment(l.clone(), cid.clone(), false));
    if let Some(r) = reply {
        ok("A deletes B's reply (own post)", a.instagram_delete_comment(l.clone(), id.clone(), r["id"].as_str().unwrap_or("").into()));
    }
    ok("B deletes its comment", b.instagram_delete_comment(l.clone(), id.clone(), cid.clone()));
    let after = j(b.instagram_media(l.clone(), id.clone()).unwrap_or_default());
    println!("      after: {} likes, {} comments", after["likes"], after["comments"]);
}
