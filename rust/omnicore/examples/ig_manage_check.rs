//! Lab check of Instagram chat management between the two lab accounts (A and B, which the
//! user lent for this), each step checked from the other side where it shows there:
//!
//!   latency (A writes, how long until B has it) · typing (A types, B sees it) · group (A makes
//!   one with B, renames it, takes B out, adds B back, leaves and deletes it) · block (A blocks
//!   B, then unblocks) · comment likers (of a comment on a reel of the feed) · carousel (A posts
//!   two photos as one post, then deletes it)
//!
//! Prints one JSON line per step ({step, ok, ms, detail}); nothing of anyone else. Texts start
//! with "Test Mosaik". MOSAIK_IG_NO_LIVE=1 measures the latency of the inbox polling alone.
//!
//! usage: ig_manage_check <dir A> <cookies A> <username of B> <dir B> <cookies B> <username of A> <steps,…> [photo1 photo2]
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The typing events a side hears (room IDs).
#[derive(Default)]
struct Heard(Mutex<Vec<String>>);
impl omnicore::ChangeListener for Heard {
    fn on_change(&self, change_json: String) {
        let v: Value = serde_json::from_str(&change_json).unwrap_or(Value::Null);
        if v["kind"] == "typing" && v.pointer("/data/timeout_ms").and_then(Value::as_i64).unwrap_or(0) > 0 {
            self.0.lock().unwrap().push(v["room_id"].as_str().unwrap_or("").to_string());
        }
    }
}

