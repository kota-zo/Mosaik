//! The Home's side: the only one connected to the networks, with as many clients as its plan has.
//!
//! Each client has a connection of its own (the local network, else its room of the relay) and a
//! place in the journal (journal.rs). The Home sends what follows that place one piece at a time,
//! each waiting for the client's word that it is stored: a client that drops loses nothing, and
//! a slow one holds up nobody.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use super::*;
use crate::engine::Engine;
use crate::link::device_id;
use crate::link::noise::{self, Handshake};
use crate::premium::AppTier;

const OFFER_TTL: Duration = Duration::from_secs(120);
/// How many handshakes may be going on at once: anyone on the network can start one.
const DOORS: usize = 16;
/// What one client may have the Home do at once.
const AT_ONCE: usize = 16;
/// How long a revoked client that comes back is still told so.
const TELL_REVOKED_MS: i64 = 30 * 24 * 3600 * 1000;
/// A piece of a picture, a video or a voice note.
const MEDIA_PIECE: u64 = 512 << 10;

/// How a Home runs.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Its name, as the clients show it.
    pub name: String,
    /// The relay's address ("": the default one; "off": the local network only).
    pub relay: String,
    /// Whether to listen on the local network.
    pub lan: bool,
    /// The port there (0: `PORT`, or the next free one).
    pub port: u16,
    /// Addresses (`IP:port`) to give the clients instead of this computer's own (a VPN's).
    pub advertise: Vec<String>,
    /// What tells this computer from another one: the same logins must never run on two.
    pub machine: String,
}

