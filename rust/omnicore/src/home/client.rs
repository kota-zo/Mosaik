//! A client's side: a phone or a computer that follows a Home.
//!
//! It keeps a copy of the Home's chats in its own inbox, to read them without a connection, its
//! place in the Home's journal, and what the user did meanwhile (`home_outbox`), sent in order
//! and once each when the Home answers. The Home's chats are listed in `home_room`: this
//! device's own (the phone's SMS) are never touched by what the Home says.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use super::*;
use crate::engine::Engine;
use crate::link::device_id;
use crate::link::noise::{self, Handshake};

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS home_room (room_id TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS home_outbox (
    n       INTEGER PRIMARY KEY AUTOINCREMENT,
    op      TEXT NOT NULL UNIQUE,
    method  TEXT NOT NULL,
    args    TEXT NOT NULL,
    created INTEGER NOT NULL,
    tried   INTEGER NOT NULL DEFAULT 0,       -- it left at least once: the Home may have it
    state   TEXT NOT NULL DEFAULT 'waiting',  -- waiting, done, failed, uncertain, expired
    result  TEXT NOT NULL DEFAULT 'null',
    error   TEXT NOT NULL DEFAULT ''
);
";
/// How long what is done stays listed.
const KEEP_DONE_MS: i64 = 24 * 3600 * 1000;
/// Pause before asking again for what the Home could not take.
const RETRY: Duration = if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(10) };
/// How many times the same piece may fail to be stored before a snapshot is asked for.
const FAILS: u32 = 3;
/// The largest picture or video fetched from the Home.
const MEDIA_MAX: u64 = 200 << 20;

/// The Home, as this device stored it.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
struct Home {
    id: String,
    name: String,
    key: String,
    room: String,
    #[serde(default)]
    addrs: Vec<String>,
    /// Its own relay ("": the default one).
    #[serde(default)]
    relay: String,
}

type Reply = std::sync::mpsc::Sender<Result<Value, String>>;

struct State {
    /// "none" (no Home), "offline", "online", "paused" (over the plan's devices), "revoked",
    /// "outdated".
    phase: &'static str,
    /// When the Home was last heard (ms), for "no news for 5 minutes".
    heard_ms: i64,
    via: &'static str,
    asks: Option<mpsc::UnboundedSender<Msg>>,
    replies: HashMap<u64, Reply>,
    running: bool,
    /// A pairing's last word: `{state: "confirm" | "paired" | "failed", ...}`.
    pairing: Value,
}

pub struct Client {
    inbox: Arc<Inbox>,
    rt: tokio::runtime::Handle,
    st: Mutex<State>,
    next: AtomicU64,
    /// Something waits in the outbox, or the network came back.
    wake: watch::Sender<u64>,
    stopping: watch::Sender<bool>,
}

impl Client {
    /// The client of this device's engine. Nothing connects before `start` (or a pairing).
    pub fn open(engine: &Arc<Engine>) -> Result<Arc<Client>, String> {
        let inbox = engine.inbox.clone();
        inbox.db().execute_batch(TABLES).map_err(|e| e.to_string())?;
        let phase = if inbox.setting("home.host").is_some_and(|h| !h.is_empty()) { "offline" } else { "none" };
        Ok(Arc::new(Client {
            rt: engine.rt.handle().clone(),
            inbox,
            st: Mutex::new(State { phase, heard_ms: 0, via: "", asks: None, replies: HashMap::new(), running: false, pairing: Value::Null }),
            next: AtomicU64::new(1),
            wake: watch::Sender::new(0),
            stopping: watch::Sender::new(false),
        }))
    }

