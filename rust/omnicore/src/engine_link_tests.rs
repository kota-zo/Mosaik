//! The phone and its computer, two engines in this process joined over the loopback: nothing
//! here reaches a network's servers.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::engine::Engine;
use crate::engine_link_move::Ask;

#[derive(Default)]
struct Heard(Mutex<Vec<Value>>);
impl crate::inbox::ChangeListener for Heard {
    fn on_change(&self, c: String) {
        if let Ok(v) = serde_json::from_str::<Value>(&c) {
            self.0.lock().unwrap().push(v);
        }
    }
}

struct Side {
    e: Arc<Engine>,
    heard: Arc<Heard>,
    dir: std::path::PathBuf,
}

impl Side {
    fn open(name: &str) -> Side {
        let dir = std::env::temp_dir().join(format!("mosaik-link-{name}-{}-{}", std::process::id(), crate::instagram::uuid4()));
        let heard = Arc::new(Heard::default());
        let e = Engine::open(dir.to_string_lossy().into(), heard.clone()).unwrap();
        // The loopback only: no relay answers here.
        e.link_set_relay("ws://127.0.0.1:9".into());
        e.link_set_name(name.into());
        // Copied logins are kept, not connected.
        e.link.dry.store(true, std::sync::atomic::Ordering::Relaxed);
        Side { e, heard, dir }
    }

    fn set(&self, k: &str, v: &str) {
        self.e.inbox.set_setting(k, v);
    }

    fn logins(&self, network: &str) -> Vec<Value> {
        let nets: Value = serde_json::from_str(&self.e.networks().unwrap()).unwrap();
        nets.as_array().unwrap().iter().find(|n| n["id"] == network).and_then(|n| n["logins"].as_array().cloned()).unwrap_or_default()
    }

    /// Where the phone's account is, on the computer: (mode, status, detail).
    fn moved(&self, network: &str) -> Option<(String, String, String)> {
        let l: Vec<Value> = serde_json::from_str(&self.e.link_transfer_state()).unwrap();
        let s = |m: &Value, k: &str| m[k].as_str().unwrap_or("").to_string();
        l.iter().find(|m| m["network"] == network).map(|m| (s(m, "mode"), s(m, "status"), s(m, "detail")))
    }

    fn is(&self, network: &str, mode: &str, status: &str) -> bool {
        self.moved(network).is_some_and(|m| m.0 == mode && m.1 == status)
    }

    fn accounts_moved(&self) {
        self.e.inbox.emit("accounts", "", "", "", None);
    }

    fn heard(&self, state: &str) -> bool {
        self.heard.0.lock().unwrap().iter().any(|v| v["kind"] == "link" && v["data"]["state"] == state)
    }
}

