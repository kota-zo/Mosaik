//! Lab check of the engine's Telegram between two accounts on Telegram's TEST data centres
//! (test numbers 99966XYYYY, login code X five times; nothing here touches the real network).
//! The API ID and hash come from TELEGRAM_API_ID / TELEGRAM_API_HASH in the environment.
//!
//!   tg_testdc setup <dirA> <phoneA> <userA> <dirB> <phoneB> <userB>
//!     creates (or signs in) both accounts on the test DC their number names, gives them these usernames, makes a
//!     forum supergroup of A with B in it and one topic, and writes each engine's session.
//!   tg_testdc run <dirA> <userA> <dirB> <userB>
//!     runs the engine on both and checks formatting, reactions, typing, cards, polls, forum
//!     topics, group management, timers, view once, blocking and deleting a chat.
//! On 1 Dec. 2026 the test DCs (1 and 2) answered PHONE_CODE_INVALID to both the 5- and the
//! 6-digit codes for fresh numbers, so `setup` stopped at sign-in and `run` was never reached.
//! Prints what passed and what failed; never message contents of anyone but these two.

use std::net::{Ipv4Addr, SocketAddrV4, SocketAddrV6};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use grammers_client::tl;
use grammers_client::{Client, SenderPool};
use grammers_session::storages::MemorySession;
use grammers_session::types::{DcOption, UpdatesState};
use grammers_session::{Session, SessionData};
use serde_json::{Value, json};

/// Telegram's test data centres (IPv4, port 443).
const TEST_DCS: [(i32, [u8; 4]); 3] = [(1, [149, 154, 175, 10]), (2, [149, 154, 167, 40]), (3, [149, 154, 175, 117])];

fn api() -> (i32, String) {
    let id = std::env::var("TELEGRAM_API_ID").expect("TELEGRAM_API_ID").parse().expect("api id");
    (id, std::env::var("TELEGRAM_API_HASH").expect("TELEGRAM_API_HASH"))
}

fn test_dc(id: i32, ip: [u8; 4]) -> DcOption {
    let v4 = Ipv4Addr::from(ip);
    DcOption { id, ipv4: SocketAddrV4::new(v4, 443), ipv6: SocketAddrV6::new(v4.to_ipv6_mapped(), 443, 0, 0), auth_key: None }
}

fn test_session(home: i32) -> MemorySession {
    let mut data = SessionData::default();
    data.dc_options.clear();
    for (id, ip) in TEST_DCS {
        data.dc_options.insert(id, test_dc(id, ip));
    }
    data.home_dc = home;
    MemorySession::from(data)
}

struct Account {
    home: i32,
    client: Client,
    session: Arc<MemorySession>,
}