    fn st(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn home(&self) -> Option<Home> {
        self.inbox.setting("home.host").and_then(|s| serde_json::from_str(&s).ok())
    }

    fn set_home(&self, h: &Home) -> Result<(), String> {
        self.inbox.try_set_setting("home.host", &serde_json::to_string(h).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }

    /// The local network can be turned off for tests, as in link/.
    fn lan(&self) -> bool {
        self.inbox.setting("link.lan").as_deref() != Some("off")
    }

    fn relay(&self, own: &str) -> String {
        relay_of(&if own.is_empty() { self.inbox.setting("link.relay").unwrap_or_default() } else { own.to_string() })
    }

    fn set_phase(&self, phase: &'static str) {
        {
            let mut st = self.st();
            if st.phase == phase {
                return;
            }
            st.phase = phase;
        }
        self.inbox.emit("home", "", "", "", Some(json!({ "state": phase })));
    }

    // ---- Pairing ----

    /// Connects to the Home of a scanned QR code: `(code, name)`, the six digits to compare with
    /// the Home's screen, where the yes is given. What follows is in `pairing`.
    pub fn pair(self: &Arc<Self>, qr: &str) -> Result<(String, String), String> {
        if self.home().is_some() {
            return Err("this device already follows a Home".into());
        }
        let offer = qr_parse(qr).ok_or("This is not a Mosaik Home code.")?;
        if offer.proto > PROTOCOL {
            return Err("Update Mosaik on this device to use this Home.".into());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let me = self.clone();
        self.rt.spawn(async move {
            let (s, home, code) = match tokio::time::timeout(Duration::from_secs(60), me.pair_hello(offer)).await {
                Ok(Ok(x)) => x,
                Ok(Err(e)) => return drop(tx.send(Err(e))),
                Err(_) => return drop(tx.send(Err("the Home did not answer".into()))),
            };
            me.st().pairing = json!({ "state": "confirm", "code": code, "name": home.name });
            let _ = tx.send(Ok((code, home.name.clone())));
            let name = home.name.clone();
            let end = match me.pair_end(s, home).await {
                Ok(()) => json!({ "state": "paired", "name": name }),
                Err(why) => json!({ "state": "failed", "why": why }),
            };
            me.st().pairing = end.clone();
            me.inbox.emit("home", "", "", "", Some(json!({ "state": "pairing", "pairing": end })));
        });
        rx.recv_timeout(Duration::from_secs(65)).map_err(|_| "the Home did not answer".to_string())?
    }

    pub fn pairing(&self) -> Value {
        self.st().pairing.clone()
    }

    async fn pair_hello(&self, offer: QrOffer) -> Result<(Secure, Home, String), String> {
        let relay = self.relay("");
        let mut p = self.reach(&offer.addrs, &relay, &offer.room, STEP).await?;
        let mine = my_key(&self.inbox);
        let mut hs = Handshake::pair_initiator(&mine, &offer.key, &offer.code)?;
        let mut m1 = vec![PAIR];
        m1.extend(hs.write(b"")?);
        p.send(&m1).await?;
        hs.read(&p.recv_data(STEP).await?)?;
        p.send(&hs.write(b"")?).await?;
        let mut s = Secure { p, ch: hs.finish()? };
        let name = clean_name(&self.inbox.setting("link.name").filter(|n| !n.is_empty()).unwrap_or_else(|| "Mosaik".into()));
        s.send(&Msg::Hello { v: PROTOCOL, name, platform: platform().into(), key: hex(&mine.public) }).await?;
        match s.recv_in(STEP).await? {
            Msg::Hello { name, key, .. } => {
                let k = key32(&key).ok_or("bad key")?;
                let code = noise::sas(&s.ch.hash, &mine.public, &k);
                Ok((s, Home { id: device_id(&k), name: clean_name(&name), key, room: String::new(), addrs: offer.addrs, relay: String::new() }, code))
            }
            Msg::Reject { why } => Err(why),
            _ => Err("unexpected answer".into()),
        }
    }

    /// Waits for the Home's yes, and stores the Home.
    async fn pair_end(self: &Arc<Self>, mut s: Secure, mut home: Home) -> Result<(), String> {
        match s.recv_in(CONFIRM_TTL + STEP).await? {
            Msg::Accepted { room, addrs, relay } => {
                // It goes into an address.
                if room.len() != 32 || !room.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("bad room".into());
                }
                home.room = room;
                home.relay = relay;
                let addrs = valid_addrs(addrs);
                if !addrs.is_empty() {
                    home.addrs = addrs;
                }
            }
            Msg::Reject { why } => return Err(why),
            _ => return Err("unexpected answer".into()),
        }
        self.inbox.set_setting("home.epoch", "");
        self.set_home(&home)?;
        if let Err(e) = s.send(&Msg::Stored).await {
            // The Home never heard it: it doesn't keep this device either.
            self.inbox.set_setting("home.host", "");
            return Err(e);
        }
        // The Home closes once it read that.
        let _ = s.recv_in(Duration::from_secs(5)).await;
        self.set_phase("offline");
        self.start();
        Ok(())
    }

    // ---- The connection ----

    /// The Home on the local network, else in a room of the relay (for at most `wait`).
    async fn reach(&self, addrs: &[String], relay: &str, room: &str, wait: Duration) -> Result<Pipe, String> {
        if self.lan() {
            for a in addrs {
                if let Ok(p) = Pipe::connect_tcp(a, Duration::from_secs(2)).await {
                    return Ok(p);
                }
            }
        }
        let mut p = Pipe::connect_relay(relay, room, "phone").await?;
        p.wait_peer(wait).await?;
        Ok(p)
    }

    /// Follows the Home from now on, if there is one.
    pub fn start(self: &Arc<Self>) {
        self.stopping.send_replace(false);
        if self.home().is_none() || std::mem::replace(&mut self.st().running, true) {
            return;
        }
        let weak: Weak<Self> = Arc::downgrade(self);
        let mut wake = self.wake.subscribe();
        let mut stop = self.stopping.subscribe();
        self.rt.spawn(async move {
            // One loop, one connection: two would throw each other out of the relay's room.
            let mut wait = 1u64;
            loop {
                let Some(me) = weak.upgrade() else { return };
                let Some(home) = me.home().filter(|_| !matches!(me.st().phase, "revoked" | "outdated")) else {
                    me.st().running = false;
                    return;
                };
                wake.mark_unchanged();
                let since = Instant::now();
                let r = tokio::select! {
                    r = me.follow(&home) => r,
                    _ = stop.wait_for(|s| *s) => {
                        me.ended();
                        me.st().running = false;
                        return;
                    }
                };
                me.ended();
                match r {
                    // One that held for a while; else a line that drops at once is not dialled in a loop.
                    Ok(()) if since.elapsed() > Duration::from_secs(30) => wait = 1,
                    Ok(()) => {}
                    Err(e) => log::info!("home: not connected: {e}"),
                }
                drop(me);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(wait)) => wait = (wait * 2).min(60),
                    // The user did something, or the network came back.
                    _ = wake.changed() => wait = 1,
                    _ = stop.wait_for(|s| *s) => {}
                }
            }
        });
    }

