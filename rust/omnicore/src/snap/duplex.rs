//! Snapchat Web's real-time channel ("duplex"): the WebSocket the web page keeps open next to
//! its gRPC-Web calls, on which Snapchat pushes what changed. Mosaik listens on it as the page
//! does and runs its delta sync as soon as something arrives, instead of asking every few
//! seconds; while the channel is up and has shown that it announces changes, the poll is only a
//! slow safety net. Protocol notes: docs/dev/snapchat-duplex.md.
//!
//! Nothing is sent on the channel: the page itself sends only presence and call signalling.
//! The others' presence is handed to the account (`presence.rs`).
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;

/// The page's socket (one per session).
pub(super) const URL: &str = "wss://aws.duplex.snapchat.com/snapchat.gateway.Gateway/WebSocketConnect";
/// The page's origin.
pub(super) const ORIGIN: &str = "https://www.snapchat.com";
/// The first subprotocol the page names; the second is the session's bearer token.
pub(super) const AUTH_PROTOCOL: &str = "snap-ws-auth";

/// The poll's pace when the channel is down or not proven yet (Mosaik's pace before).
pub(super) const FAST: Duration = Duration::from_secs(4);
/// The pace while older pages of the feed are walked.
pub(super) const MORE: Duration = Duration::from_secs(1);
/// The safety-net poll while the channel is up and announces changes.
pub(super) const SAFETY_NET: Duration = Duration::from_secs(60);
/// The page reconnects 3 s after a drop; Mosaik starts there and doubles up to 5 minutes.
const RECONNECT_FIRST: Duration = Duration::from_secs(3);
const RECONNECT_MAX: Duration = Duration::from_secs(300);
/// A connection that lasted this long resets the reconnect delay.
const STABLE: Duration = Duration::from_secs(60);
/// Two syncs woken by the channel are at least this far apart.
const MIN_GAP: Duration = Duration::from_secs(1);
/// How often a silent connection is looked at.
const IDLE_CHECK: Duration = Duration::from_secs(30);
/// Largest gRPC-Web chunk accepted (as the gRPC-Web calls).
const MAX_CHUNK: usize = 16 * 1024 * 1024;
/// Paths remembered for the logs (the first event of each is logged once).
const MAX_PATHS: usize = 16;

// ---------------------------------------------------------------------------------------------
// Framing

/// One gRPC-Web chunk of the socket's stream: a message, or the stream's trailers.
#[derive(Debug, PartialEq)]
pub(super) enum Chunk {
    Data(Vec<u8>),
    Trailers(String),
}

/// Reads the chunks of the socket's binary frames: a 5-byte header (flags, then the length in
/// big-endian), then the bytes. A chunk may span frames, a frame may hold several chunks; flag
/// 0x80 marks the trailers, after which the rest of that frame is left (as the page does).
#[derive(Default)]
pub(super) struct Deframer {
    buf: Vec<u8>,
}

impl Deframer {
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<Vec<Chunk>, &'static str> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut at = 0;
        while self.buf.len() - at >= 5 {
            let flags = self.buf[at];
            let len = u32::from_be_bytes(self.buf[at + 1..at + 5].try_into().unwrap()) as usize;
            if len > MAX_CHUNK {
                self.buf.clear();
                return Err("chunk too large");
            }
            if self.buf.len() - at - 5 < len {
                break;
            }
            let body = &self.buf[at + 5..at + 5 + len];
            at += 5 + len;
            if flags & 0x80 != 0 {
                out.push(Chunk::Trailers(String::from_utf8_lossy(body).into_owned()));
                self.buf.clear();
                return Ok(out);
            }
            out.push(Chunk::Data(body.to_vec()));
        }
        self.buf.drain(..at);
        Ok(out)
    }
}

/// The page's envelope of each message: `{ 1: path, 2: contents }`.
#[derive(Debug, PartialEq)]
pub(super) struct Message {
    pub path: String,
    pub contents: Vec<u8>,
}