impl Drop for Side {
    fn drop(&mut self) {
        self.e.link.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn until(f: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    false
}

/// A phone and a computer, paired as their users do it.
fn paired() -> (Side, Side) {
    let (phone, pc) = (Side::open("Phone"), Side::open("PC"));
    pair(&phone, &pc);
    (phone, pc)
}

fn pair(phone: &Side, pc: &Side) {
    pair_by(phone, pc, |addr| addr);
}

/// `through`: the address the phone reaches the computer at, from the computer's own.
fn pair_by(phone: &Side, pc: &Side, through: impl Fn(String) -> String) {
    let qr = pc.e.link.local_offer(through);
    phone.e.link_pair_scan(qr).unwrap();
    phone.e.link_pair_confirm(true).unwrap();
    assert!(until(|| pc.heard("transfer_done")), "the first transfer ends");
}

fn native_instagram(s: &Side) {
    s.set("ig.mode", "native");
    s.set("ig.user_id", "111");
    s.set("ig.username", "alice");
    s.set("ig.native.token", "Bearer IGT:2:eyJkc191c2VyX2lkIjoiMTExIiwic2Vzc2lvbmlkIjoiMTExJTNBYSJ9");
    s.set("ig.native.device", "{\"device_id\":\"d\"}");
}

fn slack(s: &Side) {
    s.set("slack.cookies", "xoxd-1");
    s.set("slack.me", "T1-U1");
    s.set("slack.teams", r#"[{"id":"T1","token":"xoxc-1","name":"Team","url":"https://t.slack.com/","user":"U1"}]"#);
}

fn linkedin(s: &Side) {
    s.set("li.cookies", "li_at=1; JSESSIONID=\"ajax:1\"");
    s.set("li.me", "me");
    s.set("li.page", "page-1");
}

/// (The account's state is read when it is made, as at the app's start.)
fn reread(s: &Side) {
    s.e.ig.remake(0);
    s.e.sk.remake(0);
    s.e.li.remake(0);
}

#[test]
fn an_instagram_account_logged_in_as_the_app_can_be_copied() {
    let (phone, _pc) = paired();
    native_instagram(&phone);
    let r = phone.e.link_export_session("instagram".into(), "111".into());
    assert!(r.is_ok(), "{:?}", r.err());
}

#[test]
fn what_is_said_to_go_through_the_phone_is_served_by_it() {
    let (phone, _pc) = paired();
    slack(&phone);
    linkedin(&phone);
    reread(&phone);
    let list: Vec<Value> = serde_json::from_str(&phone.e.link_accounts().unwrap()).unwrap();
    assert_eq!(list.len(), 2, "{list:?}");
    for a in list.iter().filter(|a| a["mode"] == "hosted") {
        let net = a["network"].as_str().unwrap();
        assert!(crate::link::hosted_networks(&phone.e.inbox).contains(&net), "{net} is said hosted, but the phone refuses its chats");
    }
}

#[test]
fn an_account_added_on_the_phone_after_pairing_comes_too() {
    let (phone, pc) = paired();
    assert!(pc.logins("whatsapp").is_empty());
    phone.set("demo", "1");
    phone.e.inbox.emit("accounts", "", "", "whatsapp", None);
    assert!(until(|| !pc.logins("whatsapp").is_empty()), "the new account never came");
}

/// Every login that can be copied comes with the first scan, as it is on the phone.
#[test]
fn the_logins_that_can_be_copied_come_with_the_pairing() {
    let (phone, pc) = (Side::open("Phone"), Side::open("PC"));
    native_instagram(&phone);
    slack(&phone);
    linkedin(&phone);
    reread(&phone);
    pair(&phone, &pc);
    for (net, id) in [("instagram", "111"), ("slack", "T1-U1"), ("linkedin", "me")] {
        assert!(pc.is(net, "clone", "done"), "{net}: {:?}", pc.moved(net));
        assert_eq!(pc.logins(net)[0]["id"], id, "{net}");
        assert_eq!(phone.logins(net).len(), 1, "{net} stays on the phone");
    }
    let got = |k: &str| pc.e.inbox.setting(k).unwrap_or_default();
    assert_eq!(got("ig.native.token"), phone.e.inbox.setting("ig.native.token").unwrap());
    assert_eq!(got("ig.native.device"), phone.e.inbox.setting("ig.native.device").unwrap());
    // Its realtime connection has a name of its own, or each would close the other's.
    assert_eq!(got("ig.native.rt_phone").len(), 36);
    // LinkedIn's page instance is each device's own.
    assert_ne!(got("li.page"), "page-1");
}

const CUT: &str = r#"[{"network":"slack","login_id":"T1-U1","name":"Team","mode":"clone","status":"working"}]"#;

/// Cut short with the phone gone: said to be waiting, not under way.
#[test]
fn a_transfer_cut_short_is_said_to_wait() {
    let (phone, pc) = paired();
    drop(phone);
    pc.e.link.stop();
    assert!(until(|| !pc.e.link.host_online()));
    // The transfer that was ending is over: it would write its own list.
    drop(pc.e.link.moving.lock().unwrap());
    pc.set("link.accounts", CUT);
    assert!(until(|| pc.is("slack", "clone", "pending")), "{:?}", pc.moved("slack"));
}

/// What the connection cut goes on at the next one, without a click.
#[test]
fn a_transfer_cut_short_goes_on_by_itself() {
    let (phone, pc) = paired();
    pc.e.link.stop();
    {
        // No transfer reads the phone's accounts while both sides are set.
        let _one = pc.e.link.moving.lock().unwrap();
        slack(&phone);
        reread(&phone);
        pc.set("link.accounts", CUT);
    }
    // (It may have come back before anything was left to do.)
    pc.e.link.stop();
    phone.e.link_wake();
    assert!(until(|| pc.is("slack", "clone", "done")), "{:?}", pc.moved("slack"));
    assert_eq!(pc.logins("slack").len(), 1);
}

/// Logged out while the accounts are being compared: still logged out on purpose.
#[test]
fn a_logout_during_a_sync_stays_the_users_choice() {
    let (phone, pc) = (Side::open("Phone"), Side::open("PC"));
    linkedin(&phone);
    reread(&phone);
    pair(&phone, &pc);
    // The logout's first half: the choice is noted, the session is still there.
    pc.e.link_forget_copied("linkedin", "me");
    pc.e.link_move(Ask::Auto).unwrap();
    let kept = pc.e.inbox.setting("link.accounts").unwrap();
    assert!(kept.contains(r#""status":"declined""#), "{kept}");
}

/// Logged out here on purpose: it doesn't come back by itself, only when the user asks. The
/// phone's own login, the same one, is left alone.
#[test]
fn an_account_logged_out_here_comes_back_only_when_asked() {
    let (phone, pc) = (Side::open("Phone"), Side::open("PC"));
    linkedin(&phone);
    reread(&phone);
    pair(&phone, &pc);
    assert!(pc.is("linkedin", "clone", "done"));
    pc.e.logout("linkedin".into(), "me".into()).unwrap();
    assert!(pc.is("linkedin", "clone", "declined"), "{:?}", pc.moved("linkedin"));
    pc.e.link_move(Ask::Auto).unwrap();
    assert!(pc.logins("linkedin").is_empty());
    assert_eq!(phone.logins("linkedin").len(), 1);
    pc.e.link_retry("linkedin".into(), "me".into()).unwrap();
    assert!(until(|| pc.is("linkedin", "clone", "done")), "{:?}", pc.moved("linkedin"));
    assert_eq!(pc.logins("linkedin").len(), 1);
}

/// A session its network ended on the computer is not tried again: only another one is.
#[test]
fn a_session_ended_here_is_taken_again_only_once_the_phone_has_another() {
    let (phone, pc) = (Side::open("Phone"), Side::open("PC"));
    linkedin(&phone);
    reread(&phone);
    pair(&phone, &pc);
    let ended = || {
        pc.set("li.cookies", "");
        pc.set("link.heal.linkedin.me", "");
        pc.e.li.remake(0);
    };
    ended();
    assert!(pc.is("linkedin", "clone", "error"), "{:?}", pc.moved("linkedin"));
    // By itself, a transfer never takes back what was here.
    pc.e.link_move(Ask::Auto).unwrap();
    assert!(pc.logins("linkedin").is_empty());
    phone.set("li.cookies", "li_at=2; JSESSIONID=\"ajax:2\"");
    phone.e.li.remake(0);
    pc.e.link_retry("linkedin".into(), "me".into()).unwrap();
    assert!(until(|| pc.is("linkedin", "clone", "done")), "{:?}", pc.moved("linkedin"));
    assert!(pc.e.inbox.setting("li.cookies").unwrap().starts_with("li_at=2"));
    assert_eq!(pc.logins("linkedin").len(), 1, "in the slot it had");
}

/// The computer's own login of a network keeps it from going through the phone.
#[test]
fn a_network_logged_in_here_does_not_go_through_the_phone() {
    let (phone, pc) = (Side::open("Phone"), Side::open("PC"));
    phone.set("demo", "1");
    pc.set("demo", "1");
    pair(&phone, &pc);
    assert!(!pc.e.hosted().contains(&"whatsapp".to_string()), "{:?}", pc.e.hosted());
    assert!(pc.is("whatsapp", "here", "done"), "{:?}", pc.moved("whatsapp"));
}

/// An account more than the plan allows is said, and doesn't keep the others from coming.
#[test]
fn an_account_over_the_plans_limit_is_said() {
    let (phone, pc) = (Side::open("Phone"), Side::open("PC"));
    if pc.e.account_limit() != 1 {
        return;
    }
    native_instagram(&phone);
    linkedin(&phone);
    reread(&phone);
    // Another account is already here.
    pc.set("ig.user_id", "222");
    pc.set("ig.cookies", "sessionid=2");
    pc.e.ig.remake(0);
    pair(&phone, &pc);
    let m = pc.moved("instagram").unwrap();
    assert_eq!(m.1, "error", "{m:?}");
    assert!(m.2.contains("limit"), "{m:?}");
    assert!(pc.is("linkedin", "clone", "done"));
    assert_eq!(pc.logins("instagram")[0]["id"], "222");
}

/// The computer's own accounts: the phone sees their names, and one comes when it is taken.
#[test]
fn an_account_added_on_the_computer_goes_to_the_phone_when_taken() {
    let (phone, pc) = paired();
    slack(&pc);
    linkedin(&pc);
    reread(&pc);
    pc.accounts_moved();
    let offers = || serde_json::from_str::<Vec<Value>>(&phone.e.link_offers()).unwrap();
    assert!(until(|| offers().len() == 2), "{:?}", offers());
    assert!(!phone.e.link_offers().contains("xox") && !phone.e.link_offers().contains("li_at"), "no session in an offer");
    assert!(phone.logins("slack").is_empty(), "nothing comes before the user's yes");
    let d = offers()[0]["device_id"].as_str().unwrap().to_string();
    phone.e.link_take_account(d.clone(), "slack".into(), "T1-U1".into()).unwrap();
    assert_eq!(phone.logins("slack")[0]["id"], "T1-U1");
    assert_eq!(pc.logins("slack").len(), 1, "it stays on the computer");
    assert_eq!(offers().len(), 1);
    // What wasn't offered is not given.
    assert!(phone.e.link_take_account(d.clone(), "instagram".into(), "9".into()).is_err());
    let asked = phone.e.link.call_to(&d, "link_export_session", json!({ "network": "instagram", "login_id": "9" }), Duration::from_secs(5));
    assert!(asked.is_err());
    // Nor anything else of the computer's.
    assert!(phone.e.link.call_to(&d, "networks", json!({}), Duration::from_secs(5)).is_err());
}

/// A network that can stop carrying anything without a word, as when a computer sleeps or a
/// phone leaves the Wi-Fi: what goes through it to `to` stays in the pipe once it is `cut`.
fn network(to: String, cut: Arc<std::sync::atomic::AtomicBool>) -> String {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering::Relaxed;
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let here = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for a in l.incoming().flatten() {
            let Ok(b) = std::net::TcpStream::connect(&to) else { return };
            for (mut from, mut into) in [(a.try_clone().unwrap(), b.try_clone().unwrap()), (b, a)] {
                let cut = cut.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(n @ 1..) = from.read(&mut buf) {
                        while cut.load(Relaxed) {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        if into.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    here
}

/// Back in front after a sleep, a connection that died without a word is found out at once,
/// not a minute and a half later; one that lives is kept.
#[test]
fn a_connection_dead_without_a_word_is_found_out_on_waking() {
    let (phone, pc) = (Side::open("Phone"), Side::open("PC"));
    let cut = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // (Only through that network: the computer doesn't say its other addresses.)
    pc.e.link_set_lan(false);
    pair_by(&phone, &pc, |addr| network(addr, cut.clone()));
    pc.e.link_wake();
    std::thread::sleep(Duration::from_millis(900));
    assert!(pc.e.link.host_online(), "a living connection stays");
    assert!(!pc.heard("offline"));
    cut.store(true, std::sync::atomic::Ordering::Relaxed);
    pc.e.link_wake();
    let t = Instant::now();
    assert!(until(|| pc.heard("offline")), "still said to be online");
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    cut.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// The start of a WebSocket, from the server's side.
fn let_in(mut s: std::net::TcpStream) -> std::net::TcpStream {
    use base64::Engine as _;
    use sha1::Digest;
    use std::io::{BufRead, Write};
    let mut key = String::new();
    for line in std::io::BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty()) {
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("sec-websocket-key")
        {
            key = v.trim().to_string();
        }
    }
    let hash = sha1::Sha1::digest(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
    let accept = base64::engine::general_purpose::STANDARD.encode(hash);
    write!(s, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").unwrap();
    s
}

/// The computer waits for its phone on the relay: when the relay no longer answers, it joins it
/// again instead of waiting there for good.
#[test]
fn a_dead_relay_is_joined_again() {
    let (phone, pc) = paired();
    // (It doesn't come back by the local network.)
    phone.e.link_set_lan(false);
    let joined = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    pc.e.link_set_relay(format!("ws://{}", l.local_addr().unwrap()));
    let n = joined.clone();
    std::thread::spawn(move || {
        let mut open = vec![];
        for s in l.incoming().flatten() {
            // Lets the computer in, then never says anything more.
            open.push(let_in(s));
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    let d = pc.e.link.devices().remove(0);
    pc.e.link.stop();
    pc.e.link.spawn_relay_wait(d);
    pc.e.link_wake();
    assert!(until(|| joined.load(std::sync::atomic::Ordering::Relaxed) >= 2), "joined {} time(s)", joined.load(std::sync::atomic::Ordering::Relaxed));
}

const ANA: &str = "15550100000@s.whatsapp.net";
const BOB: &str = "15550100001@s.whatsapp.net";

fn whatsapp(s: &Side, slot: u32, me: &str) {
    if slot > 0 {
        s.e.wa.free();
    }
    s.set(&crate::accounts::slot_key("wa", slot, "me"), me);
}

/// A chat with `n` messages m1, m2…, as the account's own login files them.
fn chat(s: &Side, me: &str, peer: &str, n: usize) -> String {
    let (room, _) = s.e.inbox.room_for("whatsapp", me, peer, true, "Peer");
    for i in 1..=n {
        said(s, &room, peer, i);
    }
    room
}

fn said(s: &Side, room: &str, peer: &str, i: usize) -> Option<String> {
    let id = format!("m{i}");
    s.e.inbox.add_message(
        "whatsapp",
        crate::inbox::NewMessage { room, remote_id: &id, remote_sender: peer, mine: false, ts: 1_700_000_000_000 + i as i64, content: json!({ "msgtype": "m.text", "body": id }), status: "", live: false },
    )
}

/// The phone with two WhatsApp accounts, and the computer they go through it for: its copy of
/// each account's chat.
fn two_whatsapps() -> (Side, Side, String, String) {
    let (phone, pc) = (Side::open("Phone"), Side::open("PC"));
    whatsapp(&phone, 0, ANA);
    whatsapp(&phone, 1, BOB);
    let a = chat(&phone, ANA, "15550100009@s.whatsapp.net", 3);
    phone.e.inbox.db().execute("INSERT INTO rs_media (uri, room_id, source) VALUES ('m2', ?1, '{\"mime\":\"image/jpeg\"}')", [&a]).unwrap();
    let b = chat(&phone, BOB, "15550100009@s.whatsapp.net", 2);
    pair(&phone, &pc);
    assert!(until(|| pc.e.inbox.count_events(&a, 0) == 3 && pc.e.inbox.count_events(&b, 0) == 2), "the chats are copied");
    (phone, pc, a, b)
}

/// The code of the computer's own link is shown on the phone, until that link ends.
#[test]
fn the_code_of_an_independent_computer_shows_on_the_phone() {
    let (phone, pc, _, _) = two_whatsapps();
    assert_eq!(phone.e.link_code(), "");
    let step: Value = serde_json::from_str(&pc.e.link_go_independent("whatsapp".into(), ANA.into()).unwrap()).unwrap();
    let shown: Value = serde_json::from_str(&phone.e.link_code()).unwrap();
    assert_eq!((shown["code"].as_str(), shown["login_id"].as_str(), shown["device"].as_str()), (Some("ABCD1234"), Some(ANA), Some("PC")));
    assert!(phone.heard("code"));
    // Nothing changes until the user has confirmed it in WhatsApp.
    assert!(pc.is("whatsapp", "hosted", "done"));
    pc.e.cancel_login(step["session_id"].as_str().unwrap().into());
    assert!(until(|| phone.e.link_code().is_empty()), "{}", phone.e.link_code());
    assert_eq!(pc.logins("whatsapp").iter().filter(|l| l["via_phone"] == true).count(), 2);
}

/// Signal takes its code by the camera only: the phone is told to open Signal, not the code.
#[test]
fn signals_code_stays_on_the_computers_screen() {
    let (phone, pc) = paired();
    // (No look at the phone's accounts meanwhile: it has none.)
    let _one = pc.e.link.moving.lock().unwrap();
    pc.set("link.hosted", "signal");
    pc.set("link.hosted_accounts", r#"[{"network":"signal","login_id":"aci","name":"Me","mode":"hosted"}]"#);
    pc.e.link_go_independent("signal".into(), "aci".into()).unwrap();
    let shown: Value = serde_json::from_str(&phone.e.link_code()).unwrap();
    assert_eq!((shown["network"].as_str(), shown["code"].as_str()), (Some("signal"), Some("")));
}

/// What stays on the phone does: SMS and RCS (its SIM), Snapchat (its single key).
#[test]
fn only_what_links_devices_can_leave_the_phone() {
    let (_phone, pc, _, _) = two_whatsapps();
    for net in ["sms", "rcs", "snapchat"] {
        assert!(pc.e.link_go_independent(net.into(), "x".into()).is_err(), "{net}");
    }
    assert!(pc.e.link_go_independent("whatsapp".into(), "15550100007@s.whatsapp.net".into()).is_err(), "not an account of the phone's");
}

/// Independent for one account: that one alone leaves the phone, the chats copied stay, and
/// what comes by both ways is there once.
#[test]
fn one_account_becomes_independent_without_losing_or_doubling_anything() {
    let (phone, pc, a, b) = two_whatsapps();
    pc.e.link_go_independent("whatsapp".into(), ANA.into()).unwrap();
    // Confirmed in WhatsApp: the computer has a device of its own.
    whatsapp(&pc, 0, ANA);
    assert_eq!(pc.e.finish_login("whatsapp", 0).unwrap(), ANA);
    assert!(until(|| phone.e.link_code().is_empty()));
    assert!(pc.e.hosted().contains(&"whatsapp".to_string()), "the other account still goes through the phone");
    let logins = pc.logins("whatsapp");
    let through = |id: &str| logins.iter().filter(|l| l["id"] == id).map(|l| l["via_phone"] == true).collect::<Vec<_>>();
    assert_eq!((through(ANA), through(BOB)), (vec![false], vec![true]), "{logins:?}");

    // Its own login files the chat where the copy is, and the messages it is sent again are known.
    let peer = "15550100009@s.whatsapp.net";
    assert_eq!(pc.e.inbox.room_for("whatsapp", ANA, peer, true, "Peer"), (a.clone(), false));
    for i in 1..=3 {
        assert_eq!(said(&pc, &a, peer, i), None, "m{i} is there already");
    }
    // A new message, by its own login and said by the phone too.
    assert!(said(&pc, &a, peer, 4).is_some());
    let ev = said(&phone, &a, peer, 4).unwrap();
    phone.e.inbox.emit("message", &a, &ev, "whatsapp", None);
    // The other account's still comes by the phone.
    let ev = said(&phone, &b, peer, 3).unwrap();
    phone.e.inbox.emit("message", &b, &ev, "whatsapp", None);
    assert!(until(|| pc.e.inbox.count_events(&b, 0) == 3));
    assert_eq!(pc.e.inbox.count_events(&a, 0), 4);

    // Its pictures too: where they are came with the copy, no phone needed.
    assert_eq!(pc.e.inbox.media_source("m2").map(|m| m.0), Some(a.clone()));

    // Its calls run here, the other's on the phone.
    assert!(pc.e.link_route("room_info", &json!({ "room_id": a })).is_none());
    assert!(pc.e.link_route("room_info", &json!({ "room_id": b })).is_some());

    // The phone's list read again changes nothing of it.
    pc.e.link_move(Ask::User).unwrap();
    assert_eq!((pc.e.inbox.count_events(&a, 0), pc.e.inbox.count_events(&b, 0)), (4, 3));
    let l: Vec<Value> = serde_json::from_str(&pc.e.link_transfer_state()).unwrap();
    let mode = |id: &str| l.iter().find(|m| m["login_id"] == id).unwrap()["mode"].clone();
    assert_eq!((mode(ANA), mode(BOB)), (json!("here"), json!("hosted")));
}

/// A call under way when the connection ends fails at once: it held the transfer, and what
/// waited for it, for a minute.
#[test]
fn a_call_under_way_ends_with_its_connection() {
    let (_phone, pc) = paired();
    let e = pc.e.clone();
    let call = std::thread::spawn(move || {
        let t = Instant::now();
        // (Calls until one is caught waiting.)
        while e.link.call("link_accounts", json!({}), Duration::from_secs(60)).is_ok() {}
        t.elapsed()
    });
    std::thread::sleep(Duration::from_millis(200));
    pc.e.link.stop();
    assert!(call.join().unwrap() < Duration::from_secs(10));
}

/// Another account than the one asked for was linked: the one asked for stays on the phone.
#[test]
fn linking_another_account_takes_nothing_off_the_phone() {
    let (_phone, pc, a, _) = two_whatsapps();
    pc.e.link_go_independent("whatsapp".into(), ANA.into()).unwrap();
    whatsapp(&pc, 0, "15550100007@s.whatsapp.net");
    pc.e.finish_login("whatsapp", 0).unwrap();
    assert_eq!(pc.logins("whatsapp").iter().filter(|l| l["via_phone"] == true).count(), 2);
    assert!(pc.e.link_route("room_info", &json!({ "room_id": a })).is_some());
}

/// Chats copied by an older version have no IDs of the network: they get them before the
/// computer's own login brings the same messages.
#[test]
fn chats_copied_by_an_older_version_are_not_doubled() {
    let (_phone, pc, a, _) = two_whatsapps();
    pc.e.inbox.db().execute("DELETE FROM rs_message", []).unwrap();
    pc.e.link_go_independent("whatsapp".into(), ANA.into()).unwrap();
    whatsapp(&pc, 0, ANA);
    pc.e.finish_login("whatsapp", 0).unwrap();
    for i in 1..=3 {
        assert_eq!(said(&pc, &a, "15550100009@s.whatsapp.net", i), None);
    }
    assert_eq!(pc.e.inbox.count_events(&a, 0), 3);
}

/// The phone removed: what this computer has by its own login stays.
#[test]
fn an_independent_account_outlives_the_phone() {
    let (_phone, pc, a, b) = two_whatsapps();
    whatsapp(&pc, 0, ANA);
    pc.e.finish_login("whatsapp", 0).unwrap();
    let d = pc.e.link.devices().remove(0).id;
    pc.e.link_unpair(d).unwrap();
    assert!(until(|| pc.e.inbox.count_events(&b, 0) == 0), "the phone's chats go");
    assert_eq!(pc.e.inbox.count_events(&a, 0), 3);
    assert_eq!(pc.logins("whatsapp").len(), 1);
}