/// Signs a test number in (or up) on its test DC and sets its username.
async fn sign_in(phone: &str, user: &str) -> Account {
    let (api_id, api_hash) = api();
    let home: i32 = phone[5..6].parse().expect("test number 99966XYYYY");
    let session = Arc::new(test_session(home));
    let SenderPool { runner, handle, .. } = SenderPool::new(Arc::clone(&session), api_id);
    let client = Client::new(handle);
    tokio::spawn(runner.run());
    // Never on the real network: Telegram's config says which one this is.
    let tl::enums::Config::Config(config) = client.invoke(&tl::functions::help::GetConfig {}).await.expect("config");
    assert!(config.test_mode, "not connected to the test DCs: stopping");
    println!("{user}: on test DC {}", config.this_dc);
    let dc = &phone[5..6];
    let code = dc.repeat(5);
    let settings = tl::types::CodeSettings {
        allow_flashcall: false, current_number: false, allow_app_hash: false, allow_missed_call: false, allow_firebase: false, unknown_number: false,
        logout_tokens: None, token: None, app_sandbox: None,
    };
    let sent = client
        .invoke(&tl::functions::auth::SendCode { phone_number: phone.into(), api_id, api_hash, settings: settings.into() })
        .await
        .expect("send code");
    let hash = match sent {
        tl::enums::auth::SentCode::Code(c) => { println!("{user}: code type {:?}", c.r#type); c.phone_code_hash }
        other => panic!("unexpected sent code: {other:?}"),
    };
    // The DC's number five times (six on servers that lengthened their codes).
    let mut res = None;
    for code in [code.clone(), dc.repeat(6)] {
        match client
            .invoke(&tl::functions::auth::SignIn { phone_number: phone.into(), phone_code_hash: hash.clone(), phone_code: Some(code), email_verification: None })
            .await
        {
            Ok(r) => {
                res = Some(r);
                break;
            }
            Err(e) => println!("{user}: sign in: {e}"),
        }
    }
    let res = res.expect("sign in");
    if let tl::enums::auth::Authorization::SignUpRequired(_) = res {
        client
            .invoke(&tl::functions::auth::SignUp {
                no_joined_notifications: true, phone_number: phone.into(), phone_code_hash: hash, first_name: format!("Test {user}"), last_name: String::new(),
            })
            .await
            .expect("sign up");
        println!("{user}: signed up");
    } else {
        println!("{user}: signed in");
    }
    match client.invoke(&tl::functions::account::UpdateUsername { username: user.into() }).await {
        Ok(_) => println!("{user}: username set"),
        Err(e) => println!("{user}: username: {e}"),
    }
    Account { home, client, session }
}

/// The engine's session file for this account (its keys to its test DC, no peers yet).
async fn write_session(dir: &str, a: &Account) {
    std::fs::create_dir_all(dir).expect("dir");
    let mut options = vec![];
    for (id, ip) in TEST_DCS {
        options.push(a.session.dc_option(id).ok().flatten().unwrap_or_else(|| test_dc(id, ip)));
    }
    let updates: UpdatesState = a.session.updates_state().await.unwrap_or_default();
    let saved = json!({ "home_dc": a.home, "dc_options": options, "peers": [], "updates": updates });
    let path = std::path::Path::new(dir).join("telegram.session.json");
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).expect("write session");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
}

async fn setup(args: &[String]) {
    let (dir_a, phone_a, user_a, dir_b, phone_b, user_b) = (&args[0], &args[1], &args[2], &args[3], &args[4], &args[5]);
    let a = sign_in(phone_a, user_a).await;
    let b = sign_in(phone_b, user_b).await;
    // A forum of A's with B in it, and one topic.
    let resolved = a.client.resolve_username(user_b).await.expect("resolve B").expect("B found");
    let b_ref = resolved.to_ref().await.expect("B ref").expect("B ref known");
    let made = a
        .client
        .invoke(&tl::functions::channels::CreateChannel {
            broadcast: false, megagroup: true, for_import: false, forum: true, title: "Test Mosaik forum".into(), about: String::new(),
            geo_point: None, address: None, ttl_period: None,
        })
        .await
        .expect("create forum");
    let channel = match &made {
        tl::enums::Updates::Updates(u) => u.chats.iter().find_map(|c| match c {
            tl::enums::Chat::Channel(c) => Some(tl::types::InputChannel { channel_id: c.id, access_hash: c.access_hash.unwrap_or(0) }),
            _ => None,
        }),
        _ => None,
    }
    .expect("forum channel");
    a.client
        .invoke(&tl::functions::channels::InviteToChannel { channel: channel.clone().into(), users: vec![tl::enums::InputUser::from(&b_ref)] })
        .await
        .expect("invite B");
    let peer: tl::enums::InputPeer = tl::types::InputPeerChannel { channel_id: channel.channel_id, access_hash: channel.access_hash }.into();
    a.client
        .invoke(&tl::functions::messages::CreateForumTopic {
            title_missing: false, peer, title: "Test Mosaik topic".into(), icon_color: None, icon_emoji_id: None, random_id: 7, send_as: None,
        })
        .await
        .expect("topic");
    println!("forum made with B and one topic");
    write_session(dir_a, &a).await;
    write_session(dir_b, &b).await;
    println!("sessions written");
}

// ---- The engine on both accounts ----

#[derive(Default)]
struct Seen(Mutex<Vec<Value>>);
impl omnicore::ChangeListener for Seen {
    fn on_change(&self, change_json: String) {
        if let Ok(v) = serde_json::from_str::<Value>(&change_json) {
            self.0.lock().unwrap().push(v);
        }
    }
}

struct Side {
    e: Arc<omnicore::Engine>,
    seen: Arc<Seen>,
}

impl Side {
    fn open(dir: &str) -> Side {
        let seen = Arc::new(Seen::default());
        let e = omnicore::Engine::open(dir.into(), seen.clone()).expect("open");
        let (id, hash) = api();
        e.set_telegram_app(id.to_string(), hash).unwrap();
        e.start().expect("start");
        Side { e, seen }
    }
    fn rooms(&self) -> Vec<Value> {
        serde_json::from_str::<Value>(&self.e.list_rooms("telegram".into(), 500, false).unwrap_or_default())
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }
    fn timeline(&self, room: &str) -> Vec<Value> {
        serde_json::from_str::<Value>(&self.e.timeline(room.into(), 0, 50).unwrap_or_default()).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
    }
    fn info(&self, room: &str) -> Value {
        serde_json::from_str(&self.e.room_info(room.into()).unwrap_or_default()).unwrap_or_default()
    }
    fn login(&self) -> String {
        let n: Value = serde_json::from_str(&self.e.networks().unwrap_or_default()).unwrap_or_default();
        n.as_array()
            .and_then(|a| a.iter().find(|x| x["id"] == "telegram"))
            .and_then(|x| x["logins"].get(0))
            .map(|l| format!("{} {}", l["id"].as_str().unwrap_or(""), l["state"]))
            .unwrap_or_default()
    }
}

fn wait<T>(what: &str, secs: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        if let Some(v) = f() {
            return Some(v);
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    println!("  (timed out: {what})");
    None
}

struct Report(Vec<(String, bool)>);
impl Report {
    fn check(&mut self, name: &str, ok: bool) {
        println!("{} {name}", if ok { "PASS" } else { "FAIL" });
        self.0.push((name.into(), ok));
    }
}

fn find_msg(s: &Side, room: &str, f: impl Fn(&Value) -> bool) -> Option<Value> {
    s.timeline(room).into_iter().find(|m| f(m))
}

fn body(m: &Value) -> &str {
    m["content"]["body"].as_str().unwrap_or("")
}

fn run(args: &[String]) {
    let (dir_a, user_a, dir_b, user_b) = (&args[0], &args[1], &args[2], &args[3]);
    let a = Side::open(dir_a);
    let b = Side::open(dir_b);
    let mut r = Report(vec![]);
    let up = wait("both connected", 60, || (a.login().contains("CONNECTED") && b.login().contains("CONNECTED")).then_some(()));
    r.check("both accounts connect on the test DC", up.is_some());
    if up.is_none() {
        println!("A: {}  B: {}", a.login(), b.login());
        return;
    }
    let b_login = b.login().split(' ').next().unwrap_or("").to_string();
    let a_login = a.login().split(' ').next().unwrap_or("").to_string();

    // Private chat, formatting both ways.
    let a_dm = a.e.start_chat("telegram".into(), format!("@{user_b}")).expect("start chat");
    a.e.send_text(a_dm.clone(), "Test Mosaik *bold* _italic_ ~strike~ `code` ||secret|| 👍🏽 done".into(), String::new()).expect("send");
    let b_dm = wait("B's chat with A", 40, || {
        b.rooms().into_iter().find(|x| x["is_dm"] == true && find_msg(&b, x["id"].as_str().unwrap(), |m| body(m).starts_with("Test Mosaik bold")).is_some()).map(|x| x["id"].as_str().unwrap().to_string())
    });
    let Some(b_dm) = b_dm else {
        r.check("B receives A's message", false);
        return;
    };
    let m = find_msg(&b, &b_dm, |m| body(m).starts_with("Test Mosaik bold")).unwrap();
    let html = m["content"]["formatted_body"].as_str().unwrap_or("");
    println!("  body: {}\n  html: {html}", body(&m));
    r.check("markers sent as entities, received as HTML", body(&m) == "Test Mosaik bold italic strike code secret 👍🏽 done"
        && html.contains("<b>bold</b>") && html.contains("<i>italic</i>") && html.contains("<s>strike</s>") && html.contains("<code>code</code>")
        && html.contains("<span data-mx-spoiler>secret</span>"));

    // A reaction from B, seen by A.
    let ev_b = m["id"].as_str().unwrap().to_string();
    let _ = b.e.react(b_dm.clone(), ev_b, "👍".into());
    let got = wait("A sees B's reaction", 30, || {
        find_msg(&a, &a_dm, |m| body(m).starts_with("Test Mosaik bold")).and_then(|m| m["reactions"].as_array().cloned()).filter(|x| x.iter().any(|x| x["key"] == "👍"))
    });
    println!("  reactions on A: {:?}", got);
    r.check("reaction received", got.is_some());

    // Typing from B, seen by A.
    a.seen.0.lock().unwrap().clear();
    let _ = b.e.set_typing(b_dm.clone(), true);
    let typed = wait("A sees B typing", 20, || a.seen.0.lock().unwrap().iter().any(|c| c["kind"] == "typing" && c["room_id"] == a_dm.as_str()).then_some(()));
    r.check("typing sent and received", typed.is_some());
    let _ = b.e.set_typing(b_dm.clone(), false);

    // Disappearing messages timer, set by A, seen by B.
    let _ = a.e.set_disappearing(a_dm.clone(), 86_400_000);
    let t = wait("B sees the timer", 30, || (b.info(&b_dm)["disappear_ms"].as_i64() == Some(86_400_000)).then_some(()));
    r.check("self-destruct timer set and received", t.is_some());
    let _ = a.e.set_disappearing(a_dm.clone(), 0);

    // View once photo.
    let png = std::env::var("TG_TEST_IMAGE").unwrap_or_default();
    if !png.is_empty() {
        let sent = a.e.send_view_once(a_dm.clone(), png);
        println!("  view once send: {:?}", sent.as_ref().map(|_| "ok"));
        let vo = wait("B gets a view once photo", 40, || find_msg(&b, &b_dm, |m| m["content"]["com.omnichat.view_once"] == "viewed"));
        r.check("view once sent and received", vo.is_some());
        if let Some(vo) = vo {
            let opened = b.e.view_once_open(b_dm.clone(), vo["id"].as_str().unwrap().into());
            r.check("view once opens", opened.is_ok());
        }
    }

    // Group: create, rename, description, invite link, poll, kick and add back.
    let b_uid = format!("telegram:{b_login}");
    let g = a.e.create_group_as("telegram".into(), a_login.clone(), "Test Mosaik group".into(), json!([b_uid]).to_string());
    r.check("group created", g.is_ok());
    if let Ok(g) = g {
        let bg = wait("B sees the group", 40, || b.rooms().into_iter().find(|x| x["name"].as_str().unwrap_or("").starts_with("Test Mosaik group")).map(|x| x["id"].as_str().unwrap().to_string()));
        r.check("B is in the group", bg.is_some());
        r.check("group renamed", a.e.set_room_name(g.clone(), "Test Mosaik group 2".into()).is_ok());
        r.check("group description", a.e.set_room_topic(g.clone(), "Test Mosaik description".into()).is_ok());
        if let Ok(png) = std::env::var("TG_TEST_IMAGE") {
            let p = a.e.set_room_avatar(g.clone(), png);
            println!("  avatar: {:?}", p.as_ref().err().map(|e| e.to_string()));
            r.check("group photo", p.is_ok());
        }
        let link = a.e.invite_link(g.clone());
        r.check("invite link", link.as_ref().is_ok_and(|l| l.contains("t.me/")));
        if let Some(bg) = &bg {
            let renamed = wait("B sees the new name", 30, || (b.info(bg)["name"] == "Test Mosaik group 2").then_some(()));
            r.check("rename received", renamed.is_some());
        }
        let poll = a.e.send_poll(g.clone(), "Test Mosaik poll".into(), json!(["One", "Two"]).to_string(), 1);
        println!("  poll: {:?}", poll.as_ref().map(|_| "ok").map_err(|e| e.to_string()));
        r.check("poll created", poll.is_ok());
        if let (Ok(poll_a), Some(bg)) = (poll, &bg) {
            let pb = wait("B gets the poll", 40, || find_msg(&b, bg, |m| m["content"].get("org.matrix.msc3381.poll.start").is_some()));
            r.check("poll received", pb.is_some());
            if let Some(pb) = pb {
                let v = b.e.vote_poll(bg.clone(), pb["id"].as_str().unwrap().into(), json!(["1"]).to_string());
                println!("  vote: {:?}", v.as_ref().err().map(|e| e.to_string()));
                r.check("vote sent", v.is_ok());
                let tally = wait("A sees the vote", 30, || {
                    let t: Value = serde_json::from_str(&a.e.poll_votes(poll_a.clone()).ok()?).ok()?;
                    (t["counts"]["1"] == 1).then_some(t)
                });
                println!("  tally on A: {tally:?}");
                r.check("poll results received", tally.is_some());
            }
        }
        let kicked = a.e.set_membership(g.clone(), b_uid.clone(), "leave".into());
        println!("  kick: {:?}", kicked.as_ref().err().map(|e| e.to_string()));
        r.check("member removed", kicked.is_ok());
        let back = a.e.set_membership(g.clone(), b_uid.clone(), "invite".into());
        println!("  add: {:?}", back.as_ref().err().map(|e| e.to_string()));
        r.check("member added back", back.is_ok());
    }

    // Forum: the topic as a chat under the group, sending into it, a new topic from B.
    let forum_b = wait("B sees the forum", 40, || b.rooms().into_iter().find(|x| x["community"] == "Test Mosaik forum" && x["name"] == "Test Mosaik topic"));
    r.check("forum topic listed under its group", forum_b.is_some());
    let forum_a = wait("A sees the forum", 40, || a.rooms().into_iter().find(|x| x["community"] == "Test Mosaik forum" && x["name"] == "Test Mosaik topic"));
    if let (Some(ta), Some(tb)) = (forum_a, forum_b) {
        let (ta, tb) = (ta["id"].as_str().unwrap().to_string(), tb["id"].as_str().unwrap().to_string());
        let sent = a.e.send_text(ta.clone(), "Test Mosaik in the topic".into(), String::new());
        println!("  topic send: {:?}", sent.as_ref().err().map(|e| e.to_string()));
        let got = wait("B gets it in the topic", 30, || find_msg(&b, &tb, |m| body(m) == "Test Mosaik in the topic"));
        r.check("message sent into a topic and received there", got.is_some());
        a.seen.0.lock().unwrap().clear();
        let _ = b.e.set_typing(tb.clone(), true);
        let typed = wait("A sees typing in the topic", 20, || a.seen.0.lock().unwrap().iter().any(|c| c["kind"] == "typing" && c["room_id"] == ta.as_str()).then_some(()));
        r.check("typing in a topic", typed.is_some());
        let group_b = b.info(&tb)["community_id"].as_str().unwrap_or("").to_string();
        let made = b.e.create_topic(group_b, "Test Mosaik topic 2".into());
        println!("  new topic: {:?}", made.as_ref().err().map(|e| e.to_string()));
        r.check("topic created", made.is_ok());
        let seen = wait("A sees the new topic", 30, || a.rooms().into_iter().find(|x| x["name"] == "Test Mosaik topic 2"));
        r.check("new topic received", seen.is_some());
    }

    // Blocking, then the chat deleted for both.
    r.check("block", b.e.set_blocked(b_dm.clone(), true).is_ok());
    r.check("blocked shown", b.info(&b_dm)["caps"]["blocked"] == true);
    r.check("unblock", b.e.set_blocked(b_dm.clone(), false).is_ok());
    let _ = a.e.delete_chat(a_dm.clone(), true);
    let gone = wait("B's copy of the chat emptied", 40, || find_msg(&b, &b_dm, |m| body(m).starts_with("Test Mosaik bold")).is_none().then_some(()));
    r.check("chat deleted for both", gone.is_some());

    let _ = user_a;
    let fails = r.0.iter().filter(|x| !x.1).count();
    println!("\n{} checks, {} failed", r.0.len(), fails);
    a.e.stop();
    b.e.stop();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("setup") if args.len() == 7 => tokio::runtime::Runtime::new().unwrap().block_on(setup(&args[1..])),
        Some("run") if args.len() == 5 => run(&args[1..]),
        _ => eprintln!("usage: tg_testdc setup <dirA> <phoneA> <userA> <dirB> <phoneB> <userB> | run <dirA> <userA> <dirB> <userB>"),
    }
}