pub(super) fn decode(bytes: &[u8]) -> Result<Message, &'static str> {
    use super::wire::{Fields, Value};
    let mut m = Message { path: String::new(), contents: Vec::new() };
    for field in Fields::new(bytes) {
        match field? {
            (1, Value::Bytes(b)) => m.path = std::str::from_utf8(b).map_err(|_| "path not text")?.to_string(),
            (2, Value::Bytes(b)) => m.contents = b.to_vec(),
            _ => {}
        }
    }
    Ok(m)
}

/// A message as the page sends one (a chunk of flags 0). Mosaik sends none; kept for tests.
#[cfg(test)]
pub(super) fn frame(path: &str, contents: &[u8]) -> Vec<u8> {
    fn varint(out: &mut Vec<u8>, mut v: u64) {
        while v >= 0x80 {
            out.push(v as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }
    let mut body = Vec::new();
    if !path.is_empty() {
        body.push(10);
        varint(&mut body, path.len() as u64);
        body.extend_from_slice(path.as_bytes());
    }
    if !contents.is_empty() {
        body.push(18);
        varint(&mut body, contents.len() as u64);
        body.extend_from_slice(contents);
    }
    let mut out = vec![0];
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

/// What a message on `path` is about. "mcs" is the chats (a message, a change of one, a chat's new
/// version); "pcs" is presence and calls, the Bitmoji plaza has its own, and "friend-activity"
/// says what friends listen to: none of those changes a chat. Any other counts as a change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Presence,
    Chats,
}

pub(super) fn kind(path: &str) -> Kind {
    let p = path.to_ascii_lowercase();
    if p == "pcs" || ["plaza", "bitmoji", "presence", "talk", "friend-activity"].iter().any(|w| p.contains(w)) {
        Kind::Presence
    } else {
        Kind::Chats
    }
}

/// A path as it may be logged: identifiers (long runs of hex digits) are not.
fn shown_path(path: &str) -> String {
    let mut run = 0;
    for c in path.chars() {
        run = if c.is_ascii_hexdigit() { run + 1 } else { 0 };
        if run >= 8 {
            return "<path with an id>".into();
        }
    }
    let p: String = path.chars().filter(|c| c.is_ascii_graphic()).take(48).collect();
    if p.is_empty() { "<empty>".into() } else { p }
}

// ---------------------------------------------------------------------------------------------
// State

/// The channel's state as the poll sees it.
pub(super) struct Link {
    up_since: Option<Instant>,
    /// A sync woken by the channel found changes since it came up: it announces them.
    trusted: bool,
    /// A change was announced and no sync has started since.
    pending: bool,
    next_wait: Duration,
    last_frame: Option<Instant>,
    last_ping: Option<Instant>,
    ping_gap: Option<Duration>,
    /// Events per path since the start (for the logs).
    paths: BTreeMap<String, u64>,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            up_since: None,
            trusted: false,
            pending: false,
            next_wait: RECONNECT_FIRST,
            last_frame: None,
            last_ping: None,
            ping_gap: None,
            paths: BTreeMap::new(),
        }
    }
}

impl Link {
    pub(super) fn is_up(&self) -> bool {
        self.up_since.is_some()
    }

    pub(super) fn opened(&mut self, now: Instant) {
        self.up_since = Some(now);
        self.trusted = false;
        self.last_frame = Some(now);
        self.last_ping = None;
        self.ping_gap = None;
    }

    pub(super) fn frame(&mut self, now: Instant) {
        self.last_frame = Some(now);
    }

    /// A WebSocket ping from Snapchat (answered by the socket itself): its pace tells when a
    /// silent connection is dead.
    pub(super) fn ping(&mut self, now: Instant) {
        if let Some(prev) = self.last_ping {
            self.ping_gap = Some(now.saturating_duration_since(prev));
        }
        self.last_ping = Some(now);
    }