/// How many devices a plan has. Never paid for: revoking one, the relay, getting one's accounts
/// and messages back.
pub fn device_limit(tier: AppTier) -> usize {
    match tier {
        AppTier::Free => 2,
        AppTier::Plus => 5,
        // "No practical limit".
        AppTier::Premium | AppTier::ExtraPrivacy => 50,
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
struct Device {
    id: String,
    name: String,
    platform: String,
    /// Its long-term public key (hex).
    key: String,
    /// The relay room both use.
    room: String,
    added_ms: i64,
    #[serde(default)]
    last_ms: i64,
    /// When it was revoked (0: it wasn't).
    #[serde(default)]
    revoked_ms: i64,
}

enum Out {
    Msg(Msg),
    /// Says why, then closes.
    Bye(&'static str),
}

struct Conn {
    tx: mpsc::UnboundedSender<Out>,
    serial: u64,
    via: &'static str,
    paused: bool,
}

struct Offer {
    one_time: Keypair,
    code: [u8; 16],
    expires: Instant,
    tries: u8,
    /// The device that used this QR code: it serves one.
    used_by: Option<String>,
}

/// A pairing waiting for the user's word on the Home.
struct Ask {
    code: String,
    name: String,
    platform: String,
    answer: oneshot::Sender<bool>,
}

#[derive(Default)]
struct State {
    port: Option<u16>,
    offer: Option<Offer>,
    ask: Option<Ask>,
    /// How the last pairing ended.
    outcome: Option<Value>,
    conns: HashMap<String, Conn>,
    /// Devices with a loop waiting on the relay: one each (two would throw each other out).
    waiting: HashSet<String>,
}

pub struct Host {
    engine: Arc<Engine>,
    inbox: Arc<Inbox>,
    rt: tokio::runtime::Handle,
    opts: Options,
    key: Keypair,
    epoch: String,
    st: Mutex<State>,
    /// One change of the devices' list at a time.
    list: Mutex<()>,
    serial: AtomicU64,
    /// The journal's last number: what the connections wait on.
    head: watch::Sender<i64>,
    /// Moves when a device came, went or connected (remembered, unlike a `Notify`).
    moved: watch::Sender<u64>,
    stopping: watch::Sender<bool>,
    accounts_due: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    pub(super) limit: AtomicUsize,
    /// Tests: what does the clients' requests, instead of the engine.
    #[cfg(test)]
    pub(super) act: Mutex<Option<Act>>,
}

#[cfg(test)]
pub(super) type Act = Arc<dyn Fn(&str, &Value) -> Result<Value, String> + Send + Sync>;

/// Said when a Home's data is opened on another computer.
pub const OTHER_MACHINE: &str = "This Home's data comes from another computer";
/// The state of a message that was leaving when the Home stopped. Never sent again by itself.
pub const MAYBE_SENT: &str = "Mosaik Home stopped while sending this message: it may have arrived. Check before sending it again.";

impl Host {
    /// Makes this engine a Home's. Before `Engine::start`: refused (`OTHER_MACHINE`) when its
    /// logins were last used on another computer, which may still be running them. `takeover`:
    /// the user says it no longer does.
    pub fn open(engine: Arc<Engine>, opts: Options, takeover: bool) -> Result<Arc<Host>, String> {
        let inbox = engine.inbox.clone();
        let e = |e: rusqlite::Error| e.to_string();
        journal::setup(&inbox).map_err(e)?;
        ops::setup(&inbox).map_err(e)?;
        match journal::meta(&inbox, "machine") {
            Some(m) if m != opts.machine && !takeover => return Err(OTHER_MACHINE.into()),
            Some(m) if m == opts.machine && !takeover => {}
            _ => {
                journal::set_meta(&inbox, "machine", &opts.machine).map_err(e)?;
                // This data may be an older copy: the clients' places in the journal, taken on
                // the other computer, mean nothing here.
                if takeover {
                    journal::set_meta(&inbox, "epoch", &random_id()).map_err(e)?;
                }
            }
        }
        journal::prune(&inbox).map_err(e)?;
        ops::prune(&inbox).map_err(e)?;
        // The engine answers a request once the message is stored, before the network took it.
        // No network is connected yet: what is still leaving is from the last run.
        let leaving: Vec<String> = {
            let db = inbox.db();
            let mut st = db.prepare("SELECT event_id FROM event WHERE status = 'pending'").map_err(e)?;
            st.query_map([], |r| r.get(0)).and_then(|r| r.collect()).map_err(e)?
        };
        for event in leaving {
            inbox.sent(&event, None, Some(MAYBE_SENT));
        }
        let head = journal::head(&inbox).map_err(e)?;
        Ok(Arc::new(Host {
            rt: engine.rt.handle().clone(),
            key: my_key(&inbox),
            epoch: journal::meta(&inbox, "epoch").ok_or("no journal")?,
            engine,
            inbox,
            opts,
            st: Mutex::default(),
            list: Mutex::default(),
            serial: AtomicU64::new(1),
            head: watch::Sender::new(head),
            moved: watch::Sender::new(0),
            stopping: watch::Sender::new(false),
            accounts_due: Default::default(),
            #[cfg(test)]
            limit: AtomicUsize::new(0),
            #[cfg(test)]
            act: Mutex::default(),
        }))
    }

    /// Opens to the clients.
    pub fn start(self: &Arc<Self>) {
        if self.opts.lan {
            self.listen();
        }
        for d in self.devices() {
            self.wait_on_relay(d.id);
        }
        self.tick();
    }

    /// Tells the clients and closes, waiting a little for them to hear it. What they ask
    /// meanwhile waits on their side.
    pub fn stop(&self) {
        self.stopping.send_replace(true);
        {
            let mut st = self.st();
            st.ask = None;
            for c in st.conns.values() {
                let _ = c.tx.send(Out::Bye("stopping"));
            }
        }
        for _ in 0..100 {
            if self.st().conns.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The engine's listener passes every change here: the clients hear of it at once rather
    /// than at the next look at the journal, which alone decides what they get.
    pub fn on_change(self: &Arc<Self>, change: &str) {
        self.look();
        // Only the kind is read: a change of the accounts goes as their list.
        if (change.contains("\"accounts\"") || change.contains("\"bridge_state\"")) && !self.accounts_due.swap(true, Ordering::Relaxed) {
            let me = Arc::downgrade(self);
            self.rt.spawn(async move {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if let Some(me) = me.upgrade() {
                    me.accounts_due.store(false, Ordering::Relaxed);
                    let m2 = me.clone();
                    let _ = tokio::task::spawn_blocking(move || m2.tell_accounts(None)).await;
                }
            });
        }
    }

    fn st(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn moved(&self) {
        self.moved.send_modify(|n| *n += 1);
    }

    /// Looks at the journal's last number, and wakes the connections if it moved.
    fn look(&self) {
        if let Ok(h) = journal::head(&self.inbox) {
            self.head.send_if_modified(|old| std::mem::replace(old, h) != h);
        }
    }

    fn tick(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let mut stop = self.stopping.subscribe();
        self.rt.spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(1));
            let mut n = 0u64;
            loop {
                tokio::select! {
                    _ = every.tick() => {}
                    _ = stop.wait_for(|s| *s) => return,
                }
                let Some(me) = me.upgrade() else { return };
                n += 1;
                let _ = tokio::task::spawn_blocking(move || {
                    me.look();
                    if n.is_multiple_of(60) {
                        me.look_at_plan();
                    }
                    if n.is_multiple_of(6 * 3600) {
                        for r in [journal::prune(&me.inbox), ops::prune(&me.inbox)] {
                            if let Err(e) = r {
                                log::warn!("home: old entries were not dropped: {e}");
                            }
                        }
                    }
                })
                .await;
            }
        });
    }

    // ---- The devices ----

    fn all_devices(&self) -> Vec<Device> {
        self.inbox.setting("home.devices").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    /// Those not revoked, in the order their places are given.
    fn devices(&self) -> Vec<Device> {
        self.all_devices().into_iter().filter(|d| d.revoked_ms == 0).collect()
    }

    /// Changes the list, one change at a time.
    fn edit<T>(&self, f: impl FnOnce(&mut Vec<Device>) -> T) -> Result<T, String> {
        let _one = self.list.lock().unwrap_or_else(|e| e.into_inner());
        let mut l = self.all_devices();
        let r = f(&mut l);
        let now = crate::inbox::now_ms();
        l.retain(|d| d.revoked_ms == 0 || now - d.revoked_ms < TELL_REVOKED_MS);
        self.inbox.try_set_setting("home.devices", &serde_json::to_string(&l).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok(r)
    }

    /// How many devices this Home's plan has.
    pub fn limit(&self) -> usize {
        #[cfg(test)]
        if self.limit.load(Ordering::Relaxed) > 0 {
            return self.limit.load(Ordering::Relaxed);
        }
        device_limit(crate::premium::app_tier(&self.engine.dir))
    }

    /// Whether a device is over the plan's number. It stays paired and loses nothing.
    fn paused(&self, id: &str) -> bool {
        self.devices().iter().position(|d| d.id == id).is_none_or(|i| i >= self.limit())
    }

    /// The plan changed: a device whose place changed connects again to hear of it.
    fn look_at_plan(&self) {
        let limit = self.limit();
        let list = self.devices();
        for (id, c) in &self.st().conns {
            let paused = list.iter().position(|d| d.id == *id).is_none_or(|i| i >= limit);
            if paused != c.paused {
                let _ = c.tx.send(Out::Bye("plan"));
            }
        }
    }

    /// The devices, for the user.
    pub fn devices_json(&self) -> Value {
        let limit = self.limit();
        let st = self.st();
        self.devices()
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let c = st.conns.get(&d.id);
                json!({ "id": d.id, "name": d.name, "platform": d.platform, "online": c.is_some(), "via": c.map_or("", |c| c.via),
                        "paused": i >= limit, "added_ms": d.added_ms, "last_ms": d.last_ms })
            })
            .collect()
    }

    /// Drops a device at once: its connection closes, its key opens nothing any more.
    pub fn revoke(&self, id: &str) -> Result<(), String> {
        let found = self.edit(|l| {
            l.iter_mut().find(|d| d.id == id && d.revoked_ms == 0).map(|d| d.revoked_ms = crate::inbox::now_ms())
        })?;
        found.ok_or("no such device")?;
        if let Some(c) = self.st().conns.remove(id) {
            let _ = c.tx.send(Out::Bye("revoked"));
        }
        // What it asked is no longer needed.
        let _ = self.inbox.db().execute("DELETE FROM home_op WHERE device = ? AND state <> 'running'", [id]);
        self.moved();
        // A place may be free for a paused one.
        self.look_at_plan();
        Ok(())
    }

    /// Gives a device the first place: after a plan ended, the user chooses those that stay.
    pub fn keep_first(&self, id: &str) -> Result<(), String> {
        let found = self.edit(|l| {
            let i = l.iter().position(|d| d.id == id && d.revoked_ms == 0)?;
            let d = l.remove(i);
            l.insert(0, d);
            Some(())
        })?;
        found.ok_or("no such device")?;
        self.look_at_plan();
        Ok(())
    }

    fn active(&self, id: &str, serial: u64) -> bool {
        self.st().conns.get(id).is_some_and(|c| c.serial == serial)
    }

    // ---- Pairing ----

    /// A QR code's text for a new device, good for one device and two minutes. What follows is
    /// in `pairing`.
    pub fn pair_offer(self: &Arc<Self>) -> Result<String, String> {
        let limit = self.limit();
        if self.devices().len() >= limit {
            return Err(format!("this Home's plan has {limit} devices: revoke one first"));
        }
        let one_time = Keypair::generate();
        let code: [u8; 16] = random();
        let room = random_id();
        let qr = QrOffer { proto: PROTOCOL, key: one_time.public, code, room: room.clone(), addrs: self.addrs(), name: clean_name(&self.opts.name), expires_s: unix_s() + OFFER_TTL.as_secs() };
        {
            let mut st = self.st();
            st.offer = Some(Offer { one_time, code, expires: Instant::now() + OFFER_TTL, tries: 0, used_by: None });
            st.ask = None;
            st.outcome = None;
        }
        // The client may be on another network.
        if self.opts.relay != "off" {
            let me = self.clone();
            self.rt.spawn(async move {
                let wait = async {
                    let mut p = Pipe::connect_relay(&relay_of(&me.opts.relay), &room, "pc").await?;
                    let first = relay_first(&mut p).await?;
                    Ok::<_, String>((p, first))
                };
                if let Ok(Ok((p, first))) = tokio::time::timeout(OFFER_TTL, wait).await {
                    me.accept(p, first).await;
                }
            });
        }
        Ok(qr_text(&qr))
    }

    /// Where the pairing is: `{state: "none" | "waiting" | "confirm" (code, name, platform) |
    /// "paired" (name) | "failed" (why)}`.
    pub fn pairing(&self) -> Value {
        let st = self.st();
        if let Some(a) = &st.ask {
            return json!({ "state": "confirm", "code": a.code, "name": a.name, "platform": a.platform });
        }
        if let Some(o) = &st.outcome {
            return o.clone();
        }
        match &st.offer {
            Some(o) if Instant::now() < o.expires => json!({ "state": "waiting" }),
            Some(_) => json!({ "state": "failed", "why": "expired" }),
            None => json!({ "state": "none" }),
        }
    }

    /// The user compared the codes: whether the device is theirs.
    pub fn pair_answer(&self, yes: bool) -> Result<(), String> {
        let ask = self.st().ask.take().ok_or("no device is waiting")?;
        ask.answer.send(yes).map_err(|_| "the device left".to_string())
    }

    /// Gives up on the QR code shown.
    pub fn pair_cancel(&self) {
        let mut st = self.st();
        st.offer = None;
        st.ask = None;
    }

    async fn pair(self: &Arc<Self>, mut p: Pipe, m1: &[u8]) -> Result<(), String> {
        let (one_time, code) = {
            let mut st = self.st();
            let o = st.offer.as_mut().ok_or("no QR code on screen")?;
            if Instant::now() > o.expires || o.tries >= 3 {
                return Err("the QR code expired".into());
            }
            (o.one_time.clone(), o.code)
        };
        let wrong = |e: String| {
            if let Some(o) = self.st().offer.as_mut().filter(|o| o.code == code) {
                o.tries += 1;
            }
            e
        };
        let mut hs = Handshake::pair_responder(&one_time, &code)?;
        hs.read(m1).map_err(wrong)?;
        p.send(&hs.write(b"")?).await?;
        hs.read(&p.recv_data(STEP).await?).map_err(wrong)?;
        let ch = hs.finish()?;
        let (hash, key) = (ch.hash.clone(), ch.remote_static.clone());
        let id = device_id(&key);
        let mut s = Secure { p, ch };
        let (name, platform) = match s.recv_in(STEP).await? {
            Msg::Hello { v, name, platform, key: k } if v >= 1 && key32(&k).is_some_and(|k| k[..] == key[..]) => (clean_name(&name), clean_name(&platform)),
            _ => return Err("not a Mosaik device".into()),
        };
        // One device per QR code. Another one shows that the code got out: neither is kept.
        let used = {
            let mut st = self.st();
            match st.offer.as_mut().filter(|o| o.code == code) {
                None => Some(("used", None)),
                Some(o) => match o.used_by.clone() {
                    None => {
                        o.used_by = Some(id.clone());
                        None
                    }
                    Some(u) if u == id => Some(("used", None)),
                    Some(u) => {
                        st.offer = None;
                        st.ask = None;
                        st.outcome = Some(json!({ "state": "failed", "why": "leaked" }));
                        Some(("leaked", Some(u)))
                    }
                },
            }
        };
        if let Some((why, first)) = used {
            let _ = s.send(&Msg::Reject { why: why.into() }).await;
            if let Some(first) = first {
                log::warn!("home: a second device used the QR code: neither is kept");
                let _ = self.revoke(&first);
            }
            return Err(format!("the QR code was already used ({why})"));
        }
        s.send(&Msg::Hello { v: PROTOCOL, name: clean_name(&self.opts.name), platform: super::platform().into(), key: hex(&self.key.public) }).await?;
        let shown = noise::sas(&hash, &key, &self.key.public);
        let (tx, rx) = oneshot::channel();
        {
            let mut st = self.st();
            if st.offer.as_ref().is_none_or(|o| o.code != code) {
                return Err("the QR code was replaced".into());
            }
            st.ask = Some(Ask { code: shown.clone(), name: name.clone(), platform: platform.clone(), answer: tx });
        }
        let end = |why: &str| {
            let mut st = self.st();
            // Only this pairing's own state: another QR code may be on screen by now.
            if st.offer.as_ref().is_some_and(|o| o.code == code) {
                st.ask = None;
                st.outcome = Some(json!({ "state": "failed", "why": why }));
            }
        };
        let why = tokio::select! {
            a = rx => match a {
                Ok(true) => "",
                Ok(false) => "refused",
                // Another device used the code, or the user gave up.
                Err(_) => "expired",
            },
            _ = tokio::time::sleep(CONFIRM_TTL) => "expired",
            // It has nothing to say until then: it left.
            _ = s.recv() => "closed",
        };
        if !why.is_empty() {
            end(why);
            let _ = s.send(&Msg::Reject { why: why.into() }).await;
            return Err(format!("not paired: {why}"));
        }
        let now = crate::inbox::now_ms();
        let device = Device { id: id.clone(), name: name.clone(), platform, key: hex(&key), room: random_id(), added_ms: now, last_ms: now, revoked_ms: 0 };
        let room = device.room.clone();
        let limit = self.limit();
        let kept = self.edit(|l| {
            l.retain(|d| d.id != id);
            let fits = l.iter().filter(|d| d.revoked_ms == 0).count() < limit;
            if fits {
                l.push(device);
            }
            fits
        });
        if kept != Ok(true) {
            end("plan");
            let _ = s.send(&Msg::Reject { why: "plan".into() }).await;
            return Err("no place left".into());
        }
        // The device says when it has stored this Home; without that word it isn't kept, and the
        // user is told to start again rather than left with a device that doesn't work.
        let stored = match s.send(&Msg::Accepted { room, addrs: self.addrs(), relay: self.own_relay() }).await {
            Ok(()) => matches!(s.recv_in(STEP).await, Ok(Msg::Stored)),
            Err(_) => false,
        };
        if !stored {
            let _ = self.edit(|l| l.retain(|d| d.id != id));
            end("closed");
            return Err("the device left before the end".into());
        }
        {
            let mut st = self.st();
            if st.offer.as_ref().is_some_and(|o| o.code == code) {
                st.outcome = Some(json!({ "state": "paired", "name": name, "device": id }));
            }
        }
        log::info!("home: a device was paired");
        self.wait_on_relay(id);
        self.moved();
        Ok(())
    }

    /// The relay to use, when it isn't the default one: the clients must use it too.
    fn own_relay(&self) -> String {
        if self.opts.relay == "off" { String::new() } else { self.opts.relay.clone() }
    }

    // ---- Connections ----

    fn addrs(&self) -> Vec<String> {
        if !self.opts.advertise.is_empty() {
            return valid_addrs(self.opts.advertise.clone());
        }
        match (self.st().port, crate::link::pipe::lan_ip()) {
            (Some(port), Some(ip)) => vec![format!("{ip}:{port}")],
            _ => vec![],
        }
    }

    /// The port it listens on, once it does.
    pub fn port(&self) -> Option<u16> {
        self.st().port
    }

    fn listen(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let (first, tries) = if self.opts.port == 0 { (PORT, 10) } else { (self.opts.port, 1) };
        let mut stop = self.stopping.subscribe();
        let (tx, rx) = std::sync::mpsc::channel();
        self.rt.spawn(async move {
            let mut bound = None;
            for port in first..first.saturating_add(tries) {
                if let Ok(l) = tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
                    bound = Some((l, port));
                    break;
                }
            }
            let _ = tx.send(bound.as_ref().map(|b| b.1));
            let Some((l, _)) = bound else { return };
            let doors = Arc::new(tokio::sync::Semaphore::new(DOORS));
            loop {
                let got = tokio::select! {
                    a = l.accept() => a,
                    _ = stop.wait_for(|s| *s) => return,
                };
                let Ok((s, from)) = got else {
                    // Out of file descriptors, say: not in a tight loop.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                // Never from the internet, whatever this computer's addresses are.
                if !near(from.ip()) {
                    continue;
                }
                let Ok(door) = doors.clone().try_acquire_owned() else { continue };
                let Some(me) = me.upgrade() else { return };
                tokio::spawn(async move {
                    let mut p = Pipe::tcp(s);
                    let first = p.recv_data(STEP).await;
                    drop(door);
                    if let Ok(first) = first {
                        me.accept(p, first).await;
                    }
                });
            }
        });
        let port = rx.recv_timeout(Duration::from_secs(3)).ok().flatten();
        if port.is_none() {
            log::warn!("home: no port to listen on: the relay only");
        }
        self.st().port = port;
    }

    async fn accept(self: Arc<Self>, p: Pipe, first: Vec<u8>) {
        let r = match first.split_first() {
            Some((&PAIR, m1)) => self.pair(p, m1).await,
            Some((&BACK, m1)) => self.session(p, m1).await,
            _ => Err("not a Mosaik device".into()),
        };
        if let Err(e) = r {
            log::info!("home: a connection ended: {e}");
        }
    }

    /// Waits for a client in its room of the relay whenever it isn't connected.
    fn wait_on_relay(self: &Arc<Self>, id: String) {
        if self.opts.relay == "off" || !self.st().waiting.insert(id.clone()) {
            return;
        }
        let weak: Weak<Self> = Arc::downgrade(self);
        let mut moved = self.moved.subscribe();
        let mut stop = self.stopping.subscribe();
        self.rt.spawn(async move {
            let mut wait = 5u64;
            loop {
                let Some(me) = weak.upgrade() else { return };
                moved.mark_unchanged();
                let Some(d) = me.devices().into_iter().find(|d| d.id == id) else {
                    me.st().waiting.remove(&id);
                    return;
                };
                if *me.stopping.borrow() {
                    return;
                }
                if me.st().conns.contains_key(&id) {
                    drop(me);
                    tokio::select! {
                        _ = moved.changed() => {}
                        _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                        _ = stop.wait_for(|s| *s) => return,
                    }
                    continue;
                }
                let since = Instant::now();
                let joined = async {
                    let mut p = Pipe::connect_relay(&relay_of(&me.opts.relay), &d.room, "pc").await?;
                    let first = relay_first(&mut p).await?;
                    Ok::<_, String>((p, first))
                };
                // Connected meanwhile on the local network, or revoked: looked at again. Another
                // device's coming and going is no reason to leave the room.
                let concerned = async {
                    while moved.changed().await.is_ok() {
                        if me.st().conns.contains_key(&id) || !me.devices().iter().any(|x| x.id == id) {
                            break;
                        }
                    }
                };
                let got = tokio::select! {
                    r = joined => Some(r),
                    _ = concerned => None,
                    _ = stop.wait_for(|s| *s) => return,
                };
                match got {
                    None => continue,
                    Some(Ok((p, first))) => {
                        wait = 5;
                        // This loop is the one connection of this side of the room: it goes on
                        // once the session ended.
                        me.accept(p, first).await;
                    }
                    Some(Err(_)) => {
                        // One that held for a while (a sleep, another network) is joined again soon.
                        if since.elapsed() > Duration::from_secs(60) {
                            wait = 5;
                        }
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
                            _ = moved.changed() => {}
                            _ = stop.wait_for(|s| *s) => return,
                        }
                        wait = (wait * 2).min(300);
                    }
                }
            }
        });
    }

    /// A paired client's connection, until it ends.
    async fn session(self: &Arc<Self>, mut p: Pipe, m1: &[u8]) -> Result<(), String> {
        // Its first message only opens with its key, and says nothing of who it is: each known
        // key is tried (a few at most).
        let mut found = None;
        for d in self.all_devices() {
            let Some(k) = key32(&d.key) else { continue };
            let mut hs = Handshake::reconnect(&self.key, &k, false)?;
            if hs.read(m1).is_ok() {
                found = Some((d, hs));
                break;
            }
        }
        let (d, mut hs) = found.ok_or("not a device of this Home")?;
        let via = p.via();
        p.send(&hs.write(b"")?).await?;
        let mut s = Secure { p, ch: hs.finish()? };
        // Before this message opens, the first one may be an old one sent again by someone in
        // the middle: nothing is touched until then.
        let Msg::Open { v, epoch, cursor } = s.recv_in(STEP).await? else { return Err("unexpected message".into()) };
        // Read again: it may have been revoked while this was going on.
        let revoked = !self.devices().iter().any(|x| x.id == d.id);
        if revoked || v < 1 {
            return s.send(&Msg::Bye { why: if revoked { "revoked" } else { "outdated" }.into() }).await;
        }
        let paused = self.paused(&d.id);
        s.send(&Msg::Welcome { v: PROTOCOL, epoch: self.epoch.clone(), paused, addrs: self.addrs(), relay: self.own_relay() }).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let serial = self.serial.fetch_add(1, Ordering::Relaxed);
        {
            let mut st = self.st();
            if *self.stopping.borrow() {
                return Ok(());
            }
            if let Some(old) = st.conns.insert(d.id.clone(), Conn { tx: tx.clone(), serial, via, paused }) {
                let _ = old.tx.send(Out::Bye("replaced"));
            }
        }
        // Revoked between the look above and here.
        if !self.devices().iter().any(|x| x.id == d.id) {
            let _ = tx.send(Out::Bye("revoked"));
        }
        self.moved();
        let r = self.talk(&mut s, rx, &tx, &d.id, serial, paused, (epoch, cursor)).await;
        {
            let mut st = self.st();
            if st.conns.get(&d.id).is_some_and(|c| c.serial == serial) {
                st.conns.remove(&d.id);
            }
        }
        let _ = self.edit(|l| l.iter_mut().filter(|x| x.id == d.id).for_each(|x| x.last_ms = crate::inbox::now_ms()));
        self.moved();
        r
    }

    #[allow(clippy::too_many_arguments)]
    async fn talk(self: &Arc<Self>, s: &mut Secure, mut rx: mpsc::UnboundedReceiver<Out>, tx: &mpsc::UnboundedSender<Out>, id: &str, serial: u64, paused: bool, at: (String, i64)) -> Result<(), String> {
        let mut head = self.head.subscribe();
        let mut feed = if paused {
            None
        } else {
            let (me, tx) = (self.clone(), tx.clone());
            self.rt.spawn_blocking(move || me.tell_accounts(Some(&tx)));
            Some(self.feed(at).await?)
        };
        let busy = Arc::new(AtomicUsize::new(0));
        let (mut n, mut waiting) = (0u64, false);
        let mut ping = tokio::time::interval(PING);
        ping.tick().await;
        let mut heard = Instant::now();
        loop {
            if !waiting && let Some(f) = feed.take() {
                let (me, dev) = (self.clone(), id.to_string());
                let (f, piece) = tokio::task::spawn_blocking(move || f.next(&me.inbox, &dev)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
                feed = Some(f);
                if let Some((items, keep, upto)) = piece {
                    // Revoked while it was read: not one more message.
                    if !self.active(id, serial) {
                        waiting = true;
                        continue;
                    }
                    n += 1;
                    s.send(&Msg::Batch { n, items, keep, upto }).await?;
                    waiting = true;
                }
            }
            tokio::select! {
                // What this side has to say first: a revocation before anything else.
                biased;
                o = rx.recv() => match o {
                    // Revoked meanwhile: what was already on its way stays here.
                    Some(Out::Msg(m)) => if self.active(id, serial) { s.send(&m).await? },
                    Some(Out::Bye(why)) => {
                        let _ = s.send(&Msg::Bye { why: why.into() }).await;
                        return Ok(());
                    }
                    None => return Ok(()),
                },
                m = s.recv() => {
                    let m = m?;
                    heard = Instant::now();
                    match m {
                        Msg::Ack { n: got } if got == n => waiting = false,
                        Msg::Ping => s.send(&Msg::Pong).await?,
                        Msg::Op { op, method, args } => self.op(id, serial, paused, &busy, tx, op, method, args),
                        Msg::Get { id: ask, what, args } => self.get(id, serial, paused, &busy, tx, ask, what, args),
                        _ => {}
                    }
                }
                _ = head.changed(), if !waiting && !paused => {}
                _ = ping.tick() => {
                    if heard.elapsed() > SILENCE {
                        return Err("the device no longer answers".into());
                    }
                    s.send(&Msg::Ping).await?;
                }
            }
        }
    }

    /// Where to start: what follows the client's place, else a snapshot.
    async fn feed(self: &Arc<Self>, (epoch, cursor): (String, i64)) -> Result<Feed, String> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            if journal::follows(&me.inbox, &epoch, cursor)? {
                return Ok(Feed::Live(cursor));
            }
            let (head, rooms) = journal::chats(&me.inbox)?;
            Ok(Feed::Snapshot { keep: rooms.clone(), rooms: rooms.into(), head })
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e: rusqlite::Error| e.to_string())
    }

    #[allow(clippy::too_many_arguments)]
    fn op(self: &Arc<Self>, id: &str, serial: u64, paused: bool, busy: &Arc<AtomicUsize>, tx: &mpsc::UnboundedSender<Out>, op: String, method: String, args: Value) {
        let (me, dev, tx, busy) = (self.clone(), id.to_string(), tx.clone(), busy.clone());
        let full = busy.fetch_add(1, Ordering::Relaxed) >= AT_ONCE;
        self.rt.spawn_blocking(move || {
            let a = if paused || full {
                ops::Answer::retry(if paused { "paused" } else { "busy" })
            } else if !me.active(&dev, serial) || *me.stopping.borrow() {
                ops::Answer::retry("closed")
            } else {
                me.do_op(&dev, &op, &method, &args)
            };
            busy.fetch_sub(1, Ordering::Relaxed);
            let _ = tx.send(Out::Msg(Msg::OpResult { op, state: a.state, result: a.result, error: a.error }));
        });
    }

    fn do_op(&self, device: &str, op: &str, method: &str, args: &Value) -> ops::Answer {
        #[cfg(test)]
        if let Some(act) = self.act.lock().unwrap().clone() {
            return ops::run_with(&self.inbox, device, op, method, args, |m, a| act(m, a));
        }
        ops::run(&self.engine, device, op, method, args)
    }

    #[allow(clippy::too_many_arguments)]
    fn get(self: &Arc<Self>, id: &str, serial: u64, paused: bool, busy: &Arc<AtomicUsize>, tx: &mpsc::UnboundedSender<Out>, ask: u64, what: String, args: Value) {
        let (me, dev, tx, busy) = (self.clone(), id.to_string(), tx.clone(), busy.clone());
        let full = busy.fetch_add(1, Ordering::Relaxed) >= AT_ONCE;
        self.rt.spawn_blocking(move || {
            let r = if paused {
                Err("this device is paused".to_string())
            } else if full {
                Err("too much at once".into())
            } else if !me.active(&dev, serial) {
                Err("closed".into())
            } else {
                me.read(&what, &args)
            };
            busy.fetch_sub(1, Ordering::Relaxed);
            let (ok, err) = match r {
                Ok(v) => (Some(v), None),
                Err(e) => (None, Some(e)),
            };
            let _ = tx.send(Out::Msg(Msg::GetResult { id: ask, ok, err }));
        });
    }

    fn read(&self, what: &str, args: &Value) -> Result<Value, String> {
        let s = |k: &str| args[k].as_str().unwrap_or("").to_string();
        match what {
            // Older messages of a chat.
            "history" => {
                let page = journal::page(&self.inbox, &s("room_id"), args["before_ts"].as_i64().unwrap_or(0), args["limit"].as_i64().unwrap_or(50), false);
                page.map_err(|e| e.to_string())?.ok_or_else(|| "This chat isn't here any more.".into())
            }
            // A piece of a picture, a video or a voice note (downloaded here first).
            "media" => {
                use std::io::{Read, Seek, SeekFrom};
                let uri = s("uri");
                // Only what a message holds: never an address or a file a device names.
                if !uri.starts_with("mxc://") || self.inbox.private_media(&uri) {
                    return Err("no such file".into());
                }
                let path = self.engine.media_path(uri).map_err(|e| e.to_string())?;
                let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
                let size = f.metadata().map_err(|e| e.to_string())?.len();
                let at = args["offset"].as_u64().unwrap_or(0);
                f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
                let mut data = Vec::new();
                f.take(MEDIA_PIECE).read_to_end(&mut data).map_err(|e| e.to_string())?;
                let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                use base64::Engine as _;
                Ok(json!({ "data": base64::engine::general_purpose::STANDARD.encode(data), "size": size, "name": name }))
            }
            _ => Err(format!("{what} can't be read")),
        }
    }

    // ---- The accounts ----

    /// The accounts and their state, as a device shows them: never a login's cookies or keys.
    /// Not those of the private space (`Engine::networks` leaves them out).
    pub fn accounts(&self) -> Value {
        let nets: Value = self.engine.networks().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let mut out = vec![];
        for n in nets.as_array().into_iter().flatten() {
            for l in n["logins"].as_array().into_iter().flatten() {
                out.push(json!({ "network": n["id"], "id": l["id"], "name": l["name"], "state": l["state"] }));
            }
        }
        Value::Array(out)
    }

    /// Tells one connection, or all, of the accounts.
    fn tell_accounts(&self, one: Option<&mpsc::UnboundedSender<Out>>) {
        let list = self.accounts();
        let tell = |tx: &mpsc::UnboundedSender<Out>| {
            let _ = tx.send(Out::Msg(Msg::Accounts { list: list.clone() }));
        };
        match one {
            Some(tx) => tell(tx),
            None => self.st().conns.values().filter(|c| !c.paused).for_each(|c| tell(&c.tx)),
        }
    }

    /// For the user: `{name, port, relay, devices, limit, accounts, journal}`. Nothing private
    /// but the names the user gave.
    pub fn status(&self) -> Value {
        json!({
            "name": self.opts.name, "port": self.port(), "relay": self.opts.relay != "off", "limit": self.limit(), "devices": self.devices_json(),
            "accounts": self.accounts(), "journal": { "head": *self.head.borrow(), "entries": journal::count(&self.inbox) },
        })
    }

    #[cfg(test)]
    pub(super) fn epoch(&self) -> &str {
        &self.epoch
    }
}

/// What a connection is being given.
enum Feed {
    /// Every chat, the latest first; then what followed `head`.
    Snapshot { rooms: VecDeque<String>, keep: Vec<String>, head: i64 },
    Live(i64),
}

type PieceOut = (Vec<Value>, Option<Vec<String>>, Option<i64>);

impl Feed {
    /// The next piece, if there is one now, and what is left.
    fn next(self, inbox: &Inbox, device: &str) -> rusqlite::Result<(Feed, Option<PieceOut>)> {
        match self {
            Feed::Snapshot { mut rooms, keep, head } => {
                let (mut items, mut bytes) = (vec![], 0);
                while bytes < 1 << 20
                    && let Some(r) = rooms.pop_front()
                {
                    if let Some(c) = journal::chat(inbox, &r)? {
                        bytes += c.to_string().len();
                        items.push(c);
                    }
                }
                if rooms.is_empty() { Ok((Feed::Live(head), Some((items, Some(keep), Some(head))))) } else { Ok((Feed::Snapshot { rooms, keep, head }, Some((items, None, None)))) }
            }
            Feed::Live(mut cursor) => loop {
                let p = journal::read(inbox, cursor, device)?;
                let moved = p.upto > cursor;
                cursor = p.upto;
                if !p.items.is_empty() {
                    return Ok((Feed::Live(cursor), Some((p.items, None, Some(cursor)))));
                }
                // Nothing for this client in these: the next ones.
                if !(p.more && moved) {
                    return Ok((Feed::Live(cursor), None));
                }
            },
        }
    }
}

/// Whether an address is on this computer, its local network or a private one (a VPN's).
fn near(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(a) => {
            let o = a.octets();
            a.is_loopback() || a.is_private() || a.is_link_local() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        std::net::IpAddr::V6(a) => a.to_ipv4_mapped().map_or(a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(), |v4| near(v4.into())),
    }
}

#[test]
fn only_nearby_addresses_connect() {
    for a in ["127.0.0.1", "192.168.1.4", "10.1.2.3", "172.20.0.1", "169.254.3.4", "100.100.1.1", "fd00::1"] {
        assert!(near(a.parse().unwrap()), "{a}");
    }
    for a in ["8.8.8.8", "172.32.0.1", "100.128.0.1", "2001:4860::1"] {
        assert!(!near(a.parse().unwrap()), "{a}");
    }
}