    pub fn stop(&self) {
        self.stopping.send_replace(true);
    }

    /// The network came back, or the app: connect now.
    pub fn wake(&self) {
        self.wake.send_modify(|n| *n += 1);
    }

    /// The connection ended: who waits for an answer hears it.
    fn ended(&self) {
        let replies = {
            let mut st = self.st();
            st.asks = None;
            st.via = "";
            std::mem::take(&mut st.replies)
        };
        for (_, r) in replies {
            let _ = r.send(Err("the Home is offline".into()));
        }
        if !matches!(self.st().phase, "revoked" | "outdated" | "none") {
            self.set_phase("offline");
        }
    }

    /// One connection to the Home, until it ends. Ok when the Home had welcomed this device.
    async fn follow(self: &Arc<Self>, home: &Home) -> Result<(), String> {
        let mut p = self.reach(&home.addrs, &self.relay(&home.relay), &home.room, Duration::from_secs(60)).await?;
        let via = p.via();
        let mut hs = Handshake::reconnect(&my_key(&self.inbox), &key32(&home.key).ok_or("bad stored key")?, true)?;
        let mut m1 = vec![BACK];
        m1.extend(hs.write(b"")?);
        p.send(&m1).await?;
        hs.read(&p.recv_data(STEP).await?)?;
        let mut s = Secure { p, ch: hs.finish()? };
        let epoch = self.inbox.setting("home.epoch").unwrap_or_default();
        let cursor = self.inbox.setting("home.cursor").and_then(|c| c.parse().ok()).unwrap_or(0);
        s.send(&Msg::Open { v: PROTOCOL, epoch, cursor }).await?;
        let (epoch, paused) = match s.recv_in(STEP).await? {
            Msg::Welcome { epoch, paused, addrs, relay, .. } => {
                let mut h = home.clone();
                let addrs = valid_addrs(addrs);
                if !addrs.is_empty() {
                    h.addrs = addrs;
                }
                h.relay = relay;
                if h != *home {
                    self.set_home(&h)?;
                }
                (epoch, paused)
            }
            Msg::Bye { why } => {
                self.bye(&why);
                return Err(why);
            }
            _ => return Err("unexpected answer".into()),
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        {
            let mut st = self.st();
            st.asks = Some(tx);
            st.via = via;
            st.heard_ms = crate::inbox::now_ms();
        }
        self.set_phase(if paused { "paused" } else { "online" });
        // From here on an end is an ordinary one.
        if let Err(e) = self.talk(&mut s, &mut rx, &epoch, paused).await {
            log::info!("home: the connection ended: {e}");
        }
        Ok(())
    }

    async fn talk(self: &Arc<Self>, s: &mut Secure, rx: &mut mpsc::UnboundedReceiver<Msg>, epoch: &str, paused: bool) -> Result<(), String> {
        let mut wake = self.wake.subscribe();
        let mut ping = tokio::time::interval(PING);
        ping.tick().await;
        let mut heard = Instant::now();
        // The request waiting for its answer: one at a time, so they are done in order.
        let mut asked: Option<String> = None;
        let mut not_before = tokio::time::Instant::now();
        loop {
            if !paused && asked.is_none() && tokio::time::Instant::now() >= not_before
                && let Some((op, method, args)) = self.next_op()?
            {
                s.send(&Msg::Op { op: op.clone(), method, args }).await?;
                asked = Some(op);
            }
            tokio::select! {
                m = s.recv() => {
                    let m = m?;
                    heard = Instant::now();
                    self.st().heard_ms = crate::inbox::now_ms();
                    match m {
                        Msg::Batch { n, items, keep, upto } => {
                            let (me, epoch) = (self.clone(), epoch.to_string());
                            tokio::task::spawn_blocking(move || me.apply(items, keep, upto, &epoch)).await.map_err(|e| e.to_string())??;
                            s.send(&Msg::Ack { n }).await?;
                        }
                        Msg::OpResult { op, state, result, error } => {
                            if asked.as_deref() == Some(op.as_str()) {
                                asked = None;
                            }
                            if state == "retry" {
                                not_before = tokio::time::Instant::now() + RETRY;
                            } else {
                                self.settle(&op, &state, &result, &error)?;
                            }
                        }
                        Msg::GetResult { id, ok, err } => {
                            let r = self.st().replies.remove(&id);
                            if let Some(r) = r {
                                let _ = r.send(match err {
                                    Some(e) => Err(e),
                                    None => Ok(ok.unwrap_or(Value::Null)),
                                });
                            }
                        }
                        Msg::Accounts { list } => {
                            self.inbox.set_setting("home.accounts", &list.to_string());
                            self.inbox.emit("home", "", "", "", Some(json!({ "state": "accounts" })));
                        }
                        Msg::Bye { why } => {
                            self.bye(&why);
                            return Ok(());
                        }
                        Msg::Ping => s.send(&Msg::Pong).await?,
                        _ => {}
                    }
                }
                Some(m) = rx.recv() => s.send(&m).await?,
                _ = wake.changed() => {}
                _ = tokio::time::sleep_until(not_before), if asked.is_none() && not_before > tokio::time::Instant::now() => {}
                _ = ping.tick() => {
                    if heard.elapsed() > SILENCE {
                        return Err("the Home no longer answers".into());
                    }
                    s.send(&Msg::Ping).await?;
                }
            }
        }
    }

    fn bye(&self, why: &str) {
        match why {
            // Its key opens nothing there any more: this device stops asking. What it has copied
            // stays until the user says otherwise (`forget`).
            "revoked" => self.set_phase("revoked"),
            "outdated" => self.set_phase("outdated"),
            _ => {}
        }
    }

    // ---- What the Home sends ----

    /// Stores a piece, then this device's place. Interrupted between the two, the same piece
    /// comes again and changes nothing.
    fn apply(&self, items: Vec<Value>, keep: Option<Vec<String>>, upto: Option<i64>, epoch: &str) -> Result<(), String> {
        let mut changes = vec![];
        let r = items.iter().try_for_each(|i| self.apply_one(i, &mut changes)).and_then(|()| self.keep_only(keep, &mut changes));
        if let Err(e) = r {
            // Not passed by in silence: the same piece again, and in the end everything again.
            let n = self.inbox.setting("home.fails").and_then(|n| n.parse::<u32>().ok()).unwrap_or(0) + 1;
            log::warn!("home: a piece was not stored (try {n}): {e}");
            self.inbox.set_setting("home.fails", &n.to_string());
            if n % FAILS == 0 {
                self.inbox.set_setting("home.epoch", "");
            }
            return Err("a piece was not stored".into());
        }
        if let Some(upto) = upto {
            let set = |k: &str, v: &str| self.inbox.try_set_setting(k, v).map_err(|e| e.to_string());
            // The place before the journal it is in: never an old place in a new journal.
            if self.inbox.setting("home.epoch").as_deref() != Some(epoch) {
                set("home.epoch", "")?;
            }
            set("home.cursor", &upto.to_string())?;
            set("home.epoch", epoch)?;
            if self.inbox.setting("home.fails").is_some_and(|n| n != "0") {
                set("home.fails", "0")?;
            }
        }
        for (kind, room, event) in changes {
            self.inbox.emit(kind, &room, &event, "", None);
        }
        Ok(())
    }

    fn has(&self, table: &str, col: &str, id: &str) -> Result<bool, String> {
        self.inbox.db().query_row(&format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE {col} = ?)"), [id], |r| r.get(0)).map_err(|e| e.to_string())
    }

    fn apply_one(&self, i: &Value, changes: &mut Vec<(&'static str, String, String)>) -> Result<(), String> {
        let e = |e: rusqlite::Error| e.to_string();
        let s = |k: &str| i[k].as_str().unwrap_or("").to_string();
        let (id, room) = (s("id"), s("room"));
        // Rows of the chat they are said to be of, and no other's.
        let elsewhere = ["room", "member", "receipt", "event", "reaction"].iter().any(|t| {
            let of = if i["k"] == "event" { &room } else { &id };
            i["rows"][*t].as_array().into_iter().flatten().any(|r| r["room_id"].as_str() != Some(of.as_str()))
        });
        if elsewhere {
            return Err("rows of another chat".into());
        }
        let import = |room: &str, rows: &Value| if self.inbox.import_room_rows(room, rows) { Ok(()) } else { Err("not written".to_string()) };
        // Only a chat of the Home's is ever changed: an ID of one of this device's own is not.
        let mine = |room: &str| -> Result<bool, String> { Ok(self.has("room", "room_id", room)? && !self.has("home_room", "room_id", room)?) };
        let of_home = |room: &str| self.inbox.db().execute("INSERT OR IGNORE INTO home_room (room_id) VALUES (?)", [room]).map(|_| ()).map_err(e);
        match i["k"].as_str().unwrap_or("") {
            // A whole chat, in a snapshot: it replaces the one here, whose older messages may
            // have changed since; they are read again on demand.
            "chat" => {
                if mine(&id)? {
                    return Ok(());
                }
                of_home(&id)?;
                self.inbox.forget_room(&id);
                import(&id, &i["rows"])?;
                self.marks(i)?;
                changes.push(("room", id, String::new()));
            }
            "room" | "members" | "receipt" => {
                if mine(&id)? {
                    return Ok(());
                }
                of_home(&id)?;
                if i["k"] == "members" {
                    let now: Vec<&str> = i["rows"]["member"].as_array().into_iter().flatten().filter_map(|m| m["user_id"].as_str()).collect();
                    self.inbox.db().execute("DELETE FROM member WHERE room_id = ? AND user_id NOT IN (SELECT value FROM json_each(?))", params![id, json!(now).to_string()]).map_err(e)?;
                }
                import(&id, &i["rows"])?;
                changes.push((if i["k"] == "receipt" { "receipt" } else { "room" }, id, String::new()));
            }
            "event" => {
                if mine(&room)? {
                    return Ok(());
                }
                of_home(&room)?;
                if let Some(op) = i["op"].as_str() {
                    self.settle(op, "done", &json!(id), "")?;
                }
                let known = self.has("event", "event_id", &id)?;
                let ts = i["rows"]["event"][0]["ts"].as_i64().unwrap_or(0);
                let oldest: Option<i64> = self.inbox.db().query_row("SELECT MIN(ts) FROM event WHERE room_id = ?", [&room], |r| r.get(0)).map_err(e)?;
                // A change of a message from before those here: alone, it would leave a hole in
                // the chat. It is read as it is now when the user goes back that far.
                if !known && oldest.is_some_and(|o| ts < o) {
                    if i["rows"]["room"].is_array() {
                        import(&room, &json!({ "room": i["rows"]["room"] }))?;
                    }
                    return Ok(());
                }
                import(&room, &i["rows"])?;
                self.marks(i)?;
                changes.push((if known { "event_update" } else { "event" }, room, id));
            }
            "gone_event" => {
                if mine(&room)? {
                    return Ok(());
                }
                let db = self.inbox.db();
                for sql in ["DELETE FROM reaction WHERE target = ?", "DELETE FROM msg_receipt WHERE event_id = ?", "DELETE FROM hidden WHERE event_id = ?", "DELETE FROM starred WHERE event_id = ?", "DELETE FROM event WHERE event_id = ?"] {
                    db.execute(sql, [&id]).map_err(e)?;
                }
                changes.push(("event_update", room, id));
            }
            "gone_room" => {
                if self.has("home_room", "room_id", &id)? {
                    self.drop_room(&id)?;
                    changes.push(("room_deleted", id, String::new()));
                }
            }
            "profile" => import("", &i["rows"])?,
            // A newer Home's: this version has no use for it.
            _ => {}
        }
        Ok(())
    }

    fn drop_room(&self, room: &str) -> Result<(), String> {
        {
            let db = self.inbox.db();
            for sql in [
                "DELETE FROM hidden WHERE event_id IN (SELECT event_id FROM event WHERE room_id = ?)",
                "DELETE FROM starred WHERE room_id = ?",
                "DELETE FROM home_room WHERE room_id = ?",
            ] {
                db.execute(sql, [room]).map_err(|e| e.to_string())?;
            }
        }
        self.inbox.forget_room(room);
        Ok(())
    }

    /// The end of a snapshot: the Home's chats that aren't in it are gone.
    fn keep_only(&self, keep: Option<Vec<String>>, changes: &mut Vec<(&'static str, String, String)>) -> Result<(), String> {
        let Some(keep) = keep else { return Ok(()) };
        let gone: Vec<String> = {
            let db = self.inbox.db();
            let mut st = db.prepare("SELECT room_id FROM home_room WHERE room_id NOT IN (SELECT value FROM json_each(?))").map_err(|e| e.to_string())?;
            st.query_map([json!(keep).to_string()], |r| r.get(0)).and_then(|r| r.collect()).map_err(|e| e.to_string())?
        };
        for room in gone {
            self.drop_room(&room)?;
            changes.push(("room_deleted", room, String::new()));
        }
        Ok(())
    }

    /// Which of an item's messages are hidden or starred.
    fn marks(&self, i: &Value) -> Result<(), String> {
        let ids: Vec<&str> = i["rows"]["event"].as_array().into_iter().flatten().filter_map(|e| e["event_id"].as_str()).collect();
        let ids = json!(ids).to_string();
        let mut db = self.inbox.db();
        (|| {
            let tx = db.transaction()?;
            tx.execute("DELETE FROM hidden WHERE event_id IN (SELECT value FROM json_each(?))", [&ids])?;
            tx.execute("DELETE FROM starred WHERE event_id IN (SELECT value FROM json_each(?))", [&ids])?;
            for h in i["hidden"].as_array().into_iter().flatten() {
                tx.execute("INSERT OR IGNORE INTO hidden (event_id) VALUES (?)", [h["event_id"].as_str()])?;
            }
            for s in i["starred"].as_array().into_iter().flatten() {
                tx.execute("INSERT OR IGNORE INTO starred (event_id, room_id, ts) VALUES (?, ?, ?)", params![s["event_id"].as_str(), s["room_id"].as_str(), s["ts"].as_i64()])?;
            }
            tx.commit()
        })()
        .map_err(|e: rusqlite::Error| e.to_string())
    }

    // ---- What the user does ----

    /// Asks the Home to do something (`send_text`, `react`… with the engine's own arguments), now
    /// or when it answers: the request's ID, to follow it in `outbox`.
    pub fn send(&self, method: &str, args: Value) -> Result<String, String> {
        if self.home().is_none() {
            return Err("this device follows no Home".into());
        }
        if !ops::allowed(method) {
            return Err(format!("{method} can't be done through the Home"));
        }
        let args = args.to_string();
        if args.len() > ops::MAX_ARGS {
            return Err("too long".into());
        }
        let op = random_id();
        self.inbox
            .db()
            .execute("INSERT INTO home_outbox (op, method, args, created) VALUES (?, ?, ?, ?)", params![op, method, args, crate::inbox::now_ms()])
            .map_err(|e| e.to_string())?;
        self.wake();
        Ok(op)
    }

    /// What waits, and what was done lately, the oldest first: `[{op, method, args, created,
    /// state, result, error}]`. "waiting" is shown as such: a message is never said sent before
    /// the Home said so.
    pub fn outbox(&self) -> Value {
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare("SELECT op, method, args, created, state, result, error FROM home_outbox ORDER BY n") else { return json!([]) };
        let rows = st.query_map([], |r| {
            let parsed = |s: String| serde_json::from_str::<Value>(&s).unwrap_or(Value::Null);
            Ok(json!({ "op": r.get::<_, String>(0)?, "method": r.get::<_, String>(1)?, "args": parsed(r.get(2)?), "created": r.get::<_, i64>(3)?,
                       "state": r.get::<_, String>(4)?, "result": parsed(r.get(5)?), "error": r.get::<_, String>(6)? }))
        });
        rows.map(|r| r.flatten().collect()).unwrap_or_else(|_| json!([]))
    }

    /// Takes back a request that never left.
    pub fn cancel(&self, op: &str) -> bool {
        self.inbox.db().execute("DELETE FROM home_outbox WHERE op = ? AND state = 'waiting' AND tried = 0", [op]).unwrap_or(0) > 0
    }

    /// The next request to send, marked as having left before it does.
    fn next_op(&self) -> Result<Option<(String, String, Value)>, String> {
        let now = crate::inbox::now_ms();
        let db = self.inbox.db();
        let next = || -> rusqlite::Result<Option<(String, String, Value)>> {
            db.execute("DELETE FROM home_outbox WHERE state = 'done' AND created < ?", [now - KEEP_DONE_MS])?;
            // Too old: a message of last week isn't what the user wants sent now, and the Home
            // forgets its side later than this.
            db.execute("UPDATE home_outbox SET state = CASE WHEN tried THEN 'uncertain' ELSE 'expired' END WHERE state = 'waiting' AND created < ?", [now - ops::GIVE_UP_MS])?;
            let found: Option<(String, String, String)> =
                db.query_row("SELECT op, method, args FROM home_outbox WHERE state = 'waiting' ORDER BY n LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
            let Some((op, method, args)) = found else { return Ok(None) };
            db.execute("UPDATE home_outbox SET tried = 1 WHERE op = ?", [&op])?;
            Ok(Some((op, method, serde_json::from_str(&args).unwrap_or(Value::Null))))
        };
        next().map_err(|e| e.to_string())
    }

    fn settle(&self, op: &str, state: &str, result: &Value, error: &str) -> Result<(), String> {
        let state = if matches!(state, "done" | "failed" | "uncertain") { state } else { "uncertain" };
        let n = self
            .inbox
            .db()
            .execute("UPDATE home_outbox SET state = ?, result = ?, error = ? WHERE op = ? AND state = 'waiting'", params![state, result.to_string(), error, op])
            .map_err(|e| e.to_string())?;
        if n > 0 {
            self.inbox.emit("home", "", "", "", Some(json!({ "state": "outbox", "op": op })));
        }
        Ok(())
    }

    // ---- What is read from the Home on demand ----

    fn get(&self, what: &str, args: Value, t: Duration) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let mut st = self.st();
            let asks = st.asks.clone().ok_or("the Home is offline")?;
            st.replies.insert(id, tx);
            if asks.send(Msg::Get { id, what: what.into(), args }).is_err() {
                st.replies.remove(&id);
                return Err("the Home is offline".into());
            }
        }
        let r = rx.recv_timeout(t).unwrap_or_else(|_| Err("the Home did not answer in time".into()));
        self.st().replies.remove(&id);
        r
    }

    /// Gets the messages before the oldest one here: how many came. Blocks.
    pub fn older(&self, room: &str, limit: i64) -> Result<usize, String> {
        let (oldest, same): (Option<i64>, i64) = self
            .inbox
            .db()
            .query_row("SELECT MIN(ts), COUNT(*) FROM event WHERE room_id = ?1 AND ts = (SELECT MIN(ts) FROM event WHERE room_id = ?1)", [room], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        // That very time included: others of the same time may be missing here.
        let args = json!({ "room_id": room, "before_ts": oldest.map_or(0, |o| o + 1), "limit": limit.clamp(1, 400) + same });
        let page = self.get("history", args, Duration::from_secs(60))?;
        let ids: Vec<&str> = page["rows"]["event"].as_array().into_iter().flatten().filter_map(|e| e["event_id"].as_str()).collect();
        let mut new = 0;
        for id in &ids {
            new += usize::from(!self.has("event", "event_id", id)?);
        }
        if !self.has("home_room", "room_id", room)? || !self.inbox.import_room_rows(room, &page["rows"]) {
            return Err("not written".into());
        }
        self.marks(&page)?;
        Ok(new)
    }

    /// The file of a picture, a video or a voice note, fetched from the Home the first time. Blocks.
    pub fn media(&self, uri: &str) -> Result<String, String> {
        if let Some(p) = self.inbox.media_file(uri) {
            return Ok(p);
        }
        use base64::Engine as _;
        let mut data = Vec::new();
        loop {
            let v = self.get("media", json!({ "uri": uri, "offset": data.len() }), Duration::from_secs(300))?;
            let size = v["size"].as_u64().unwrap_or(0);
            if size > MEDIA_MAX {
                return Err("too large".into());
            }
            let piece = base64::engine::general_purpose::STANDARD.decode(v["data"].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
            let end = piece.is_empty();
            data.extend(piece);
            if data.len() as u64 >= size {
                return self.inbox.save_media(uri, &data, "", v["name"].as_str().unwrap_or("")).map(|(_, p)| p).map_err(|e| e.to_string());
            }
            if end {
                return Err("the file changed on the Home".into());
            }
        }
    }

    // ---- For the user ----

    /// `{state, name, via, heard_ms, waiting, accounts}`. The app says that the Home doesn't
    /// answer when `heard_ms` is 5 minutes old.
    pub fn status(&self) -> Value {
        let waiting: i64 = self.inbox.db().query_row("SELECT COUNT(*) FROM home_outbox WHERE state = 'waiting'", [], |r| r.get(0)).unwrap_or(0);
        let accounts: Value = self.inbox.setting("home.accounts").and_then(|a| serde_json::from_str(&a).ok()).unwrap_or(json!([]));
        let name = self.home().map(|h| h.name).unwrap_or_default();
        let st = self.st();
        json!({ "state": st.phase, "name": name, "via": st.via, "heard_ms": st.heard_ms, "waiting": waiting, "accounts": accounts })
    }

    /// Leaves the Home. `erase`: its chats go from this device too. What still waited is not sent.
    pub fn forget(&self, erase: bool) -> Result<(), String> {
        self.stop();
        // The loop ends by itself; nothing is written for the Home after it.
        for _ in 0..250 {
            if !self.st().running {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if erase {
            self.keep_only(Some(vec![]), &mut vec![])?;
        }
        for k in ["home.host", "home.epoch", "home.cursor", "home.accounts", "home.fails"] {
            self.inbox.set_setting(k, "");
        }
        self.inbox.db().execute("DELETE FROM home_outbox", []).map_err(|e| e.to_string())?;
        self.st().phase = "none";
        self.inbox.emit("home", "", "", "", Some(json!({ "state": "none" })));
        Ok(())
    }
}