    /// A message on `path`: whether to sync now, and whether it is the path's first.
    pub(super) fn event(&mut self, path: &str) -> (bool, bool) {
        let known = self.paths.contains_key(path);
        let first = !known && self.paths.len() < MAX_PATHS;
        if known || first {
            *self.paths.entry(path.to_string()).or_default() += 1;
        }
        let sync = kind(path) == Kind::Chats;
        if sync {
            self.pending = true;
        }
        (sync, first)
    }

    /// Whether a connection that pings has gone quiet for three of its pings: then it is dead
    /// even if the network did not say so. One that never pinged is left to the network.
    pub(super) fn stale(&self, now: Instant) -> bool {
        match (self.ping_gap, self.last_frame) {
            (Some(gap), Some(last)) => now.saturating_duration_since(last) > gap * 3 + IDLE_CHECK,
            _ => false,
        }
    }

    fn back_off(&mut self) -> Duration {
        let wait = self.next_wait;
        self.next_wait = (self.next_wait * 2).min(RECONNECT_MAX);
        wait
    }

    /// The connection ended: the wait before the next one.
    pub(super) fn closed(&mut self, now: Instant) -> Duration {
        if self.up_since.is_some_and(|t| now.saturating_duration_since(t) >= STABLE) {
            self.next_wait = RECONNECT_FIRST;
        }
        self.up_since = None;
        self.trusted = false;
        self.pending = false;
        self.back_off()
    }

    /// A connection could not be made: the wait before the next try.
    pub(super) fn failed(&mut self) -> Duration {
        self.up_since = None;
        self.trusted = false;
        self.back_off()
    }

    /// The wait before the next poll (`more`: older pages of the feed are still to be read).
    pub(super) fn cadence(&self, more: bool) -> Duration {
        if more {
            MORE
        } else if self.is_up() && self.trusted {
            SAFETY_NET
        } else {
            FAST
        }
    }

    /// Whether the sync about to start was asked for by the channel.
    pub(super) fn take_pending(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }

    /// After a sync of the latest changes: `triggered` if the channel asked for it, `changed` if
    /// it found any. Returns what changed in the trust, for the logs.
    pub(super) fn synced(&mut self, triggered: bool, changed: bool) -> Option<&'static str> {
        if !self.is_up() || !changed {
            return None;
        }
        if triggered && !self.trusted {
            self.trusted = true;
            return Some("announces changes: polling slowed to a safety net");
        }
        // A change found by the poll alone, with nothing announced meanwhile: the channel
        // missed it, so the poll goes back to its pace.
        if !triggered && !self.pending && self.trusted {
            self.trusted = false;
            return Some("missed a change: polling at full pace again");
        }
        None
    }
}

// ---------------------------------------------------------------------------------------------
// The channel

/// The channel of one account's sync loop, shared between the loop and the socket's task.
pub(super) struct Duplex {
    link: Mutex<Link>,
    wake: tokio::sync::Notify,
    /// The bearer's token and the nonce cookie of the loop's current authorization.
    credentials: Mutex<Option<(String, String)>>,
    /// The upgrade was refused for the authorization: the loop renews it.
    refused: AtomicBool,
    on_presence: Mutex<Option<OnPresence>>,
}

pub(super) type OnPresence = Box<dyn Fn(super::presence::Presence) + Send + Sync>;

