//! One Home and its clients in one process, over 127.0.0.1. No network, no account: the demo's
//! chats, and requests done by a stand-in (`Host::act`) that counts them.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::engine::Engine;
use crate::inbox::{ChangeListener, NewMessage};

#[derive(Default)]
struct Ear(OnceLock<Weak<Host>>);
impl ChangeListener for Ear {
    fn on_change(&self, c: String) {
        if let Some(h) = self.0.get().and_then(Weak::upgrade) {
            h.on_change(&c);
        }
    }
}

fn until(what: &str, ok: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(40);
    while !ok() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn dir(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    std::env::temp_dir().join(format!("omnicore-home-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
}

struct House {
    engine: Arc<Engine>,
    host: Arc<Host>,
    line: Arc<Line>,
    opts: Options,
    /// How many times something was really done.
    done: Arc<AtomicUsize>,
    dir: PathBuf,
}

impl Drop for House {
    fn drop(&mut self) {
        self.host.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What does the clients' requests: a message sent, counted.
fn network(engine: &Arc<Engine>, done: &Arc<AtomicUsize>) -> host::Act {
    let (inbox, done) = (engine.inbox.clone(), done.clone());
    Arc::new(move |method, a| {
        let n = done.fetch_add(1, Ordering::SeqCst);
        if method != "send_text" {
            return Ok(Value::Null);
        }
        let room = a["room_id"].as_str().unwrap();
        let (net, _, _) = inbox.portal(room).unwrap();
        let id = inbox.add_message(&net, NewMessage {
            room, remote_id: &format!("sent-{n}"), remote_sender: "", mine: true, ts: crate::inbox::now_ms() + n as i64,
            content: json!({ "msgtype": "m.text", "body": a["text"] }), status: "sent", live: true,
        });
        id.map(|i| json!(i)).ok_or("not written".into())
    })
}

impl House {
    fn new(tag: &str) -> House {
        House::with(tag, |_| {})
    }

    fn with(tag: &str, set: impl FnOnce(&mut Options)) -> House {
        let dir = dir(tag);
        let ear = Arc::new(Ear::default());
        let engine = Engine::open(dir.to_string_lossy().into(), ear.clone()).unwrap();
        engine.seed_demo().unwrap();
        let port = free_port();
        let line = Line::new(port);
        let mut opts = Options { name: "Maison".into(), relay: "off".into(), lan: true, port, advertise: vec![format!("127.0.0.1:{}", line.port)], machine: "m1".into() };
        set(&mut opts);
        let host = Host::open(engine.clone(), opts.clone(), false).unwrap();
        let done = Arc::new(AtomicUsize::new(0));
        *host.act.lock().unwrap() = Some(network(&engine, &done));
        host.limit.store(5, Ordering::Relaxed);
        let _ = ear.0.set(Arc::downgrade(&host));
        host.start();
        assert_eq!(host.port(), opts.lan.then_some(port));
        House { engine, host, line, opts, done, dir }
    }

    /// The Home stops, and starts again on the same data. The clients hear of a change by the
    /// look of each second then (the listener keeps the first one).
    fn restart(&mut self) {
        self.host.stop();
        until("the port is free", || TcpListener::bind(("0.0.0.0", self.opts.port)).is_ok());
        self.host = Host::open(self.engine.clone(), self.opts.clone(), false).unwrap();
        *self.host.act.lock().unwrap() = Some(network(&self.engine, &self.done));
        self.host.limit.store(5, Ordering::Relaxed);
        self.host.start();
    }

    fn room(&self, network: &str) -> String {
        self.engine.inbox.rooms_of(&[network]).into_iter().map(|r| r.0).find(|r| self.events(r).len() == 5).unwrap()
    }

    fn events(&self, room: &str) -> Vec<(String, String, i64)> {
        events(&self.engine.inbox, room)
    }

    /// A message someone sends.
    fn arrives(&self, room: &str, id: &str, body: &str) -> String {
        let (net, _, peer) = self.engine.inbox.portal(room).unwrap();
        self.engine.inbox.add_message(&net, NewMessage {
            room, remote_id: id, remote_sender: &peer, mine: false, ts: crate::inbox::now_ms(), content: json!({ "msgtype": "m.text", "body": body }), status: "", live: true,
        }).unwrap()
    }

    fn device(&self, name: &str) -> String {
        let l = self.host.devices_json();
        l.as_array().unwrap().iter().find(|d| d["name"] == name).unwrap()["id"].as_str().unwrap().to_string()
    }
}

struct Phone {
    engine: Arc<Engine>,
    client: Arc<Client>,
    dir: PathBuf,
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.client.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Phone {
    fn new(name: &str) -> Phone {
        let dir = dir(name);
        let engine = Engine::open(dir.to_string_lossy().into(), Arc::new(Ear::default())).unwrap();
        engine.inbox.set_setting("link.name", name);
        engine.inbox.set_setting("link.relay", "ws://127.0.0.1:9");
        let client = Client::open(&engine).unwrap();
        Phone { engine, client, dir }
    }

    fn paired(h: &House, name: &str) -> Phone {
        let p = Phone::new(name);
        p.pair(h);
        p.online();
        p.same(h);
        p
    }

    fn pair(&self, h: &House) {
        let (code, home) = self.client.pair(&h.host.pair_offer().unwrap()).unwrap();
        assert_eq!(home, "Maison");
        until("the Home asks", || h.host.pairing()["state"] == "confirm");
        assert_eq!(h.host.pairing()["code"], code.as_str(), "both show the same digits");
        assert!(h.host.devices_json().as_array().unwrap().iter().all(|d| d["name"] != h.host.pairing()["name"]), "nothing is kept before the yes");
        h.host.pair_answer(true).unwrap();
        until("paired", || self.client.pairing()["state"] == "paired" && h.host.pairing()["state"] == "paired");
    }

    fn state(&self) -> String {
        self.client.status()["state"].as_str().unwrap().to_string()
    }

    fn online(&self) {
        until("online", || self.state() == "online");
    }

    /// The line is closed on this side, as when the phone sleeps.
    fn away(&self) {
        self.client.stop();
        until("offline", || self.state() == "offline");
    }

    fn back(&self) {
        // The loop may still be ending.
        until("back online", || {
            self.client.start();
            self.state() == "online"
        });
    }

    fn events(&self, room: &str) -> Vec<(String, String, i64)> {
        events(&self.engine.inbox, room)
    }

    /// Everything the Home shares is here, and nothing else.
    fn same(&self, h: &House) {
        let private: Vec<String> = private_rooms(&h.engine);
        until("the same chats and messages", || {
            let all = |e: &Arc<Engine>| {
                let mut l = rooms(e);
                l.retain(|r| !private.contains(&r.0));
                l.into_iter().map(|r| (events(&e.inbox, &r.0), r)).collect::<Vec<_>>()
            };
            all(&h.engine) == all(&self.engine)
        });
    }

    fn outcome(&self, op: &str) -> String {
        let l = self.client.outbox();
        l.as_array().unwrap().iter().find(|o| o["op"] == op).unwrap()["state"].as_str().unwrap().to_string()
    }
}

fn events(inbox: &crate::inbox::Inbox, room: &str) -> Vec<(String, String, i64)> {
    let db = inbox.db();
    let mut st = db.prepare("SELECT event_id, content, redacted FROM event WHERE room_id = ? ORDER BY ts, event_id").unwrap();
    st.query_map([room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<Result<_, _>>().unwrap()
}

fn rooms(e: &Arc<Engine>) -> Vec<(String, String, i64, i64)> {
    let db = e.inbox.db();
    let mut st = db.prepare("SELECT room_id, name, last_ts, unread FROM room ORDER BY room_id").unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().collect::<Result<_, _>>().unwrap()
}

fn private_rooms(e: &Arc<Engine>) -> Vec<String> {
    let db = e.inbox.db();
    let mut st = db.prepare("SELECT room_id FROM private_room").unwrap();
    st.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
}

/// The line between the clients and the Home: cut on demand, or after a number of bytes.
struct Line {
    port: u16,
    open: Mutex<Vec<TcpStream>>,
    /// Bytes that still go through before a cut (negative: no limit).
    left: AtomicI64,
}

impl Line {
    fn new(to: u16) -> Arc<Line> {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let line = Arc::new(Line { port: l.local_addr().unwrap().port(), open: Mutex::default(), left: AtomicI64::new(-1) });
        let weak = Arc::downgrade(&line);
        std::thread::spawn(move || {
            for a in l.incoming().flatten() {
                let Some(line) = weak.upgrade() else { return };
                let Ok(b) = TcpStream::connect(("127.0.0.1", to)) else { continue };
                line.open.lock().unwrap().extend([a.try_clone().unwrap(), b.try_clone().unwrap()]);
                for (from, to) in [(a.try_clone().unwrap(), b.try_clone().unwrap()), (b, a)] {
                    let line = weak.clone();
                    std::thread::spawn(move || carry(from, to, line));
                }
            }
        });
        line
    }

    fn cut(&self) {
        for s in self.open.lock().unwrap().drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn carry(mut from: TcpStream, mut to: TcpStream, line: Weak<Line>) {
    let mut buf = [0u8; 512];
    while let Ok(n) = from.read(&mut buf) {
        let Some(line) = line.upgrade().filter(|_| n > 0) else { break };
        let left = line.left.load(Ordering::SeqCst);
        if left >= 0 && line.left.fetch_sub(n as i64, Ordering::SeqCst) < n as i64 {
            // In the middle of what is said.
            line.left.store(-1, Ordering::SeqCst);
            let _ = to.write_all(&buf[..left.clamp(0, n as i64) as usize]);
            line.cut();
            break;
        }
        if to.write_all(&buf[..n]).is_err() {
            break;
        }
    }
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

/// A stand-in for the relay (server/license/relay.js): a room's two sides, "peer" and "gone",
/// a new socket on a side closing the old one, "ping" answered.
struct Relay {
    port: u16,
    #[allow(clippy::type_complexity)]
    rooms: Mutex<std::collections::HashMap<(String, bool), (usize, TcpStream)>>,
}

impl Relay {
    fn new() -> Arc<Relay> {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = Arc::new(Relay { port: l.local_addr().unwrap().port(), rooms: Mutex::default() });
        let me = relay.clone();
        std::thread::spawn(move || {
            for (n, s) in l.incoming().flatten().enumerate() {
                let me = me.clone();
                std::thread::spawn(move || me.serve(n, s));
            }
        });
        relay
    }

    fn say(s: &mut TcpStream, kind: u8, data: &[u8]) {
        let mut f = vec![0x80 | kind];
        match data.len() {
            n if n < 126 => f.push(n as u8),
            n if n < 65536 => {
                f.push(126);
                f.extend((n as u16).to_be_bytes());
            }
            n => {
                f.push(127);
                f.extend((n as u64).to_be_bytes());
            }
        }
        f.extend(data);
        let _ = s.write_all(&f);
    }

    fn serve(&self, n: usize, mut s: TcpStream) {
        let mut head = vec![];
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if s.read(&mut b).unwrap_or(0) == 0 {
                return;
            }
            head.push(b[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let path = head.split(' ').nth(1).unwrap();
        let (room, side) = path.strip_prefix("/link/").unwrap().split_once("?r=").unwrap();
        let key = head.lines().find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))).unwrap().1;
        use base64::Engine as _;
        use sha1::Digest;
        let accept = base64::engine::general_purpose::STANDARD.encode(sha1::Sha1::digest(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11")));
        s.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").as_bytes()).unwrap();
        let (mine, other) = ((room.to_string(), side == "pc"), (room.to_string(), side != "pc"));
        {
            let mut rooms = self.rooms.lock().unwrap();
            if let Some((_, old)) = rooms.insert(mine.clone(), (n, s.try_clone().unwrap())) {
                let _ = old.shutdown(Shutdown::Both);
            }
            if let Some((_, o)) = rooms.get_mut(&other) {
                Self::say(o, 1, b"peer");
                Self::say(&mut s, 1, b"peer");
            }
        }
        while let Some((kind, data)) = Self::frame(&mut s) {
            match kind {
                2 => {
                    if let Some((_, o)) = self.rooms.lock().unwrap().get_mut(&other) {
                        Self::say(o, 2, &data);
                    }
                }
                1 if data == b"ping" => Self::say(&mut s, 1, b"pong"),
                8 => break,
                _ => {}
            }
        }
        let _ = s.shutdown(Shutdown::Both);
        let mut rooms = self.rooms.lock().unwrap();
        if rooms.get(&mine).is_some_and(|r| r.0 == n) {
            rooms.remove(&mine);
        }
        if let Some((_, o)) = rooms.get_mut(&other) {
            Self::say(o, 1, b"gone");
        }
    }

    fn frame(s: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
        let mut h = [0u8; 2];
        s.read_exact(&mut h).ok()?;
        let len = match h[1] & 127 {
            126 => {
                let mut l = [0u8; 2];
                s.read_exact(&mut l).ok()?;
                u16::from_be_bytes(l) as usize
            }
            127 => {
                let mut l = [0u8; 8];
                s.read_exact(&mut l).ok()?;
                u64::from_be_bytes(l) as usize
            }
            n => n as usize,
        };
        let mut mask = [0u8; 4];
        s.read_exact(&mut mask).ok()?;
        let mut data = vec![0u8; len];
        s.read_exact(&mut data).ok()?;
        data.iter_mut().enumerate().for_each(|(i, x)| *x ^= mask[i % 4]);
        Some((h[0] & 15, data))
    }

    fn cut(&self) {
        for (_, s) in self.rooms.lock().unwrap().values() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

// ---- Pairing ----

/// Away from home: the pairing and the sessions through the relay, cut there too.
#[test]
fn through_the_relay() {
    let relay = Relay::new();
    let at = format!("ws://127.0.0.1:{}", relay.port);
    let h = House::with("relay", |o| {
        o.relay = at.clone();
        o.lan = false;
        o.advertise.clear();
    });
    let (a, b) = (Phone::new("A"), Phone::new("B"));
    for p in [&a, &b] {
        p.engine.inbox.set_setting("link.relay", &at);
        p.pair(&h);
        p.online();
        p.same(&h);
        assert_eq!(p.client.status()["via"], "relay");
    }
    let room = h.room("whatsapp");
    let ops: Vec<String> = (0..6)
        .map(|i| {
            if i % 2 == 1 {
                relay.cut();
            }
            h.arrives(&room, &format!("r-{i}"), "x");
            std::thread::sleep(Duration::from_millis(100));
            a.client.send("send_text", json!({ "room_id": room, "text": format!("relais {i}") })).unwrap()
        })
        .collect();
    until("all sent", || ops.iter().all(|o| a.outcome(o) == "done"));
    assert_eq!(h.done.load(Ordering::SeqCst), 6);
    a.same(&h);
    b.same(&h);
    h.host.revoke(&h.device("A")).unwrap();
    until("told", || a.state() == "revoked");
}

#[test]
fn two_clients_follow_a_home() {
    let h = House::new("two");
    let (a, b) = (Phone::paired(&h, "Téléphone"), Phone::paired(&h, "Portable"));
    let room = h.room("whatsapp");
    h.arrives(&room, "new-1", "Bonjour");
    a.same(&h);
    b.same(&h);
    assert_eq!(a.events(&room).len(), 6);
    // What one does, the other sees.
    let op = a.client.send("send_text", json!({ "room_id": room, "text": "Salut" })).unwrap();
    until("sent", || a.outcome(&op) == "done");
    a.same(&h);
    b.same(&h);
    assert_eq!(b.events(&room).len(), 7);
    assert_eq!(h.done.load(Ordering::SeqCst), 1);
    until("the accounts", || b.client.status()["accounts"].as_array().is_some_and(|l| l.iter().any(|x| x["network"] == "whatsapp")));
    // A deletion, a reaction, a chat read.
    h.engine.inbox.redact(&room, "new-1");
    h.engine.inbox.db().execute("UPDATE room SET unread = 0, muted_until = 5", []).unwrap();
    h.engine.inbox.db().execute("INSERT INTO starred (event_id, room_id, ts) SELECT event_id, room_id, 1 FROM event WHERE room_id = ? LIMIT 1", [&room]).unwrap();
    a.same(&h);
    b.same(&h);
    until("starred", || b.engine.inbox.db().query_row("SELECT COUNT(*) FROM starred", [], |r| r.get::<_, i64>(0)).unwrap() == 1);
}

#[test]
fn a_no_on_the_home_keeps_nothing() {
    let h = House::new("no");
    let p = Phone::new("Autre");
    p.client.pair(&h.host.pair_offer().unwrap()).unwrap();
    until("the Home asks", || h.host.pairing()["state"] == "confirm");
    h.host.pair_answer(false).unwrap();
    until("refused", || p.client.pairing()["state"] == "failed");
    assert_eq!(p.client.pairing()["why"], "refused");
    assert_eq!(h.host.devices_json(), json!([]));
    assert_eq!(p.state(), "none");
    assert!(rooms(&p.engine).is_empty());
}

#[test]
fn a_qr_code_serves_one_device() {
    let h = House::new("qr");
    let (a, b) = (Phone::new("A"), Phone::new("B"));
    let qr = h.host.pair_offer().unwrap();
    a.client.pair(&qr).unwrap();
    assert!(b.client.pair(&qr).is_err());
    until("neither is kept", || h.host.pairing()["why"] == "leaked" && a.client.pairing()["state"] == "failed");
    assert_eq!(h.host.devices_json(), json!([]));
    // The codes of the two features don't open each other.
    assert!(QrOffer::parse(&qr).is_none());
    assert!(qr_parse(&qr.replace("mosaik://home?", "mosaik://pair?")).is_none());
}

// ---- Cuts ----

/// The line is cut at many places, in the middle of what is said, while messages arrive and are
/// sent: in the end each message is there once.
#[test]
fn cuts_lose_and_double_nothing() {
    let h = House::new("cuts");
    let (a, b) = (Phone::paired(&h, "A"), Phone::paired(&h, "B"));
    let room = h.room("telegram");
    let mut ops = vec![];
    for i in 0..24usize {
        h.line.left.store((i as i64 * 397) % 5000, Ordering::SeqCst);
        h.arrives(&room, &format!("in-{i}"), &format!("arrivé {i}"));
        ops.push(a.client.send("send_text", json!({ "room_id": room, "text": format!("envoyé {i}") })).unwrap());
        std::thread::sleep(Duration::from_millis(60));
        a.client.wake();
        b.client.wake();
    }
    h.line.left.store(-1, Ordering::SeqCst);
    until("all sent", || {
        a.client.wake();
        std::thread::sleep(Duration::from_millis(50));
        ops.iter().all(|o| a.outcome(o) == "done")
    });
    a.same(&h);
    b.same(&h);
    assert_eq!(h.done.load(Ordering::SeqCst), 24, "each was done once");
    let bodies: Vec<String> = b.events(&room).into_iter().filter_map(|e| serde_json::from_str::<Value>(&e.1).unwrap()["body"].as_str().map(String::from)).filter(|b| b.starts_with("envoyé")).collect();
    assert_eq!(bodies, (0..24).map(|i| format!("envoyé {i}")).collect::<Vec<_>>(), "once each, in order");
}

/// A client away for a day gets what followed its place, and what it did meanwhile is sent.
#[test]
fn a_client_away_resumes_from_its_place() {
    let mut h = House::new("away");
    let a = Phone::paired(&h, "A");
    let room = h.room("whatsapp");
    a.away();
    for i in 0..450 {
        h.arrives(&room, &format!("d-{i}"), "pendant l'absence");
    }
    h.engine.inbox.forget_room(&h.room("telegram"));
    // An older message than those it has: proof that no snapshot replaced the chat.
    a.engine.inbox.db().execute("INSERT INTO event (event_id, room_id, sender, type, content, ts) VALUES ('mark', ?, '', 'm.room.message', '{}', 1)", [&room]).unwrap();
    let op = a.client.send("send_text", json!({ "room_id": room, "text": "écrit hors ligne" })).unwrap();
    assert_eq!(a.outcome(&op), "waiting");
    h.restart();
    a.back();
    until("sent", || a.outcome(&op) == "done");
    assert_eq!(a.events(&room).first().unwrap().0, "mark");
    a.engine.inbox.db().execute("DELETE FROM event WHERE event_id = 'mark'", []).unwrap();
    a.same(&h);
    assert_eq!(a.events(&room).len(), 5 + 450 + 1);
}

/// Away for longer than the journal goes back: a snapshot, then the older messages on demand.
#[test]
fn past_the_journal_a_snapshot() {
    let h = House::new("snapshot");
    let a = Phone::paired(&h, "A");
    let room = h.room("whatsapp");
    a.away();
    for i in 0..80 {
        h.arrives(&room, &format!("d-{i}"), "x");
    }
    let gone = h.room("telegram");
    h.engine.inbox.forget_room(&gone);
    // This phone's own chat: the Home knows nothing of it.
    let (own, _) = a.engine.inbox.room_for("sms", "phone", "+41790000009", true, "Perso");
    journal::prune_to(&h.engine.inbox, i64::MAX, 0).unwrap();
    a.back();
    until("the snapshot", || a.events(&room).len() == 30);
    until("gone", || !rooms(&a.engine).iter().any(|r| r.0 == gone));
    assert!(rooms(&a.engine).iter().any(|r| r.0 == own));
    assert!(a.client.older(&room, 20).unwrap() >= 20);
    while a.client.older(&room, 50).unwrap() > 0 {}
    assert_eq!(a.events(&room), h.events(&room));
}

/// A new journal (the data moved to another computer): the old place means nothing there.
#[test]
fn another_computer_needs_a_word_and_starts_a_new_journal() {
    let mut h = House::new("machine");
    let a = Phone::paired(&h, "A");
    let old = h.host.epoch().to_string();
    h.opts.machine = "m2".into();
    assert_eq!(Host::open(h.engine.clone(), h.opts.clone(), false).err().as_deref(), Some(super::host::OTHER_MACHINE));
    h.host.stop();
    drop(Host::open(h.engine.clone(), h.opts.clone(), true).unwrap());
    h.arrives(&h.room("whatsapp"), "after", "ailleurs");
    h.restart();
    assert_ne!(h.host.epoch(), old);
    a.back();
    a.same(&h);
}

// ---- Requests ----

#[test]
fn a_repeated_request_is_done_once() {
    let h = House::new("once");
    let room = h.room("whatsapp");
    let op = random_id();
    let args = json!({ "room_id": room, "text": "une fois" });
    let calls = AtomicUsize::new(0);
    let ask = |device: &str, op: &str, args: &Value| {
        ops::run_with(&h.engine.inbox, device, op, "send_text", args, |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(100));
            Ok(json!("id"))
        })
    };
    let all: Vec<_> = std::thread::scope(|s| (0..4).map(|_| s.spawn(|| ask("d1", &op, &args))).collect::<Vec<_>>().into_iter().map(|t| t.join().unwrap()).collect());
    assert!(all.iter().all(|a| a.state == "done" && a.result == "id"), "{all:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // Another device's same ID is another request.
    ask("d2", &op, &args);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    // Not a chat, or a message, of this Home.
    assert_eq!(ask("d1", &random_id(), &json!({ "room_id": "!none", "text": "x" })).state, "failed");
    assert_eq!(ask("d1", &random_id(), &json!({ "room_id": room, "text": "x", "reply_to": "$none" })).state, "failed");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let r = ops::run_with(&h.engine.inbox, "d1", &random_id(), "remove_account", &args, |_, _| panic!("never called"));
    assert_eq!(r.state, "failed");
}

/// The Home stopped in the middle of a request: nobody knows whether it was sent, it isn't again.
#[test]
fn an_interrupted_request_is_never_sent_again() {
    let mut h = House::new("middle");
    let a = Phone::paired(&h, "A");
    let room = h.room("whatsapp");
    h.host.stop();
    until("offline", || a.state() == "offline");
    let op = a.client.send("send_text", json!({ "room_id": room, "text": "?" })).unwrap();
    // (Read before the database is taken, which it needs too.)
    let device = h.device("A");
    h.engine.inbox.db().execute("INSERT INTO home_op (device, op, state, ts) VALUES (?, ?, 'running', ?)", rusqlite::params![device, op, crate::inbox::now_ms()]).unwrap();
    h.restart();
    a.back();
    until("uncertain", || a.outcome(&op) == "uncertain");
    assert_eq!(h.done.load(Ordering::SeqCst), 0);
}

/// The same, once the engine had answered: the message was on its way to the network.
#[test]
fn a_message_on_its_way_when_the_home_stops_is_told() {
    let mut h = House::new("leaving");
    let a = Phone::paired(&h, "A");
    let room = h.room("whatsapp");
    let id = h.engine.inbox.add_pending("whatsapp", &room, json!({ "msgtype": "m.text", "body": "en route" }));
    let state = |e: &Arc<Engine>| -> (String, String) {
        e.inbox.db().query_row("SELECT status, status_msg FROM event WHERE event_id = ?", [&id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or_default()
    };
    until("shown as leaving", || state(&a.engine).0 == "pending");
    h.restart();
    a.back();
    until("told", || state(&a.engine) == ("failed".into(), host::MAYBE_SENT.into()));
    assert_eq!(h.done.load(Ordering::SeqCst), 0);
}

#[test]
fn old_requests_are_given_up() {
    let h = House::new("old");
    let a = Phone::paired(&h, "A");
    let room = h.room("whatsapp");
    a.away();
    let send = || a.client.send("send_text", json!({ "room_id": room, "text": "vieux" })).unwrap();
    let (never, maybe, back) = (send(), send(), send());
    let db = |sql: &str, op: &str| a.engine.inbox.db().execute(sql, [op]).unwrap();
    db("UPDATE home_outbox SET created = 1 WHERE op = ?", &never);
    db("UPDATE home_outbox SET created = 1, tried = 1 WHERE op = ?", &maybe);
    assert!(a.client.cancel(&back));
    a.back();
    until("given up", || a.outcome(&never) == "expired" && a.outcome(&maybe) == "uncertain");
    assert_eq!(h.done.load(Ordering::SeqCst), 0);
}

// ---- Who may ----

#[test]
fn a_revoked_device_is_cut_at_once() {
    let h = House::new("revoke");
    let (a, b) = (Phone::paired(&h, "A"), Phone::paired(&h, "B"));
    let room = h.room("whatsapp");
    h.host.revoke(&h.device("A")).unwrap();
    h.arrives(&room, "secret", "après");
    b.same(&h);
    until("told", || a.state() == "revoked");
    assert_eq!(a.events(&room).len(), 5, "nothing after");
    assert_eq!(b.events(&room).len(), 6);
    a.client.send("send_text", json!({ "room_id": room, "text": "x" })).unwrap();
    // Its key, dialled again, opens nothing.
    let again = Client::open(&a.engine).unwrap();
    again.start();
    until("told again", || again.status()["state"] == "revoked");
    assert_eq!(a.events(&room).len(), 5);
    assert_eq!(h.done.load(Ordering::SeqCst), 0);
    assert_eq!(h.host.devices_json().as_array().unwrap().len(), 1);
    // It leaves, its copy with it, and may be paired again.
    a.client.forget(true).unwrap();
    assert!(rooms(&a.engine).is_empty());
    a.pair(&h);
    a.online();
    a.same(&h);
}

#[test]
fn the_private_space_stays_on_the_home() {
    let h = House::new("private");
    let room = h.room("whatsapp");
    let hide = |yes: bool| {
        let sql = if yes { "INSERT INTO private_room (room_id, ts) VALUES (?, 77)" } else { "DELETE FROM private_room WHERE room_id = ?" };
        h.engine.inbox.db().execute(sql, [&room]).unwrap();
        h.engine.inbox.private.set_room(&room, yes);
    };
    hide(true);
    let a = Phone::paired(&h, "A");
    let has = || rooms(&a.engine).iter().any(|r| r.0 == room);
    assert!(!has());
    h.arrives(&room, "hidden", "privé");
    h.arrives(&h.room("telegram"), "seen", "public");
    a.same(&h);
    assert!(!has() && a.events(&room).is_empty());
    assert!(a.client.older(&room, 10).is_err());
    let op = a.client.send("send_text", json!({ "room_id": room, "text": "x" })).unwrap();
    until("refused", || a.outcome(&op) == "failed");
    // Out of the space, then in again.
    hide(false);
    a.same(&h);
    assert!(has());
    hide(true);
    until("gone", || !has() && a.events(&room).is_empty());
    // Not one word of it in the journal but that it is gone.
    let kinds: Vec<String> = h.engine.inbox.db().prepare("SELECT kind FROM home_journal WHERE room_id = ?").unwrap().query_map([&room], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(kinds, ["room"]);
}

/// A new chat of a hidden account: never told, not even as gone.
#[test]
fn a_hidden_account_never_enters_the_journal() {
    let h = House::new("hidden");
    let inbox = &h.engine.inbox;
    inbox.db().execute("INSERT INTO private_account VALUES ('whatsapp', 'secret', 1)", []).unwrap();
    let before = journal::head(inbox).unwrap();
    let (room, _) = inbox.room_for("whatsapp", "secret", "41790000077@s.whatsapp.net", true, "Caché");
    let n: i64 = inbox.db().query_row("SELECT COUNT(*) FROM home_journal WHERE seq > ? AND room_id = ?", rusqlite::params![before, room], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
}

#[test]
fn over_the_limit_a_device_waits_and_loses_nothing() {
    let h = House::new("limit");
    let (a, b) = (Phone::paired(&h, "A"), Phone::paired(&h, "B"));
    let room = h.room("whatsapp");
    h.host.limit.store(1, Ordering::Relaxed);
    assert!(h.host.pair_offer().is_err());
    // The user keeps B.
    h.host.keep_first(&h.device("B")).unwrap();
    until("A waits", || a.state() == "paused");
    b.online();
    h.arrives(&room, "later", "x");
    b.same(&h);
    let op = a.client.send("send_text", json!({ "room_id": room, "text": "plus tard" })).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((a.events(&room).len(), a.outcome(&op)), (5, "waiting".into()));
    h.host.revoke(&h.device("B")).unwrap();
    a.online();
    until("sent", || a.outcome(&op) == "done");
    a.same(&h);
}

// ---- The journal ----

/// Changes made with `INSERT OR IGNORE` and `INSERT OR REPLACE`, whose rule SQLite gives to the
/// triggers' own statements too.
#[test]
fn the_journal_sees_every_way_to_write() {
    let h = House::new("writes");
    let inbox = &h.engine.inbox;
    let room = h.room("whatsapp");
    let event = h.events(&room)[0].0.clone();
    let moved = |sql: &str| {
        let before = journal::head(inbox).unwrap();
        inbox.db().execute(sql, []).unwrap();
        let db = inbox.db();
        db.query_row("SELECT COUNT(*) FROM home_journal WHERE seq > ? AND item = ?", rusqlite::params![before, event], |r| r.get::<_, i64>(0)).unwrap()
    };
    assert_eq!(moved(&format!("INSERT OR IGNORE INTO hidden (event_id) VALUES ('{event}')")), 1);
    assert_eq!(moved(&format!("INSERT OR IGNORE INTO starred (event_id, room_id, ts) VALUES ('{event}', '{room}', 1)")), 1);
    assert_eq!(moved(&format!("UPDATE event SET status = 'read' WHERE event_id = '{event}'")), 1);
    assert_eq!(moved(&format!("UPDATE event SET status = 'read' WHERE event_id = '{event}'")), 0, "nothing changed");
    assert_eq!(moved(&format!("DELETE FROM hidden WHERE event_id = '{event}'")), 1);
    // One entry per thing, however often it changes.
    let (all, distinct): (i64, i64) = inbox.db().query_row("SELECT COUNT(*), COUNT(DISTINCT obj) FROM home_journal", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(all, distinct);
}