fn j(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

fn step(name: &str, ok: bool, t: Instant, detail: &str) -> bool {
    println!("{}", json!({ "step": name, "ok": ok, "ms": t.elapsed().as_millis() as u64, "detail": detail }));
    ok
}

fn connect(e: &omnicore::Engine, cookie_file: &str) -> Result<(), String> {
    let logged = || -> Option<String> {
        let n = j(&e.networks().ok()?);
        let net = n.as_array()?.iter().find(|x| x["id"] == "instagram")?.clone();
        Some(net["logins"].as_array()?.first()?["state"].as_str().unwrap_or("").to_string())
    };
    if logged().is_none() {
        let cookies = std::fs::read_to_string(cookie_file).map_err(|e| e.to_string())?;
        let start = j(&e.start_login("instagram".into(), "cookies".into()).map_err(|e| e.to_string())?);
        let mut input = serde_json::Map::new();
        for part in cookies.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                input.insert(k.to_string(), Value::String(v.to_string()));
            }
        }
        e.submit_login(start["session_id"].as_str().unwrap_or("").into(), Value::Object(input).to_string()).map_err(|e| e.to_string())?;
    }
    let t = Instant::now();
    loop {
        match logged().as_deref() {
            Some("CONNECTED") => return Ok(()),
            _ if t.elapsed() > Duration::from_secs(60) => return Err("not connected".into()),
            _ => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

/// The 1:1 chat whose other person has this username (or whose name contains it).
fn dm_with(e: &omnicore::Engine, username: &str) -> Option<String> {
    let want = username.to_lowercase();
    for _ in 0..30 {
        // A chat deleted here by an earlier run stays archived: it is looked for there too.
        let mut rooms: Vec<Value> = Vec::new();
        for archived in [false, true] {
            rooms.extend(j(&e.list_rooms("instagram".into(), 300, archived).unwrap_or_default()).as_array().cloned().unwrap_or_default());
        }
        for room in &rooms {
            if room["is_dm"] != true {
                continue;
            }
            let id = room["id"].as_str().unwrap_or("").to_string();
            let info = j(&e.room_info(id.clone()).unwrap_or_default());
            let other = info["other"]["identifiers"].to_string().to_lowercase();
            if other.contains(&format!("instagram:{want}\"")) || room["name"].as_str().unwrap_or("").to_lowercase().contains(&want) {
                if room["archived"] == true {
                    let _ = e.set_archived(id.clone(), false);
                }
                return Some(id);
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    None
}

fn body(m: &Value) -> &str {
    m.pointer("/content/body").and_then(Value::as_str).unwrap_or("")
}

fn wait_text(e: &omnicore::Engine, room: &str, text: &str, wait: Duration) -> Option<Duration> {
    let t = Instant::now();
    while t.elapsed() < wait {
        if j(&e.timeline(room.into(), 0, 20).unwrap_or_default()).as_array().into_iter().flatten().any(|m| body(m) == text) {
            return Some(t.elapsed());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

fn now_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The engine's Instagram warnings and socket states, on stderr (no message contents are logged).
struct Stderr;
impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record) {
        let t = r.args().to_string();
        if t.starts_with("instagram") && (r.level() <= log::Level::Warn || t.contains("socket")) {
            eprintln!("[{}] {}", r.level(), t.chars().take(220).collect::<String>());
        }
    }
    fn flush(&self) {}
}

fn main() {
    let _ = log::set_logger(&Stderr).map(|()| log::set_max_level(log::LevelFilter::Info));
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 8 {
        eprintln!("usage: ig_manage_check <dir A> <cookies A> <username of B> <dir B> <cookies B> <username of A> <steps,…> [photo1 photo2]");
        std::process::exit(2);
    }
    let steps: Vec<&str> = a[7].split(',').collect();
    let (ha, hb) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let open = |dir: &str, h: Arc<Heard>| {
        std::fs::create_dir_all(dir).ok();
        let e = omnicore::Engine::open(dir.into(), h).expect("open");
        let _ = e.start();
        e
    };
    let (ea, eb) = (open(&a[1], ha.clone()), open(&a[4], hb.clone()));
    let t = Instant::now();
    let (ca, cb) = (connect(&ea, &a[2]), connect(&eb, &a[5]));
    if !step("connect", ca.is_ok() && cb.is_ok(), t, &format!("{ca:?} {cb:?}")) {
        return;
    }
    let t = Instant::now();
    // The 1:1 chat of A and B, for the steps that need it.
    let need_chat = steps.iter().any(|s| ["latency", "typing", "group", "block", "delete"].contains(s));
    let (mut ra, rb) = if need_chat { (dm_with(&ea, &a[3]), dm_with(&eb, &a[6])) } else { (Some(String::new()), Some(String::new())) };
    if ra.is_none()
        && let Some(rb) = &rb
    {
        // A deleted the chat (it is hidden until a new message): B writes, and it comes back,
        // as a message request when A does not follow B (A accepts it).
        let _ = eb.send_text(rb.clone(), format!("Test Mosaik hello {}", now_s() % 100_000), String::new());
        std::thread::sleep(Duration::from_secs(6));
        for r in j(&ea.instagram_requests(String::new()).unwrap_or_default()).as_array().into_iter().flatten() {
            if r.to_string().to_lowercase().contains(&a[3].to_lowercase()) {
                let tid = r["thread_id"].as_str().or(r["id"].as_str()).unwrap_or("").to_string();
                let ok = ea.instagram_answer_request(String::new(), tid, true);
                step("A accepts B's request", ok.is_ok(), t, &format!("{ok:?}"));
            }
        }
        ra = dm_with(&ea, &a[3]);
    }
    if !step("find the chat", ra.is_some() && rb.is_some(), t, &format!("A {} B {}", ra.is_some(), rb.is_some())) {
        return;
    }
    let (ra, rb) = (ra.unwrap(), rb.unwrap());
    // Let the first inbox reads and the sockets settle.
    std::thread::sleep(Duration::from_secs(8));

    if steps.contains(&"latency") {
        let mut times = Vec::new();
        for i in 0..3 {
            let text = format!("Test Mosaik latency {} #{}", now_s() % 100_000, i);
            let t = Instant::now();
            let sent = ea.send_text(ra.clone(), text.clone(), String::new());
            let got = sent.is_ok().then(|| wait_text(&eb, &rb, &text, Duration::from_secs(30))).flatten();
            let ms = got.map(|_| t.elapsed().as_millis() as u64);
            step("A→B text", ms.is_some(), t, &format!("{} ms", ms.map(|m| m.to_string()).unwrap_or("-".into())));
            if let Some(m) = ms {
                times.push(m);
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        times.sort();
        println!("{}", json!({ "step": "latency", "polling_only": std::env::var_os("MOSAIK_IG_NO_LIVE").is_some(), "ms": times }));
    }

    if steps.contains(&"typing") {
        let _ = eb.set_viewing(rb.clone());
        hb.0.lock().unwrap().clear();
        let t = Instant::now();
        let r = ea.set_typing(ra.clone(), true);
        let mut seen = false;
        while t.elapsed() < Duration::from_secs(15) && !seen {
            seen = hb.0.lock().unwrap().iter().any(|r| *r == rb);
            std::thread::sleep(Duration::from_millis(100));
        }
        step("A types, B sees it", r.is_ok() && seen, t, "");
        let _ = ea.set_typing(ra.clone(), false);
        let _ = eb.set_viewing(String::new());
    }

    if steps.contains(&"group") {
        let name = format!("Test Mosaik group {}", now_s() % 100_000);
        // Instagram makes groups of three or more: with B alone, nothing is sent, and the 1:1
        // chat's people and name stay as they are.
        let t = Instant::now();
        let g = ea.create_group_as("instagram".into(), String::new(), name.clone(), json!([ra.clone()]).to_string());
        step("a group with B alone is refused", g.is_err(), t, &g.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
        let r = ea.set_room_name(ra.clone(), name.clone());
        step("the 1:1 chat can't be renamed", r.is_err(), t, &r.err().map(|e| e.to_string()).unwrap_or_default());
        let r = ea.set_membership(ra.clone(), ra.clone(), "invite".into());
        step("the 1:1 chat takes no members", r.is_err(), t, &r.err().map(|e| e.to_string()).unwrap_or_default());
    }
    // The whole group flow needs a third test account (IG_THIRD: its username, a chat with it).
    if steps.contains(&"group") && let Ok(third) = std::env::var("IG_THIRD") {
        let name = format!("Test Mosaik group {}", now_s() % 100_000);
        let t = Instant::now();
        let g = ea.create_group_as("instagram".into(), String::new(), name.clone(), json!([ra.clone(), third]).to_string());
        step("A creates a group with B", g.is_ok(), t, &g.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
        if let Ok(g) = g {
            let t = Instant::now();
            let mut named = false;
            while t.elapsed() < Duration::from_secs(20) && !named {
                named = j(&ea.room_info(g.clone()).unwrap_or_default())["name"] == name.as_str();
                std::thread::sleep(Duration::from_millis(500));
            }
            let info = j(&ea.room_info(g.clone()).unwrap_or_default());
            step("the group has its name", named, t, &format!("name {} · {} members", info["name"], info["members"].as_array().map(|m| m.len()).unwrap_or(0)));
            let text = format!("{name}: hello");
            let _ = ea.send_text(g.clone(), text.clone(), String::new());
            // B's side: the group, found by its name.
            let t = Instant::now();
            let mut gb = None;
            while t.elapsed() < Duration::from_secs(60) && gb.is_none() {
                gb = j(&eb.list_rooms("instagram".into(), 300, false).unwrap_or_default())
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|r| r["name"].as_str().is_some_and(|n| n.starts_with(&name)))
                    .and_then(|r| r["id"].as_str().map(String::from));
                if gb.is_none() {
                    // A first group message from someone B doesn't follow may be a request.
                    for r in j(&eb.instagram_requests(String::new()).unwrap_or_default()).as_array().into_iter().flatten() {
                        if r.to_string().contains(&name) {
                            let tid = r["thread_id"].as_str().or(r["id"].as_str()).unwrap_or("").to_string();
                            let _ = eb.instagram_answer_request(String::new(), tid, true);
                        }
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
            let groups = j(&eb.list_rooms("instagram".into(), 300, false).unwrap_or_default()).as_array().map(|a| a.iter().filter(|r| r["is_dm"] == false).count()).unwrap_or(0);
            let requests = j(&eb.instagram_requests(String::new()).unwrap_or_default()).as_array().map(|a| a.len()).unwrap_or(0);
            step("B has the group", gb.is_some(), t, &format!("B: {groups} groups, {requests} requests"));
            let renamed = format!("{name} (renamed)");
            let t = Instant::now();
            let r = ea.set_room_name(g.clone(), renamed.clone());
            step("A renames it", r.is_ok(), t, &r.err().map(|e| e.to_string()).unwrap_or_default());
            if let Some(gb) = &gb {
                let t = Instant::now();
                let mut seen = false;
                while t.elapsed() < Duration::from_secs(60) && !seen {
                    seen = j(&eb.room_info(gb.clone()).unwrap_or_default())["name"] == renamed.as_str();
                    std::thread::sleep(Duration::from_millis(500));
                }
                step("B sees the new name", seen, t, "");
            }
            // B's member ID, as A's group lists it.
            let info = j(&ea.room_info(g.clone()).unwrap_or_default());
            let b_member = info["members"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|m| m["me"] != true && m["identifiers"].to_string().to_lowercase().contains(&a[3].to_lowercase()))
                .and_then(|m| m["user_id"].as_str().map(String::from));
            let t = Instant::now();
            let r = match &b_member {
                Some(u) => ea.set_membership(g.clone(), u.clone(), "leave".into()).map_err(|e| e.to_string()),
                None => Err("B is not among the members".into()),
            };
            step("A takes B out", r.is_ok(), t, &r.err().unwrap_or_default());
            std::thread::sleep(Duration::from_secs(3));
            let t = Instant::now();
            let r = ea.set_membership(g.clone(), ra.clone(), "invite".into());
            step("A adds B back", r.is_ok(), t, &r.err().map(|e| e.to_string()).unwrap_or_default());
            std::thread::sleep(Duration::from_secs(3));
            // B leaves (from B's side), then A deletes the group (leaving it first).
            if let Some(gb) = &gb {
                let t = Instant::now();
                let r = eb.set_membership(gb.clone(), String::new(), "leave".into());
                step("B leaves", r.is_ok(), t, &r.err().map(|e| e.to_string()).unwrap_or_default());
                let _ = eb.delete_chat(gb.clone(), false);
            }
            let t = Instant::now();
            let r = ea.delete_chat(g.clone(), false);
            std::thread::sleep(Duration::from_secs(5));
            step("A deletes the group", r.is_ok(), t, &r.err().map(|e| e.to_string()).unwrap_or_default());
        }
    }

    if steps.contains(&"block") {
        let t = Instant::now();
        let r = ea.set_blocked(ra.clone(), true);
        step("A blocks B", r.is_ok(), t, &r.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
        let blocked = j(&ea.room_info(ra.clone()).unwrap_or_default())["blocked"] == true;
        step("the chat says blocked", blocked, t, "");
        std::thread::sleep(Duration::from_secs(3));
        let t = Instant::now();
        let r = ea.set_blocked(ra.clone(), false);
        step("A unblocks B", r.is_ok(), t, &r.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
        let text = format!("Test Mosaik after unblock {}", now_s() % 100_000);
        let t = Instant::now();
        let _ = ea.send_text(ra.clone(), text.clone(), String::new());
        step("B gets a text after the unblock", wait_text(&eb, &rb, &text, Duration::from_secs(40)).is_some(), t, "");
    }

    // A deletes the 1:1 chat (gone from A's inbox on instagram.com too, which the lab checks
    // there meanwhile), then B writes and the chat comes back.
    if steps.contains(&"delete") {
        let t = Instant::now();
        let r = ea.delete_chat(ra.clone(), false);
        step("A deletes the chat", r.is_ok(), t, &r.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
        std::thread::sleep(Duration::from_secs(45));
        let text = format!("Test Mosaik after delete {}", now_s() % 100_000);
        let t = Instant::now();
        let _ = eb.send_text(rb.clone(), text.clone(), String::new());
        step("B writes, A has it again", wait_text(&ea, &ra, &text, Duration::from_secs(60)).is_some(), t, "");
        let _ = ea.set_archived(ra.clone(), false);
    }

    if steps.contains(&"likers") {
        let t = Instant::now();
        let feed = j(&ea.instagram_reels_feed(String::new(), String::new()).unwrap_or_default());
        let mut done = false;
        for p in feed["posts"].as_array().into_iter().flatten().filter(|p| p["comments"].as_i64().unwrap_or(0) > 0).take(5) {
            let cs = j(&ea.instagram_comments(String::new(), p["id"].as_str().unwrap_or("").into(), String::new()).unwrap_or_default());
            if let Some(c) = cs["comments"].as_array().into_iter().flatten().find(|c| c["likes"].as_i64().unwrap_or(0) > 0) {
                let r = ea.instagram_comment_likers(String::new(), c["id"].as_str().unwrap_or("").into(), String::new());
                let v = j(r.as_deref().unwrap_or("{}"));
                let n = v["people"].as_array().map(|a| a.len()).unwrap_or(0);
                step("comment likers", r.is_ok() && n > 0, t, &format!("{n} people of {} likes, more: {}", c["likes"], v["next"] != ""));
                if let Some(next) = v["next"].as_str().filter(|n| !n.is_empty()) {
                    let r2 = ea.instagram_comment_likers(String::new(), c["id"].as_str().unwrap_or("").into(), next.into());
                    let n2 = j(r2.as_deref().unwrap_or("{}"))["people"].as_array().map(|a| a.len()).unwrap_or(0);
                    step("comment likers page 2", r2.is_ok(), t, &format!("{n2} people"));
                }
                done = true;
                break;
            }
        }
        if !done {
            step("comment likers", false, t, "no liked comment found in the feed");
        }
    }

    if steps.contains(&"carousel") && a.len() >= 10 {
        let t = Instant::now();
        let r = ea.instagram_post_carousel(String::new(), json!([a[8], a[9]]).to_string(), "Test Mosaik carousel".into());
        step("A posts a carousel", r.is_ok(), t, &r.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
        if let Ok(id) = r {
            std::thread::sleep(Duration::from_secs(3));
            let m = j(&ea.instagram_media(String::new(), id.clone()).unwrap_or_default());
            step("it is a carousel", m.to_string().contains("carousel"), t, &format!("kind {}", m["kind"]));
            let t = Instant::now();
            let d = ea.instagram_delete_post(String::new(), id);
            step("A deletes it", d.is_ok(), t, &d.err().map(|e| e.to_string()).unwrap_or_default());
        }
    }
    // ---- Following (between A and B only) ----
    let id_of = |e: &omnicore::Engine, name: &str| j(&e.instagram_profile(String::new(), name.into()).unwrap_or_default())["id"].as_str().unwrap_or("").to_string();
    let (id_a, id_b) = if steps.iter().any(|s| ["follow", "request", "remove", "audience"].contains(s)) { (id_of(&eb, &a[6]), id_of(&ea, &a[3])) } else { Default::default() };
    let rel = |e: &omnicore::Engine, name: &str| {
        let p = j(&e.instagram_profile(String::new(), name.into()).unwrap_or_default());
        format!("following {} · follows back {}", p["followed_by_viewer"], p["follows_viewer"])
    };
    if steps.contains(&"follow") {
        // A follows B (public), checks it, then unfollows.
        let t = Instant::now();
        let r = ea.instagram_follow(String::new(), id_b.clone(), true);
        step("A follows B", r.as_ref().is_ok_and(|s| j(s)["following"] == true), t, &format!("{:?} · B's profile: {}", r, rel(&ea, &a[3])));
        let st = j(&ea.instagram_friendships(String::new(), json!([id_b]).to_string()).unwrap_or_default());
        step("the list state says following", st[&id_b]["following"] == true, t, &st.to_string());
        std::thread::sleep(Duration::from_secs(3));
        let t = Instant::now();
        let r = ea.instagram_follow(String::new(), id_b.clone(), false);
        step("A unfollows B", r.as_ref().is_ok_and(|s| j(s)["following"] == false), t, &format!("{:?} · B's profile: {}", r, rel(&ea, &a[3])));
    }
    if steps.contains(&"request") {
        // A is private: B's follow is a request. B withdraws it, asks again, A accepts it.
        let t = Instant::now();
        let r = eb.instagram_follow(String::new(), id_a.clone(), true);
        let st = j(r.as_deref().unwrap_or("{}"));
        step("B follows A: a request", st["requested"] == true || st["following"] == true, t, &format!("{r:?}"));
        if st["requested"] == true {
            let reqs = j(&ea.instagram_follow_requests(String::new()).unwrap_or_default());
            step("A has B's request", reqs.as_array().into_iter().flatten().any(|u| u["id"] == id_b.as_str()), t, "");
            std::thread::sleep(Duration::from_secs(2));
            let t = Instant::now();
            let r = eb.instagram_follow(String::new(), id_a.clone(), false);
            step("B withdraws the request", r.as_ref().is_ok_and(|s| j(s)["requested"] == false), t, &format!("{r:?}"));
            std::thread::sleep(Duration::from_secs(2));
            let r = eb.instagram_follow(String::new(), id_a.clone(), true);
            step("B asks again", r.as_ref().is_ok_and(|s| j(s)["requested"] == true), t, &format!("{r:?}"));
        }
        std::thread::sleep(Duration::from_secs(2));
        let t = Instant::now();
        let r = ea.instagram_answer_follow(String::new(), id_b.clone(), true);
        step("A accepts B", r.is_ok() || st["following"] == true, t, &format!("{r:?} · A's profile seen by B: {}", rel(&eb, &a[6])));
    }
    if steps.contains(&"remove") {
        // A takes B out of its followers; B follows again and A accepts (A is private).
        let t = Instant::now();
        let r = ea.instagram_remove_follower(String::new(), id_b.clone());
        step("A removes B from its followers", r.is_ok(), t, &format!("{r:?} · A's profile seen by B: {}", rel(&eb, &a[6])));
        std::thread::sleep(Duration::from_secs(3));
        let r = eb.instagram_follow(String::new(), id_a.clone(), true);
        std::thread::sleep(Duration::from_secs(2));
        let r2 = ea.instagram_answer_follow(String::new(), id_b.clone(), true);
        step("B follows A again", r.is_ok() && (r2.is_ok() || r.as_deref().is_ok_and(|s| j(s)["following"] == true)), t, &format!("{r:?} {r2:?} · {}", rel(&eb, &a[6])));
    }
    if steps.contains(&"audience") {
        // How long A's own counts and lists take: the old way (25 a page, one list after the
        // other, the app's pauses) and the new one (200 a page, both lists at once). Only
        // counts and times are printed.
        let t = Instant::now();
        let p = j(&ea.instagram_profile(String::new(), a[6].clone()).unwrap_or_default());
        step("A's counts (profile)", p["followers"].as_i64().is_some(), t, &format!("{} followers, {} following", p["followers"], p["following"]));
        let walk = |kind: &str, count: u32, pause: (u64, u64)| -> (usize, usize, u128, u128) {
            let (mut next, mut n, mut pages, mut asking, mut paused) = (String::new(), 0usize, 0usize, 0u128, 0u128);
            loop {
                let t = Instant::now();
                let v = j(&ea.instagram_follows(String::new(), id_a.clone(), kind.into(), next.clone(), String::new(), count).unwrap_or_default());
                asking += t.elapsed().as_millis();
                pages += 1;
                n += v["users"].as_array().map(|u| u.len()).unwrap_or(0);
                let more = v["next"].as_str().unwrap_or("").to_string();
                if more.is_empty() || more == next || n >= 4000 {
                    return (n, pages, asking, paused);
                }
                next = more;
                let ms = pause.0 + now_s() % (pause.1 - pause.0 + 1).max(1);
                std::thread::sleep(Duration::from_millis(ms));
                paused += ms as u128;
            }
        };
        if !steps.contains(&"audience_new_only") {
            // Audience.kt before: pages of 25, 1.8-3.6 s between pages, 3-5 s between the lists.
            let t = Instant::now();
            let f = walk("followers", 25, (1800, 3600));
            std::thread::sleep(Duration::from_secs(4));
            let g = walk("following", 25, (1800, 3600));
            step("old: both lists", f.0 > 0 && g.0 > 0, t, &format!("followers {} in {} pages ({} ms asking) · following {} in {} pages ({} ms asking)", f.0, f.1, f.2, g.0, g.1, g.2));
            std::thread::sleep(Duration::from_secs(5));
        }
        let t = Instant::now();
        let (f, g) = std::thread::scope(|sc| {
            let f = sc.spawn(|| walk("followers", 200, (400, 900)));
            let g = walk("following", 200, (400, 900));
            (f.join().unwrap(), g)
        });
        step("new: both lists", f.0 > 0 && g.0 > 0, t, &format!("followers {} in {} pages ({} ms asking) · following {} in {} pages ({} ms asking)", f.0, f.1, f.2, g.0, g.1, g.2));
        // The follow states of a page of 50, as a list shows them.
        let v = j(&ea.instagram_follows(String::new(), id_a.clone(), "followers".into(), String::new(), String::new(), 50).unwrap_or_default());
        let ids: Vec<String> = v["users"].as_array().into_iter().flatten().filter_map(|u| u["id"].as_str().map(String::from)).collect();
        let t = Instant::now();
        let st = j(&ea.instagram_friendships(String::new(), json!(ids).to_string()).unwrap_or_default());
        step("follow states of a page", st.as_object().is_some_and(|m| !m.is_empty()), t, &format!("{} of {} people", st.as_object().map(|m| m.len()).unwrap_or(0), ids.len()));
    }

    if let Some(id) = steps.iter().find_map(|s| s.strip_prefix("delete_post=")) {
        let t = Instant::now();
        let d = ea.instagram_delete_post(String::new(), id.to_string());
        step("A deletes a post", d.is_ok(), t, &d.err().map(|e| e.to_string()).unwrap_or_default());
    }
}