/// Aborts the socket's task when the sync loop ends (pause, logout, another account).
pub(super) struct Guard(tokio::task::JoinHandle<()>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Duplex {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            link: Mutex::new(Link::default()),
            wake: tokio::sync::Notify::new(),
            credentials: Mutex::new(None),
            refused: AtomicBool::new(false),
            on_presence: Mutex::new(None),
        })
    }

    pub(super) fn link(&self) -> std::sync::MutexGuard<'_, Link> {
        self.link.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts listening for the account whose requests name `browser`.
    /// `on_presence` is told who has a chat open and who types.
    pub(super) fn start(self: &Arc<Self>, browser: crate::client_id::Browser, on_presence: OnPresence) -> Guard {
        let me = self.clone();
        *me.on_presence.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_presence);
        Guard(tokio::spawn(async move { me.run(browser).await }))
    }

    pub(super) fn set_credentials(&self, access: &super::transport::Access) {
        let Some(c) = access.duplex_credentials() else { return };
        let mut kept = self.credentials.lock().unwrap_or_else(|e| e.into_inner());
        if kept.as_ref() != Some(&c) {
            *kept = Some(c);
        }
    }

    /// Whether the socket refused the authorization since the last call.
    pub(super) fn take_refused(&self) -> bool {
        self.refused.swap(false, Ordering::Relaxed)
    }

    /// Waits `wait`, or less when the channel announces a change (never sooner than `MIN_GAP`).
    /// A wait after a failure (`wakeable` false) is never shortened.
    pub(super) async fn sleep(&self, wait: Duration, wakeable: bool) {
        if !wakeable {
            tokio::time::sleep(wait).await;
            return;
        }
        let start = tokio::time::Instant::now();
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = self.wake.notified() => {
                let since = start.elapsed();
                if since < MIN_GAP {
                    tokio::time::sleep(MIN_GAP - since).await;
                }
            }
        }
    }

    async fn run(&self, browser: crate::client_id::Browser) {
        loop {
            let credentials = self.credentials.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let Some((token, nonce)) = credentials else {
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            };
            let opened = crate::chrome_net::websocket_with_protocols(browser, URL, ORIGIN, Some(&nonce), &[AUTH_PROTOCOL, &token]).await;
            let wait = match opened {
                Ok(ws) => {
                    self.link().opened(Instant::now());
                    log::info!("snapchat duplex: connected");
                    // Catch up with what came while it was down.
                    self.wake.notify_one();
                    let why = self.listen(ws).await;
                    let wait = self.link().closed(Instant::now());
                    log::info!(
                        "snapchat duplex: {why}; polling every {} s, connecting again in {} s",
                        FAST.as_secs(),
                        wait.as_secs()
                    );
                    self.wake.notify_one();
                    wait
                }
                Err(e) => {
                    if matches!(crate::chrome_net::refused_status(&e), Some(401 | 403)) {
                        self.refused.store(true, Ordering::Relaxed);
                    }
                    let wait = self.link().failed();
                    log::warn!("snapchat duplex: could not connect ({e}); again in {} s", wait.as_secs());
                    wait
                }
            };
            tokio::time::sleep(crate::client_id::jitter(wait, 0.2)).await;
        }
    }

    /// Reads the socket until it ends; returns why it ended.
    async fn listen(&self, mut ws: crate::chrome_net::Ws) -> String {
        let mut deframer = Deframer::default();
        loop {
            let next = tokio::time::timeout(IDLE_CHECK, ws.next()).await;
            let now = Instant::now();
            let msg = match next {
                Err(_) => {
                    if self.link().stale(now) {
                        return "went silent".into();
                    }
                    continue;
                }
                Ok(None) => return "ended".into(),
                Ok(Some(Err(e))) => return format!("broke ({e})"),
                Ok(Some(Ok(m))) => m,
            };
            self.link().frame(now);
            if msg.is_ping() {
                self.link().ping(now);
                continue;
            }
            if let Some((code, _)) = msg.as_close() {
                return format!("closed by Snapchat (code {})", u16::from(code));
            }
            if !msg.is_binary() {
                continue;
            }
            match deframer.push(msg.as_payload()) {
                Err(e) => return format!("unreadable ({e})"),
                Ok(chunks) => {
                    for chunk in chunks {
                        self.on_chunk(chunk);
                    }
                }
            }
        }
    }

    fn on_chunk(&self, chunk: Chunk) {
        let data = match chunk {
            Chunk::Data(d) => d,
            Chunk::Trailers(t) => {
                let status = t.lines().find_map(|l| {
                    l.split_once(':')
                        .filter(|(n, _)| n.trim().eq_ignore_ascii_case("grpc-status"))
                        .map(|(_, v)| v.trim().to_string())
                });
                log::info!("snapchat duplex: stream status {}", status.as_deref().unwrap_or("?"));
                return;
            }
        };
        let Ok(m) = decode(&data) else {
            log::warn!("snapchat duplex: a message could not be read ({} bytes)", data.len());
            return;
        };
        let (sync, first) = self.link().event(&m.path);
        if first {
            log::info!(
                "snapchat duplex: first message on {} ({} bytes, {})",
                shown_path(&m.path),
                m.contents.len(),
                if sync { "syncs the chats" } else { "presence" }
            );
        }
        if sync {
            self.wake.notify_one();
        } else if m.path.eq_ignore_ascii_case("pcs") {
            match super::presence::decode(&m.contents) {
                Ok(Some(p)) => {
                    if let Some(tell) = self.on_presence.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                        tell(p);
                    }
                }
                Ok(None) => {}
                Err(e) => log::info!("snapchat duplex: a presence could not be read ({e})"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(flags: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![flags];
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn messages_are_read_from_chunks_split_and_joined_across_frames() {
        let a = frame("mcs", &[1, 2, 3]);
        let b = frame("pcs", b"x");
        let mut stream = a.clone();
        stream.extend_from_slice(&b);
        // Two messages in one frame.
        let mut d = Deframer::default();
        let got = d.push(&stream).unwrap();
        assert_eq!(got.len(), 2);
        let Chunk::Data(first) = &got[0] else { panic!() };
        assert_eq!(decode(first).unwrap(), Message { path: "mcs".into(), contents: vec![1, 2, 3] });
        // The same split at every byte: nothing until a chunk is whole, then each once.
        for cut in 1..stream.len() {
            let mut d = Deframer::default();
            let mut got = d.push(&stream[..cut]).unwrap();
            got.extend(d.push(&stream[cut..]).unwrap());
            assert_eq!(got.len(), 2, "cut at {cut}");
            let Chunk::Data(second) = &got[1] else { panic!() };
            assert_eq!(decode(second).unwrap().path, "pcs");
        }
    }

    #[test]
    fn trailers_end_the_frame_and_a_huge_length_is_refused() {
        let mut stream = chunk(0x80, b"grpc-status: 0\r\ngrpc-message: ok\r\n");
        stream.extend_from_slice(&frame("mcs", b"left"));
        let mut d = Deframer::default();
        let got = d.push(&stream).unwrap();
        assert_eq!(got, vec![Chunk::Trailers("grpc-status: 0\r\ngrpc-message: ok\r\n".into())]);
        // Nothing of that frame is left over for the next one.
        assert!(d.push(&[]).unwrap().is_empty());
        let mut d = Deframer::default();
        assert!(d.push(&[0, 0xff, 0xff, 0xff, 0xff]).is_err());
        // An empty message and unknown fields are read; a cut one is not.
        assert_eq!(decode(&[]).unwrap(), Message { path: String::new(), contents: vec![] });
        assert_eq!(decode(&[10, 1, b'a', 24, 5]).unwrap().path, "a");
        assert!(decode(&[10, 5, b'a']).is_err());
    }

    #[test]
    fn presence_does_not_sync_anything_else_does() {
        assert_eq!(kind("pcs"), Kind::Presence);
        assert_eq!(kind("bitmoji_plaza"), Kind::Presence);
        assert_eq!(kind("friend-activity"), Kind::Presence);
        assert_eq!(kind("mcs"), Kind::Chats);
        assert_eq!(kind(""), Kind::Chats);
        assert_eq!(shown_path("messaging"), "messaging");
        assert_eq!(shown_path("conv/0123abcd4567"), "<path with an id>");
    }

    #[test]
    fn connected_events_sync_and_once_proven_the_poll_slows() {
        let t0 = Instant::now();
        let mut l = Link::default();
        assert_eq!(l.cadence(false), FAST);
        l.opened(t0);
        // Up but not proven: the poll keeps its pace.
        assert_eq!(l.cadence(false), FAST);
        assert_eq!(l.event("pcs"), (false, true));
        assert!(!l.take_pending());
        assert_eq!(l.event("mcs"), (true, true));
        assert_eq!(l.event("mcs"), (true, false));
        assert!(l.take_pending());
        assert!(!l.take_pending());
        // The sync it asked for found the change: proven.
        assert!(l.synced(true, true).is_some());
        assert_eq!(l.cadence(false), SAFETY_NET);
        assert_eq!(l.cadence(true), MORE);
        // A safety-net poll that finds nothing, or a change announced meanwhile, keeps it.
        assert!(l.synced(false, false).is_none());
        l.event("mcs");
        assert!(l.synced(false, true).is_none());
        assert_eq!(l.cadence(false), SAFETY_NET);
        l.take_pending();
        // A change the channel did not announce: full pace again until it proves itself.
        assert!(l.synced(false, true).is_some());
        assert_eq!(l.cadence(false), FAST);
        assert_eq!(l.paths.get("mcs"), Some(&3));
    }

    #[test]
    fn a_drop_falls_back_to_polling_and_reconnects_with_growing_waits() {
        let t0 = Instant::now();
        let mut l = Link::default();
        l.opened(t0);
        l.event("mcs");
        let triggered = l.take_pending();
        l.synced(triggered, true);
        assert_eq!(l.cadence(false), SAFETY_NET);
        // Dropped after a few seconds: polling at full pace, reconnect after the page's 3 s.
        assert_eq!(l.closed(t0 + Duration::from_secs(5)), Duration::from_secs(3));
        assert!(!l.is_up());
        assert_eq!(l.cadence(false), FAST);
        // Failures double the wait, up to 5 minutes: never a tight loop.
        let waits: Vec<u64> = (0..9).map(|_| l.failed().as_secs()).collect();
        assert_eq!(waits, vec![6, 12, 24, 48, 96, 192, 300, 300, 300]);
        // A connection accepted then dropped at once does not reset the waits.
        l.opened(t0);
        assert_eq!(l.closed(t0 + Duration::from_secs(1)), Duration::from_secs(300));
        // One that lasted resets them.
        l.opened(t0);
        assert_eq!(l.closed(t0 + STABLE), Duration::from_secs(3));
        assert_eq!(l.failed(), Duration::from_secs(6));
        // Reconnected, it is not trusted again until it proves itself.
        l.opened(t0);
        assert_eq!(l.cadence(false), FAST);
        // A sync while down never proves anything.
        l.closed(t0);
        assert!(l.synced(true, true).is_none());
        assert_eq!(l.cadence(false), FAST);
    }

    #[test]
    fn a_connection_is_stale_after_three_missed_pings_only_if_it_pings() {
        let t0 = Instant::now();
        let mut l = Link::default();
        l.opened(t0);
        assert!(!l.stale(t0 + Duration::from_secs(3600)));
        l.ping(t0);
        l.ping(t0 + Duration::from_secs(20));
        l.frame(t0 + Duration::from_secs(20));
        assert!(!l.stale(t0 + Duration::from_secs(100)));
        assert!(l.stale(t0 + Duration::from_secs(111)));
    }

    #[test]
    fn the_poll_wakes_on_an_announced_change_but_not_sooner_than_the_gap() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let short = Duration::from_millis(300);
            let d = Duplex::new();
            d.link().opened(Instant::now());
            d.on_chunk(Chunk::Data(frame("mcs", b"1")[5..].to_vec()));
            let t = Instant::now();
            d.sleep(SAFETY_NET, true).await;
            assert!(t.elapsed() >= MIN_GAP && t.elapsed() < MIN_GAP + short, "{:?}", t.elapsed());
            assert!(d.link().take_pending());
            // Presence wakes nothing.
            d.on_chunk(Chunk::Data(frame("pcs", b"1")[5..].to_vec()));
            let t = Instant::now();
            d.sleep(short, true).await;
            assert!(t.elapsed() >= short);
            // Waits after a failure are not shortened.
            d.on_chunk(Chunk::Data(frame("mcs", b"1")[5..].to_vec()));
            let t = Instant::now();
            d.sleep(MIN_GAP + short, false).await;
            assert!(t.elapsed() >= MIN_GAP + short);
        });
    }

    /// Live check with a lab session (cookie header in the 0600 file `SNAP_COOKIES`): opens the
    /// channel and listens `SNAP_DUPLEX_SECS` seconds (default 120); send a message to the lab
    /// account meanwhile to see one arrive. Prints only shapes and counts: no ids, no contents.
    #[test]
    #[ignore = "needs a lab Snapchat session"]
    fn listens_on_a_lab_session() {
        let path = std::env::var("SNAP_COOKIES").expect("SNAP_COOKIES");
        let cookies = super::super::transport::account_cookies(&std::fs::read_to_string(path).unwrap()).unwrap();
        let secs: u64 = std::env::var("SNAP_DUPLEX_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
        let browser = crate::client_id::Browser::current(crate::client_id::network_platform(super::super::NET));
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let http = super::super::transport::client(browser).unwrap();
            let access = super::super::transport::authorize(&http, &cookies, browser).await.unwrap();
            let (token, nonce) = access.duplex_credentials().expect("credentials");
            let started = Instant::now();
            let ws = crate::chrome_net::websocket_with_protocols(browser, URL, ORIGIN, Some(&nonce), &[AUTH_PROTOCOL, &token]).await;
            let mut ws = match ws {
                Ok(ws) => ws,
                Err(e) => panic!("not connected: {e}"),
            };
            println!("connected in {} ms", started.elapsed().as_millis());
            let (mut frames, mut pings, mut texts) = (0u32, 0u32, 0u32);
            let mut seen: BTreeMap<String, (u32, usize)> = BTreeMap::new();
            let mut deframer = Deframer::default();
            let end = tokio::time::Instant::now() + Duration::from_secs(secs);
            loop {
                let Ok(next) = tokio::time::timeout_at(end, ws.next()).await else {
                    println!("listened {secs} s");
                    break;
                };
                let Some(Ok(msg)) = next else {
                    println!("ended after {} s", started.elapsed().as_secs());
                    break;
                };
                if msg.is_ping() {
                    pings += 1;
                    println!("ping at {} s", started.elapsed().as_secs());
                    continue;
                }
                if let Some((code, _)) = msg.as_close() {
                    println!("closed by the server, code {}", u16::from(code));
                    break;
                }
                if msg.is_text() {
                    texts += 1;
                    continue;
                }
                frames += 1;
                for c in deframer.push(msg.as_payload()).unwrap() {
                    match c {
                        Chunk::Data(d) => {
                            let m = decode(&d).unwrap();
                            let e = seen.entry(format!("{} ({:?})", shown_path(&m.path), kind(&m.path))).or_default();
                            e.0 += 1;
                            e.1 = e.1.max(m.contents.len());
                            println!(
                                "message at {} s on {} ({} bytes)",
                                started.elapsed().as_secs(),
                                shown_path(&m.path),
                                m.contents.len()
                            );
                        }
                        Chunk::Trailers(t) => println!("trailers: {} lines", t.lines().count()),
                    }
                }
            }
            println!("{frames} binary frames, {texts} text frames, {pings} pings");
            for (path, (n, max)) in seen {
                println!("  {path}: {n} message(s), largest {max} bytes");
            }
        });
    }
}
