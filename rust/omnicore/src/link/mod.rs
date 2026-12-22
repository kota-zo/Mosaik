//! Paired devices: the phone and the user's PC, joined by one QR scan.
//!
//! The PC shows a QR code (`pair_offer`): a one-time X25519 key, a one-time code, its address
//! on the local network and a relay room, valid 60 s. The phone scans it (`pair_scan`), both
//! run a Noise handshake (noise.rs) and say hello, and both screens show the same 6-digit code
//! (`noise::sas`, from the handshake and both long-term keys). The phone is the one that shares
//! (its accounts go to the PC): the user compares the codes and taps once on the phone
//! (`pair_confirm`). The phone's yes carries a proof bound to the handshake and the code
//! (`noise::confirm_proof`); the PC checks it, stores the phone and answers `Accepted`, and only
//! then does the phone store the PC. Until then nothing is stored and the PC reaches nothing on
//! the phone; a no on either screen, a dropped connection or two minutes without an answer end
//! it on both sides. From then on the phone reconnects by itself: straight to the PC on the same
//! network, else through the relay (pipe.rs), which only sees encrypted bytes.
//!
//! A QR code serves one phone. Another device that uses it too (someone who saw the screen)
//! proves the code got out: the PC cancels the pairing made with it, even confirmed, and asks
//! for a new code (`qr_leaked`).
//!
//! Versions: this is pairing protocol 2 (`PROTOCOL`, `p=2` in the QR code, `v` in the hellos).
//! An older phone, which has no check code to confirm, is refused before it sees the PC's hello,
//! and the PC asks for an update; a phone given an older PC's QR code says to update the PC.
//! Paired devices reconnect the same way in every version.
//!
//! Over the channel the PC calls the phone's engine methods by name (dispatch.rs) and the
//! phone forwards the changes of the networks it runs for the PC (`hosted_networks`).
//!
//! Settings: `link.key` (this device's long-term private key, sealed on the PC),
//! `link.devices` (the paired devices), `link.role` ("phone" or "pc"), `link.name`,
//! `link.relay` (the relay's address, to override the default).

pub mod noise;
pub(crate) mod pipe;
pub(crate) mod voice;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::Engine;
use crate::inbox::Inbox;
use noise::{Channel, Handshake, Keypair};
use pipe::{Frame, Pipe};

/// The PC's port on the local network (the next free one up to +9).
pub const PORT: u16 = 47821;
const OFFER_TTL: Duration = Duration::from_secs(60);
/// How long a pairing waits for the user's yes on the phone.
const CONFIRM_TTL: Duration = Duration::from_secs(120);
/// How long the phone waits for the PC to take its yes.
const ACCEPT_WAIT: Duration = Duration::from_secs(15);
/// The pairing protocol: 2 has the check code confirmed on the phone and bound to the PC's
/// acceptance. 1 (no version in the QR code or the hellos) is refused both ways.
pub const PROTOCOL: u32 = 2;

/// What the phone's user reads when a pairing fails (translated by the app).
pub const OLD_PC: &str = "Mosaik on the computer is too old: update it, then show a new code.";
pub const PAIRING_ENDED: &str = "This connection ended: show a new code on the computer.";
pub const NO_ANSWER: &str = "The computer did not answer";

// Why a call to the paired device failed without reaching its engine: nothing was refused, it
// can be done again once the devices are back together (`cut_short`).
const OFFLINE: &str = "the phone is offline";
const WENT_OFFLINE: &str = "the phone went offline";
const NO_REPLY: &str = "the phone did not answer in time";

/// Whether an error only says that the paired device could not be reached.
pub(crate) fn cut_short(e: &str) -> bool {
    [OFFLINE, WENT_OFFLINE, NO_REPLY].contains(&e)
}

/// Why a pairing was ended by the other device (`Msg::Reject`), for the phone's user.
fn reject_text(why: &str) -> String {
    match why {
        "outdated" => "Mosaik on this phone is too old for this computer: update it.",
        "used" => "This code was already used: show a new one on the computer.",
        "leaked" => "Another device used this code: show a new one on the computer.",
        "expired" => "Too late: show a new code on the computer.",
        "refused" => "Cancelled on the computer.",
        "code" => "The codes don't match: show a new code on the computer.",
        _ => NO_ANSWER,
    }
    .to_string()
}
/// While the PC waits for its phone on the relay: how often it asks the relay whether it is
/// still there. A computer that slept or changed networks would otherwise wait on a dead
/// connection, its phone "offline" until the app restarts.
const RELAY_PING: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(45) };
/// How long a connection has to answer once the app came back or the network changed.
const PROBE: Duration = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(8) };
/// How long a connection replaced by another (the relay's by the local network's) still hears
/// what was already on its way.
const RETIRE: Duration = Duration::from_secs(5);
/// The PC hears of the phone's new accounts (and the phone of the PC's) this long after a change.
const ACCOUNTS_SETTLE: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(3) };
pub(crate) const DEFAULT_RELAY: &str = "wss://mosaik.mosaik-app.workers.dev";
/// Networks the phone runs for the PC: they can't be shared, so the PC goes through it.
/// Snapchat too, unless its login is copied ("link.snap_mode" = "clone").
pub fn hosted_networks(inbox: &Inbox) -> Vec<&'static str> {
    let mut v = vec!["whatsapp", "signal", "sms", "rcs"];
    if !snap_clone(inbox) {
        v.push("snapchat");
    }
    v
}

/// Whether Snapchat's login is copied to the computer rather than run by the phone.
pub fn snap_clone(inbox: &Inbox) -> bool {
    inbox.setting("link.snap_mode").as_deref() == Some("clone")
}
/// What the paired PC may call on the phone, and nothing else: the link's own calls (they
/// check what they hand out themselves)...
const LINK_SERVED: &[&str] = &["link_accounts", "link_settings", "link_export_session", "link_hosted_rooms", "link_room_rows", "link_media", "link_accept_telegram", "link_accept_discord", "link_premium", "link_offer_accounts", "link_show_code"];

/// What the phone may call on its PC, for an account of the PC the user takes to the phone: only
/// those the PC offered (`Engine::link_offered`).
const PC_SERVED: &[&str] = &["link_export_session", "link_accept_telegram", "link_accept_discord"];

/// ...and the calls about the chats the phone runs for it (`Engine::link_route`), whose chat,
/// message or network must be one of those (`hosted_networks`).
const LINK_CHAT: &[&str] = &[
    "accept_request", "chat_settings", "chat_theme", "contacts", "contacts_as", "create_group", "create_group_as", "delete_chat",
    "direct_room", "edit", "forward_message", "hide_message", "invite_link", "mark_read", "mark_read_here", "mark_read_network",
    "mark_status_seen", "message_info", "my_profile", "network_capabilities", "poll_votes", "presence", "react", "redact", "resend",
    "room_ghost", "room_info", "room_media", "schedule_message", "scheduled", "search_messages", "search_users", "search_users_as",
    "send_contact", "send_file", "send_gif", "send_location", "send_poll", "send_snap", "send_sticker", "send_text",
    "send_text_mentions", "send_view_once", "send_voice", "set_archived", "set_blocked", "set_chat_setting", "set_disappearing",
    "set_marked_unread", "set_membership", "set_muted", "set_pinned", "set_room_avatar", "set_room_ghost", "set_room_name",
    "set_room_topic", "set_starred", "set_transcript", "set_typing", "snap_save_message", "snap_view_all", "start_call", "start_chat",
    "start_chat_as", "start_video_call", "starred", "transcript", "view_once_closed", "view_once_open", "vote_poll", "wa_join_invite",
    "wa_join_link", "whatsapp_answer_business", "whatsapp_answer_event", "whatsapp_send_event", "whatsapp_send_group_invite",
];

/// The controls of a call the phone runs for the PC (WhatsApp's), named by the call's ID.
pub(crate) const CALL_CONTROLS: &[&str] = &["answer_call", "decline_call", "set_call_muted", "set_call_camera"];

/// Whether the paired PC may make this call on the phone. `network_of(room, event)` finds a
/// chat's network; `media_dir` is the only place a file the PC names may be read from (the PC
/// never names a file of the phone's own: logins, the database).
fn may_serve(method: &str, args: &Value, hosted: &[&str], network_of: impl Fn(&str, &str) -> Option<String>, media_dir: &std::path::Path) -> Result<(), String> {
    let refused = || Err(format!("{method} can't be used from the computer"));
    if LINK_SERVED.contains(&method) {
        return Ok(());
    }
    if !LINK_CHAT.contains(&method) {
        return refused();
    }
    let s = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("");
    let mut checked = false;
    for (room, event) in [(s("room_id"), s("event_id")), (s("to_room_id"), "")] {
        if room.is_empty() && event.is_empty() {
            continue;
        }
        match network_of(room, event) {
            Some(n) if hosted.contains(&n.as_str()) => checked = true,
            _ => return refused(),
        }
    }
    if !s("network").is_empty() {
        if !hosted.contains(&s("network")) {
            return refused();
        }
        checked = true;
    }
    if !checked {
        return refused();
    }
    for k in ["path", "pcm", "model", "cover"] {
        let path = s(k);
        if !path.is_empty() && !inside(media_dir, path) {
            return Err(format!("{method}: this file can't be read from the computer"));
        }
    }
    Ok(())
}

/// Whether `path` is a file under `dir` (links and `..` resolved first).
fn inside(dir: &std::path::Path, path: &str) -> bool {
    match (std::fs::canonicalize(dir), std::fs::canonicalize(path)) {
        (Ok(d), Ok(p)) => p.starts_with(d) && p.is_file(),
        _ => false,
    }
}

/// A relay room: 32 hex digits (it goes into the relay's address).
fn valid_room(r: &str) -> bool {
    r.len() == 32 && r.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The addresses another device gives for the local network: `IP:port` only, a few at most.
fn valid_addrs(addrs: Vec<String>) -> Vec<String> {
    addrs.into_iter().filter(|a| a.len() <= 64 && a.parse::<std::net::SocketAddr>().is_ok()).take(4).collect()
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    /// Its long-term public key (hex).
    pub key: String,
    /// The relay room both use (hex), agreed when pairing.
    pub room: String,
    #[serde(default)]
    pub addrs: Vec<String>,
    pub added_ms: i64,
    #[serde(default)]
    pub last_ms: i64,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    Hello {
        name: String,
        platform: String,
        key: String,
        #[serde(default)]
        addrs: Vec<String>,
        /// The pairing protocol (`PROTOCOL`); missing in version 1.
        #[serde(default)]
        v: u32,
    },
    /// The phone's yes: the relay room to use from then on, and `noise::confirm_proof`.
    Confirm {
        room: String,
        #[serde(default)]
        proof: String,
    },
    /// The PC took the phone's yes: the phone stores the pairing now.
    Accepted,
    /// A pairing ended: "refused", "expired", "used", "leaked", "outdated", "code"...
    Reject {
        #[serde(default)]
        why: String,
    },
    Call {
        id: u64,
        method: String,
        args: Value,
    },
    Result {
        id: u64,
        #[serde(default)]
        ok: Option<Value>,
        #[serde(default)]
        err: Option<String>,
    },
    Change {
        json: String,
    },
    Addrs {
        addrs: Vec<String>,
    },
    Unpair,
    Ping,
    Pong,
    /// A call the phone runs for the PC: the PC's microphone, then the phone's answer with the
    /// call's sound (16 kHz mono 16-bit PCM, base64).
    Audio {
        id: String,
        pcm: String,
    },
}

enum Out {
    Msg(Msg),
    Close,
    /// Another connection took over: hears what is on its way, then closes.
    Retire,
    /// Closes unless the other device answers soon (`PROBE`).
    Probe,
}

/// What a new connection is.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// A paired device.
    Paired,
    /// The PC's side of a pairing: waits for the phone's hello and confirmation.
    PairPc,
    /// The phone's side of a pairing: waits for the user's yes.
    PairPhone,
}

#[derive(Clone)]
struct Conn {
    tx: mpsc::UnboundedSender<Out>,
    via: &'static str,
    serial: u64,
}

struct Offer {
    one_time: Keypair,
    code: [u8; 16],
    room: String,
    expires: Instant,
    tries: u8,
    /// The device that used this QR code (its ID): a QR code serves one device.
    used_by: Option<String>,
    /// Whether that device's pairing was confirmed.
    confirmed: bool,
}

/// A handshake done, waiting for the user's yes (phone) or the phone's confirmation (PC).
struct Pairing {
    conn: Conn,
    device: Device,
    /// The check code both screens show.
    code: String,
    /// The handshake's hash: the phone's yes is bound to it.
    hash: Vec<u8>,
    /// The PC's side (waits for the phone's yes), else the phone's (waits for its user's).
    pc: bool,
    /// PC: the QR code's one-time code (its offer).
    offer: Option<[u8; 16]>,
    /// Phone: the yes was sent, the PC's answer goes here.
    waiting: Option<std::sync::mpsc::Sender<Result<(), String>>>,
}

/// A pairing's details, before its connection runs.
struct PairInfo {
    device: Device,
    code: String,
    hash: Vec<u8>,
    offer: Option<[u8; 16]>,
}

/// The PC's catching up with the phone's chats: one at a time, asked again meanwhile or not.
#[derive(Default)]
struct CatchUp {
    running: bool,
    again: bool,
}

/// How long after the last catching up started the next one may: a minute, longer each time it
/// `failed` in a row (16 minutes at most).
fn catch_up_wait(failed: u32) -> Duration {
    Duration::from_secs(60 << failed.saturating_sub(1).min(4))
}

#[derive(Default)]
struct State {
    offer: Option<Offer>,
    pairing: Option<Pairing>,
    conns: HashMap<String, Conn>,
    listening: Option<u16>,
    /// Devices with a reconnect loop running.
    loops: HashSet<String>,
    /// When the PC last caught up with the phone's chats on connecting.
    synced: Option<Instant>,
    /// The PC's catching up (`Link::catch_up`).
    catch_up: CatchUp,
    /// Connections of paired devices another one replaced, still heard for `RETIRE`.
    retired: HashSet<u64>,
    /// A look at this device's accounts is planned (`Link::accounts_changed`).
    accounts_due: bool,
}

pub struct Link {
    inbox: Arc<Inbox>,
    rt: tokio::runtime::Handle,
    engine: OnceLock<Weak<Engine>>,
    st: Mutex<State>,
    /// Calls waiting for their answer: the device asked, and where the answer goes.
    calls: Mutex<HashMap<u64, (String, std::sync::mpsc::Sender<Result<Value, String>>)>>,
    next: AtomicU64,
    wake: tokio::sync::Notify,
    /// The PC's catching up looks again at how long it has to wait.
    hurry: tokio::sync::Notify,
    /// The sound of the calls the phone runs for the PC.
    pub(crate) voice: voice::Voice,
    /// One transfer of accounts at a time: two would fill the same account slot.
    pub(crate) moving: Mutex<()>,
    /// The phone's accounts changed during a transfer: it looks at them again.
    pub(crate) look_again: std::sync::atomic::AtomicBool,
    /// What the user has to do for a computer becoming independent (engine_link_own.rs).
    pub(crate) asked: Mutex<crate::engine_link_own::Asked>,
    /// One word to the phone about it at a time.
    pub(crate) telling: Mutex<()>,
    /// Chats of the phone's that are here by this computer's own login: not copied again.
    pub(crate) ours: Mutex<HashSet<String>>,
    /// Tests: accounts are copied, never connected to their networks.
    #[cfg(test)]
    pub(crate) dry: std::sync::atomic::AtomicBool,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn key32(s: &str) -> Option<[u8; 32]> {
    unhex(s)?.try_into().ok()
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    let _ = getrandom::getrandom(&mut b);
    b
}

/// Writes a file only this user can read (login files).
pub fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    // A left-over file would keep its own (maybe wider) permissions.
    let _ = std::fs::remove_file(&tmp);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        std::io::Write::write_all(&mut f, data)?;
        f.sync_all()?;
    }
    #[cfg(not(unix))]
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, path)
}

/// A device's ID: the start of its key's hash.
pub fn device_id(key: &[u8]) -> String {
    hex(&Sha256::digest(key)[..8])
}

fn now_ms() -> i64 {
    crate::inbox::now_ms()
}

// ---- The QR code ----

pub struct QrOffer {
    /// The PC's pairing protocol (`PROTOCOL`; 1 when the QR code doesn't say).
    pub proto: u32,
    pub key: [u8; 32],
    pub code: [u8; 16],
    pub room: String,
    pub addrs: Vec<String>,
    pub name: String,
    pub expires_s: u64,
}

fn b64(b: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn unb64(s: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s).ok()
}

fn pct(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

impl QrOffer {
    pub fn to_text(&self) -> String {
        format!(
            "mosaik://pair?v=1&p={}&k={}&c={}&r={}&a={}&n={}&x={}",
            self.proto,
            b64(&self.key),
            b64(&self.code),
            self.room,
            pct(&self.addrs.join(",")),
            pct(&self.name),
            self.expires_s
        )
    }

    pub fn parse(text: &str) -> Option<QrOffer> {
        let q = text.trim().strip_prefix("mosaik://pair?")?;
        let mut m = HashMap::new();
        for kv in q.split('&') {
            let (k, v) = kv.split_once('=')?;
            m.insert(k, percent_encoding::percent_decode_str(v).decode_utf8().ok()?.to_string());
        }
        if m.get("v")? != "1" {
            return None;
        }
        Some(QrOffer {
            proto: m.get("p").and_then(|p| p.parse().ok()).unwrap_or(1),
            key: unb64(m.get("k")?)?.try_into().ok()?,
            code: unb64(m.get("c")?)?.try_into().ok()?,
            room: m.get("r").filter(|r| valid_room(r))?.clone(),
            addrs: valid_addrs(m.get("a").map(|a| a.split(',').filter(|x| !x.is_empty()).map(String::from).collect()).unwrap_or_default()),
            name: m.get("n").cloned().unwrap_or_default(),
            expires_s: m.get("x")?.parse().ok()?,
        })
    }
}

fn unix_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// One message of a pairing, before its connection runs (20 s at most).
async fn recv_msg(p: &mut Pipe, ch: &mut Channel) -> Result<Msg, String> {
    loop {
        let d = p.recv_data(Duration::from_secs(20)).await?;
        if let Some(m) = ch.open(&d)? {
            return serde_json::from_slice(&m).map_err(|e| e.to_string());
        }
    }
}

async fn send_msg(p: &mut Pipe, ch: &mut Channel, m: &Msg) -> Result<(), String> {
    for f in ch.seal(&serde_json::to_vec(m).unwrap_or_default())? {
        p.send(&f).await?;
    }
    Ok(())
}

impl Link {
    pub fn new(inbox: Arc<Inbox>, rt: tokio::runtime::Handle) -> Arc<Link> {
        Arc::new(Link {
            inbox,
            rt,
            engine: OnceLock::new(),
            st: Mutex::new(State::default()),
            calls: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            wake: tokio::sync::Notify::new(),
            hurry: tokio::sync::Notify::new(),
            voice: voice::Voice::default(),
            moving: Mutex::new(()),
            look_again: Default::default(),
            asked: Default::default(),
            telling: Default::default(),
            ours: Default::default(),
            #[cfg(test)]
            dry: Default::default(),
        })
    }

    /// Ties the link to its engine (calls from the PC go to it) and hears its changes.
    pub fn attach(self: &Arc<Self>, engine: &Arc<Engine>) {
        let _ = self.engine.set(Arc::downgrade(engine));
        let me = Arc::downgrade(self);
        self.inbox.set_tap(Arc::new(move |change: &str| {
            if let Some(l) = me.upgrade() {
                l.forward_change(change);
            }
        }));
    }

    fn st(&self) -> std::sync::MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, data: Value) {
        self.inbox.emit("link", "", "", "", Some(data));
    }

    // ---- Stored state ----

    fn my_key(&self) -> Keypair {
        if let Some(k) = self.inbox.setting("link.key").and_then(|s| key32(&s)) {
            return Keypair::from_private(k);
        }
        let k = Keypair::generate();
        self.inbox.set_setting("link.key", &hex(&k.private));
        k
    }

    /// This device's ID, as the paired device knows it.
    pub fn my_id(&self) -> String {
        device_id(&self.my_key().public)
    }

    pub fn role(&self) -> Option<String> {
        self.inbox.setting("link.role").filter(|r| !r.is_empty())
    }

    pub fn devices(&self) -> Vec<Device> {
        self.inbox.setting("link.devices").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    fn save_devices(&self, list: &[Device]) {
        self.inbox.set_setting("link.devices", &serde_json::to_string(list).unwrap_or_default());
        if list.is_empty() {
            self.inbox.set_setting("link.role", "");
        }
    }

    fn upsert(&self, d: Device) {
        let mut list = self.devices();
        list.retain(|x| x.id != d.id);
        list.push(d);
        self.save_devices(&list);
    }

    fn touch(&self, id: &str, addrs: Option<Vec<String>>) {
        let mut list = self.devices();
        if let Some(d) = list.iter_mut().find(|d| d.id == id) {
            d.last_ms = now_ms();
            if let Some(a) = addrs {
                d.addrs = a;
            }
            self.save_devices(&list);
        }
    }

    pub fn name(&self) -> String {
        self.inbox.setting("link.name").filter(|n| !n.is_empty()).unwrap_or_else(|| "Mosaik".into())
    }

    pub fn set_name(&self, name: &str) {
        self.inbox.set_setting("link.name", name);
    }

    fn platform() -> &'static str {
        if cfg!(target_os = "android") { "android" } else if cfg!(windows) { "windows" } else { "linux" }
    }

    fn relay(&self) -> String {
        self.inbox.setting("link.relay").filter(|r| !r.is_empty()).or_else(crate::server::relay).unwrap_or_else(|| DEFAULT_RELAY.into())
    }

    /// Whether to use the local network ("link.lan" = "off": the relay only, for tests).
    fn lan(&self) -> bool {
        self.inbox.setting("link.lan").as_deref() != Some("off")
    }

    fn my_addrs(&self) -> Vec<String> {
        if !self.lan() {
            return vec![];
        }
        let port = self.st().listening.unwrap_or(PORT);
        pipe::lan_ip().map(|ip| vec![format!("{ip}:{port}")]).unwrap_or_default()
    }

    /// The devices for the app: [{id, name, platform, online, via, added_ms, last_ms}].
    pub fn devices_json(&self) -> String {
        let conns = self.st().conns.clone();
        let list: Vec<Value> = self
            .devices()
            .into_iter()
            .map(|d| {
                let c = conns.get(&d.id);
                json!({ "id": d.id, "name": d.name, "platform": d.platform, "online": c.is_some(),
                        "via": c.map(|c| c.via).unwrap_or(""), "added_ms": d.added_ms, "last_ms": d.last_ms })
            })
            .collect();
        Value::Array(list).to_string()
    }

    /// Whether the phone (on the PC) is connected now.
    pub fn host_online(&self) -> bool {
        self.role().as_deref() == Some("pc") && !self.st().conns.is_empty()
    }

    // ---- Start ----

    /// Runs what the role needs: the PC listens (and waits on the relay), the phone dials.
    pub fn start(self: &Arc<Self>) {
        match self.role().as_deref() {
            Some("pc") => {
                self.listen();
                for d in self.devices() {
                    self.spawn_relay_wait(d);
                }
            }
            Some("phone") => {
                for d in self.devices() {
                    self.spawn_dial_loop(d.id);
                }
            }
            _ => {}
        }
    }

    pub fn stop(&self) {
        let conns: Vec<(String, Conn)> = self.st().conns.drain().collect();
        for (id, c) in conns {
            let _ = c.tx.send(Out::Close);
            self.fail_calls(&id);
        }
    }

    /// Calls waiting on a device that is gone fail now rather than at their time-out.
    fn fail_calls(&self, id: &str) {
        let mut calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        let lost: Vec<u64> = calls.iter().filter(|(_, (to, _))| to == id).map(|(n, _)| *n).collect();
        for n in lost {
            if let Some((_, tx)) = calls.remove(&n) {
                let _ = tx.send(Err(WENT_OFFLINE.into()));
            }
        }
    }

    /// The network changed or the app came back: try to reconnect now. A connection that still
    /// looks up may be dead without knowing it: it has `PROBE` to answer.
    pub fn wake(&self) {
        for c in self.st().conns.values() {
            let _ = c.tx.send(Out::Probe);
        }
        self.wake.notify_waiters();
    }

    /// Waits for a wake or `t`, whichever comes first, unless `done` holds already: a wake
    /// between the look and the wait is not missed.
    async fn wait_wake(&self, t: Duration, done: impl Fn() -> bool) {
        let woken = self.wake.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        if !done() {
            let _ = tokio::time::timeout(t, woken).await;
        }
    }

    // ---- PC: the QR code and the listener ----

    pub fn pair_offer(self: &Arc<Self>) -> Result<String, String> {
        if self.role().as_deref() == Some("phone") {
            return Err("this device already shares its accounts with a computer".into());
        }
        self.listen();
        let one_time = Keypair::generate();
        let code: [u8; 16] = random();
        let room = hex(&random::<16>());
        let qr = QrOffer { proto: PROTOCOL, key: one_time.public, code, room: room.clone(), addrs: self.my_addrs(), name: self.name(), expires_s: unix_s() + OFFER_TTL.as_secs() };
        self.st().offer = Some(Offer { one_time, code, room: room.clone(), expires: Instant::now() + OFFER_TTL, tries: 0, used_by: None, confirmed: false });
        // The phone may not be on this network: wait for it on the relay too.
        let me = self.clone();
        self.rt.spawn(async move {
            let Ok(mut p) = Pipe::connect_relay(&me.relay(), &room, "pc").await else { return };
            let until = tokio::time::Instant::now() + OFFER_TTL;
            while me.st().offer.as_ref().is_some_and(|o| o.room == room) {
                match tokio::time::timeout_at(until, p.recv()).await {
                    Ok(Ok(Some(Frame::Data(first)))) => {
                        me.clone().accept(p, first).await;
                        return;
                    }
                    Ok(Ok(Some(_))) => {}
                    _ => return,
                }
            }
        });
        Ok(qr.to_text())
    }

    fn listen(self: &Arc<Self>) {
        if self.st().listening.is_some() {
            return;
        }
        let me = self.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.rt.spawn(async move {
            let mut bound = None;
            // (Tests: any free one, as they run many computers at once.)
            let ports = if cfg!(test) { 0..1 } else { PORT..PORT + 10 };
            for port in ports {
                if let Ok(l) = tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
                    let port = l.local_addr().map_or(port, |a| a.port());
                    bound = Some((l, port));
                    break;
                }
            }
            let Some((l, port)) = bound else {
                let _ = tx.send(None);
                return;
            };
            let _ = tx.send(Some(port));
            // A few connections waiting for their first message at a time: anyone on the
            // network can open one.
            let waiting = Arc::new(tokio::sync::Semaphore::new(16));
            loop {
                let Ok((s, _)) = l.accept().await else {
                    // Out of file descriptors, say: not in a tight loop.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let Ok(permit) = waiting.clone().try_acquire_owned() else { continue };
                let me = me.clone();
                tokio::spawn(async move {
                    let mut p = Pipe::tcp(s);
                    let first = p.recv_data(Duration::from_secs(20)).await;
                    drop(permit);
                    if let Ok(first) = first {
                        me.accept(p, first).await;
                    }
                });
            }
        });
        if let Ok(Some(port)) = rx.recv_timeout(Duration::from_secs(3)) {
            self.st().listening = Some(port);
        } else {
            log::warn!("link: no port to listen on");
        }
    }

    /// The PC's side of a new connection: a pairing ('P') or a paired phone coming back ('K').
    async fn accept(self: Arc<Self>, mut p: Pipe, first: Vec<u8>) {
        match first.split_first() {
            Some((b'P', m1)) => match self.clone().accept_pair(&mut p, m1).await {
                Ok((ch, info)) => {
                    let (id, name, code) = (info.device.id.clone(), info.device.name.clone(), info.code.clone());
                    self.run(p, ch, id, Mode::PairPc, Some(info));
                    // The user compares the codes; the phone's yes finishes it (`Msg::Confirm`).
                    self.emit(json!({ "state": "confirm", "code": code, "name": name }));
                }
                Err(e) => log::info!("link: refused a pairing: {e}"),
            },
            Some((b'K', m1)) => match self.clone().accept_reconnect(&mut p, m1).await {
                Ok((ch, id)) => {
                    self.run(p, ch, id, Mode::Paired, None);
                }
                Err(e) => log::info!("link: refused a connection: {e}"),
            },
            _ => log::info!("link: refused a connection: not a Mosaik device"),
        }
    }

    async fn accept_pair(self: Arc<Self>, p: &mut Pipe, m1: &[u8]) -> Result<(Channel, PairInfo), String> {
        let (one_time, code) = {
            let st = self.st();
            let o = st.offer.as_ref().ok_or("no QR code on screen")?;
            if Instant::now() > o.expires {
                return Err("the QR code expired".into());
            }
            if o.tries >= 3 {
                return Err("the QR code expired".into());
            }
            (o.one_time.clone(), o.code)
        };
        let mut hs = Handshake::pair_responder(&one_time, &code)?;
        let fail = |me: &Link| {
            let mut st = me.st();
            if let Some(o) = st.offer.as_mut() {
                o.tries += 1;
                if o.tries >= 3 {
                    st.offer = None;
                }
            }
        };
        if hs.read(m1).is_err() {
            fail(&self);
            return Err("bad first message".into());
        }
        p.send(&hs.write(b"")?).await?;
        let m3 = p.recv_data(Duration::from_secs(20)).await?;
        if let Err(e) = hs.read(&m3) {
            fail(&self);
            return Err(e);
        }
        let mut ch = hs.finish()?;
        let phone_key = ch.remote_static.clone();
        let id = device_id(&phone_key);
        // The phone speaks first. An older Mosaik confirms without a check code: it never gets
        // this PC's hello (it would offer its user to confirm), and this screen says to update.
        let (name, platform) = match recv_msg(p, &mut ch).await? {
            Msg::Hello { name, platform, key, v, .. } if v >= PROTOCOL => {
                if unhex(&key).as_deref() != Some(phone_key.as_slice()) {
                    return Err("the phone's hello names another key".into());
                }
                (name, platform)
            }
            Msg::Hello { .. } => {
                let _ = send_msg(p, &mut ch, &Msg::Reject { why: "outdated".into() }).await;
                self.emit(json!({ "state": "outdated" }));
                return Err("the phone's Mosaik is too old".into());
            }
            _ => return Err("unexpected message".into()),
        };
        // A QR code serves one device. The same phone again: refused. Another one: the code got
        // out (someone saw the screen), so neither is kept.
        let refused = {
            let mut st = self.st();
            match st.offer.as_mut().filter(|o| o.code == code) {
                None => Some("used"),
                Some(o) => match o.used_by.as_deref() {
                    None => {
                        o.used_by = Some(id.clone());
                        None
                    }
                    Some(u) if u == id => Some("used"),
                    Some(_) => Some("leaked"),
                },
            }
        };
        if let Some(why) = refused {
            let _ = send_msg(p, &mut ch, &Msg::Reject { why: why.into() }).await;
            if why == "leaked" {
                self.qr_leaked(&code);
            }
            return Err(format!("the QR code was already used ({why})"));
        }
        let mine = self.my_key();
        let hello = Msg::Hello { name: self.name(), platform: Self::platform().into(), key: hex(&mine.public), addrs: self.my_addrs(), v: PROTOCOL };
        send_msg(p, &mut ch, &hello).await?;
        let code_shown = noise::sas(&ch.hash, &phone_key, &mine.public);
        let device = Device { id, name, platform, key: hex(&phone_key), room: String::new(), addrs: vec![], added_ms: now_ms(), last_ms: now_ms() };
        let hash = ch.hash.clone();
        Ok((ch, PairInfo { device, code: code_shown, hash, offer: Some(code) }))
    }

    /// Another device used the QR code (`code`) of a pairing: whoever had it is not trusted. The
    /// pairing made with it ends, even confirmed, and the PC's screen asks for a new code.
    fn qr_leaked(&self, code: &[u8; 16]) {
        let (pending, confirmed) = {
            let mut st = self.st();
            let Some(o) = st.offer.take_if(|o| o.code == *code) else { return };
            let pending = st.pairing.take_if(|p| p.pc && p.offer == Some(*code));
            let confirmed = o.confirmed;
            (pending, o.used_by.filter(|_| confirmed))
        };
        if let Some(p) = pending {
            let _ = p.conn.tx.send(Out::Msg(Msg::Reject { why: "leaked".into() }));
            let _ = p.conn.tx.send(Out::Close);
        }
        if let Some(id) = confirmed {
            log::warn!("link: a second device used the QR code: the pairing made with it is undone");
            self.forget(&id, true);
        }
        self.emit(json!({ "state": "leaked" }));
    }

    /// A message that doesn't open on a connection made from a QR code may be another device's
    /// first pairing message (over the relay, it took the room's phone side): if it is one for
    /// that QR code, the code got out.
    fn second_pairing(&self, code: &[u8; 16], frame: &[u8]) {
        let Some((b'P', m1)) = frame.split_first() else { return };
        let one_time = match self.st().offer.as_ref().filter(|o| o.code == *code && Instant::now() <= o.expires) {
            Some(o) => o.one_time.clone(),
            None => return,
        };
        if Handshake::pair_responder(&one_time, code).is_ok_and(|mut hs| hs.read(m1).is_ok()) {
            self.qr_leaked(code);
        }
    }

    async fn accept_reconnect(self: Arc<Self>, p: &mut Pipe, m1: &[u8]) -> Result<(Channel, String), String> {
        if self.role().as_deref() != Some("pc") {
            return Err("not paired".into());
        }
        let phone = self.devices().into_iter().next().ok_or("not paired")?;
        let key = key32(&phone.key).ok_or("bad stored key")?;
        let mut hs = Handshake::reconnect(&self.my_key(), &key, false)?;
        hs.read(m1)?;
        p.send(&hs.write(b"")?).await?;
        let ch = hs.finish()?;
        Ok((ch, phone.id))
    }

    /// The PC waits for its phone on the relay, whenever they are not connected.
    pub(crate) fn spawn_relay_wait(self: &Arc<Self>, d: Device) {
        if !self.st().loops.insert(d.id.clone()) {
            return;
        }
        let me = self.clone();
        let id = d.id;
        self.rt.spawn(async move {
            let mut backoff = 5u64;
            loop {
                // Read again each time: paired again, the phone has a new room.
                let Some(d) = me.devices().into_iter().find(|x| x.id == id) else { break };
                if me.st().conns.contains_key(&d.id) {
                    me.wait_wake(Duration::from_secs(60), || !me.st().conns.contains_key(&d.id)).await;
                    continue;
                }
                match Pipe::connect_relay(&me.relay(), &d.room, "pc").await {
                    Ok(mut p) => {
                        // Until the phone speaks (it starts every handshake) or the relay drops;
                        // a wake (forgotten, paired again) looks at the device again.
                        let mut spoke = false;
                        let since = Instant::now();
                        let mut ping = tokio::time::interval(RELAY_PING);
                        ping.tick().await;
                        let mut unanswered = false;
                        loop {
                            tokio::select! {
                                f = p.recv() => match f {
                                    Ok(Some(Frame::Data(first))) => {
                                        spoke = true;
                                        me.clone().accept(p, first).await;
                                        break;
                                    }
                                    Ok(Some(_)) => unanswered = false,
                                    _ => break,
                                },
                                _ = ping.tick() => {
                                    if std::mem::replace(&mut unanswered, true) || p.ping().await.is_err() {
                                        log::info!("link: the relay no longer answers, joining it again");
                                        break;
                                    }
                                }
                                _ = me.wake.notified() => {
                                    if me.devices().iter().all(|x| x.id != d.id || x.room != d.room) {
                                        break;
                                    }
                                }
                            }
                        }
                        // One that held for a while and dropped (a sleep, another network): joined
                        // again soon.
                        if spoke || since.elapsed() > RELAY_PING {
                            backoff = 5;
                        } else {
                            // The relay closed at once: not again straight away.
                            let _ = tokio::time::timeout(Duration::from_secs(backoff), me.wake.notified()).await;
                            backoff = (backoff * 2).min(300);
                        }
                    }
                    Err(_) => {
                        let _ = tokio::time::timeout(Duration::from_secs(backoff), me.wake.notified()).await;
                        backoff = (backoff * 2).min(300);
                    }
                }
            }
            me.st().loops.remove(&id);
        });
    }

    // ---- Phone: scanning and dialing ----

    pub fn pair_scan(self: &Arc<Self>, qr: &str) -> Result<(String, String), String> {
        if self.role().as_deref() == Some("pc") {
            return Err("this computer already uses a phone's accounts".into());
        }
        let offer = QrOffer::parse(qr).ok_or("This is not a Mosaik code.")?;
        // An older PC takes the phone's yes without a check code of its own: not paired with.
        if offer.proto < PROTOCOL {
            return Err(OLD_PC.into());
        }
        if unix_s() > offer.expires_s + 5 {
            return Err(reject_text("expired"));
        }
        let me = self.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.rt.spawn(async move {
            let _ = tx.send(me.pair_scan_async(offer).await);
        });
        rx.recv_timeout(Duration::from_secs(60)).map_err(|_| NO_ANSWER.to_string())?
    }

    async fn pair_scan_async(self: Arc<Self>, offer: QrOffer) -> Result<(String, String), String> {
        // The caller waits a minute: this ends then too.
        tokio::time::timeout(Duration::from_secs(60), self.pair_scan_steps(offer)).await.map_err(|_| NO_ANSWER.to_string())?
    }

    async fn pair_scan_steps(self: Arc<Self>, offer: QrOffer) -> Result<(String, String), String> {
        let mut p = None;
        for a in offer.addrs.iter().filter(|_| self.lan()) {
            if let Ok(x) = Pipe::connect_tcp(a, Duration::from_secs(3)).await {
                p = Some(x);
                break;
            }
        }
        let mut p = match p {
            Some(p) => p,
            None => {
                let mut r = Pipe::connect_relay(&self.relay(), &offer.room, "phone").await.map_err(|e| format!("the computer can't be reached ({e})"))?;
                r.wait_peer(Duration::from_secs(20)).await?;
                r
            }
        };
        let mine = self.my_key();
        let mut hs = Handshake::pair_initiator(&mine, &offer.key, &offer.code)?;
        let mut m1 = vec![b'P'];
        m1.extend(hs.write(b"")?);
        p.send(&m1).await?;
        hs.read(&p.recv_data(Duration::from_secs(20)).await?)?;
        p.send(&hs.write(b"")?).await?;
        let mut ch = hs.finish()?;
        let hello = Msg::Hello { name: self.name(), platform: Self::platform().into(), key: hex(&mine.public), addrs: vec![], v: PROTOCOL };
        send_msg(&mut p, &mut ch, &hello).await?;
        // The PC's hello: its name and long-term key (or why it won't pair).
        let (name, platform, key, addrs) = match recv_msg(&mut p, &mut ch).await? {
            Msg::Hello { name, platform, key, addrs, v } if v >= PROTOCOL => (name, platform, key, addrs),
            Msg::Hello { .. } => return Err(OLD_PC.into()),
            Msg::Reject { why } => return Err(reject_text(&why)),
            _ => return Err("unexpected answer".into()),
        };
        let kb = key32(&key).ok_or("bad key")?;
        let code = noise::sas(&ch.hash, &mine.public, &kb);
        let device = Device {
            id: device_id(&kb),
            name: if name.is_empty() { offer.name.clone() } else { name },
            platform,
            key,
            room: hex(&random::<16>()),
            addrs: match valid_addrs(addrs) {
                a if a.is_empty() => offer.addrs.clone(),
                a => a,
            },
            added_ms: now_ms(),
            last_ms: now_ms(),
        };
        let shown = device.name.clone();
        let hash = ch.hash.clone();
        self.run(p, ch, device.id.clone(), Mode::PairPhone, Some(PairInfo { device, code: code.clone(), hash, offer: None }));
        Ok((code, shown))
    }

    /// The user compared the codes. On the phone, yes sends the confirmation and waits for the
    /// PC to take it: only then is the PC stored. No (on either device) ends the pairing on both.
    pub fn pair_confirm(self: &Arc<Self>, ok: bool) -> Result<(), String> {
        let (rx, serial) = {
            let mut st = self.st();
            let p = st.pairing.as_mut().ok_or(PAIRING_ENDED)?;
            if !ok {
                let serial = p.conn.serial;
                drop(st);
                self.end_pairing(serial, "refused", false);
                return Ok(());
            }
            if p.pc {
                return Err("the phone confirms, not the computer".into());
            }
            if p.waiting.is_some() {
                return Err("already confirming".into());
            }
            let proof = noise::confirm_proof(&p.hash, &p.code, &p.device.room);
            let (tx, rx) = std::sync::mpsc::channel();
            p.waiting = Some(tx);
            let _ = p.conn.tx.send(Out::Msg(Msg::Confirm { room: p.device.room.clone(), proof }));
            (rx, p.conn.serial)
        };
        match rx.recv_timeout(ACCEPT_WAIT) {
            Ok(r) => r,
            Err(_) => {
                self.end_pairing(serial, "expired", false);
                Err(NO_ANSWER.into())
            }
        }
    }

    /// Ends the pairing of connection `serial`, if it still waits: the other device is told why,
    /// the connection closes, and (`tell_ui`) this device's screen hears it.
    fn end_pairing(&self, serial: u64, why: &str, tell_ui: bool) -> bool {
        let Some(p) = self.st().pairing.take_if(|p| p.conn.serial == serial) else { return false };
        let _ = p.conn.tx.send(Out::Msg(Msg::Reject { why: why.into() }));
        let _ = p.conn.tx.send(Out::Close);
        if let Some(w) = p.waiting {
            let _ = w.send(Err(reject_text(why)));
        }
        if tell_ui {
            self.emit(json!({ "state": "rejected", "why": why }));
        }
        true
    }

    /// A pairing not confirmed within `ttl` ends.
    fn expire_later(self: &Arc<Self>, serial: u64, ttl: Duration) {
        let me = Arc::downgrade(self);
        self.rt.spawn(async move {
            tokio::time::sleep(ttl).await;
            if let Some(me) = me.upgrade() {
                me.end_pairing(serial, "expired", true);
            }
        });
    }

    /// Phone: the PC took the yes. The PC is stored now, and serves from then on.
    fn accepted(self: &Arc<Self>, serial: u64) {
        let Some(mut p) = self.st().pairing.take_if(|p| p.conn.serial == serial && !p.pc && p.waiting.is_some()) else { return };
        self.inbox.set_setting("link.role", "phone");
        self.upsert(p.device.clone());
        self.st().conns.insert(p.device.id.clone(), p.conn.clone());
        self.emit(json!({ "state": "paired", "device": p.device.id, "name": p.device.name }));
        self.spawn_dial_loop(p.device.id.clone());
        if let Some(w) = p.waiting.take() {
            let _ = w.send(Ok(()));
        }
    }

    /// The phone keeps its computer connected: the local network first, else the relay.
    fn spawn_dial_loop(self: &Arc<Self>, id: String) {
        if !self.st().loops.insert(id.clone()) {
            return;
        }
        let me = self.clone();
        self.rt.spawn(async move {
            let mut backoff = 5u64;
            loop {
                let Some(d) = me.devices().into_iter().find(|x| x.id == id) else { break };
                if me.st().conns.contains_key(&id) {
                    me.wait_wake(Duration::from_secs(60), || !me.st().conns.contains_key(&id)).await;
                    continue;
                }
                // The wait before the next try is spent on the relay, where a computer that
                // wakes up finds the phone at once (an idle room costs nothing there).
                let started = Instant::now();
                let tried = tokio::select! {
                    r = me.clone().dial(&d, Some(Duration::from_secs(backoff.max(25)))) => r,
                    _ = me.wake.notified() => {
                        backoff = 5;
                        continue;
                    }
                };
                match tried {
                    Ok(()) => backoff = 5,
                    Err(e) => {
                        log::info!("link: {} not reached: {e}", d.name);
                        let rest = Duration::from_secs(backoff).saturating_sub(started.elapsed()).max(Duration::from_secs(1));
                        me.wait_wake(rest, || false).await;
                        backoff = (backoff * 2).min(300);
                    }
                }
            }
            me.st().loops.remove(&id);
        });
    }

    /// Connects to a paired computer: the local network, else the relay (`relay`: how long to
    /// wait there for the computer; None for the local network only).
    async fn dial(self: Arc<Self>, d: &Device, relay: Option<Duration>) -> Result<(), String> {
        let mut p = None;
        for a in d.addrs.iter().filter(|_| self.lan()) {
            if let Ok(x) = Pipe::connect_tcp(a, Duration::from_secs(2)).await {
                p = Some(x);
                break;
            }
        }
        let mut p = match (p, relay) {
            (Some(p), _) => p,
            (None, Some(wait)) => {
                let mut r = Pipe::connect_relay(&self.relay(), &d.room, "phone").await?;
                r.wait_peer(wait).await?;
                r
            }
            (None, None) => return Err("not on this network".into()),
        };
        let key = key32(&d.key).ok_or("bad stored key")?;
        let mut hs = Handshake::reconnect(&self.my_key(), &key, true)?;
        let mut m1 = vec![b'K'];
        m1.extend(hs.write(b"")?);
        p.send(&m1).await?;
        hs.read(&p.recv_data(Duration::from_secs(15)).await?)?;
        let ch = hs.finish()?;
        self.run(p, ch, d.id.clone(), Mode::Paired, None);
        Ok(())
    }

    // ---- The connection ----

    /// Runs a connection until it drops. A pairing (`pair`) stays out of `conns` until confirmed,
    /// and ends unconfirmed after `CONFIRM_TTL`.
    fn run(self: &Arc<Self>, mut p: Pipe, mut ch: Channel, id: String, mode: Mode, pair: Option<PairInfo>) -> Conn {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let serial = self.next.fetch_add(1, Ordering::Relaxed);
        let conn = Conn { tx, via: p.via(), serial };
        if mode == Mode::Paired {
            {
                let mut st = self.st();
                if let Some(old) = st.conns.insert(id.clone(), conn.clone()) {
                    st.retired.insert(old.serial);
                    let _ = old.tx.send(Out::Retire);
                }
            }
            self.touch(&id, None);
            self.emit(json!({ "state": "online", "device": id, "via": conn.via }));
            // Over the relay, the phone learns where the PC is, to switch to the local network.
            if self.role().as_deref() == Some("pc") && conn.via == "relay" {
                let _ = conn.tx.send(Out::Msg(Msg::Addrs { addrs: self.my_addrs() }));
            }
            // The PC catches up with the chats the phone runs.
            if self.role().as_deref() == Some("pc") {
                // Accounts left on the way when the last connection dropped go on at once.
                if self.engine().is_some_and(|e| e.link_unfinished()) {
                    self.catch_up_now();
                } else {
                    self.catch_up();
                }
            }
        }
        // A connection made from a QR code: a second device using that code shows on it too.
        let from_qr = pair.as_ref().and_then(|i| i.offer);
        if let Some(i) = pair {
            let old = self.st().pairing.replace(Pairing { conn: conn.clone(), device: i.device, code: i.code, hash: i.hash, pc: mode == Mode::PairPc, offer: i.offer, waiting: None });
            // One pairing waits at a time.
            if let Some(old) = old {
                let _ = old.conn.tx.send(Out::Close);
            }
            self.expire_later(serial, CONFIRM_TTL);
        }
        let me = self.clone();
        let id2 = id.clone();
        self.rt.spawn(async move {
            let mut ping = tokio::time::interval(Duration::from_secs(30));
            ping.tick().await;
            let mut heard = Instant::now();
            let mut ticks = 0u32;
            // When this connection closes, unless it is heard from first (`probed`).
            let mut end: Option<tokio::time::Instant> = None;
            let mut probed = false;
            'conn: loop {
                tokio::select! {
                    f = p.recv() => match f {
                        Ok(Some(Frame::Data(d))) => {
                            heard = Instant::now();
                            if std::mem::take(&mut probed) {
                                end = None;
                            }
                            match ch.open(&d) {
                                Ok(Some(m)) => match serde_json::from_slice::<Msg>(&m) {
                                    Ok(msg) => me.on_msg(&id2, serial, msg),
                                    Err(e) => log::warn!("link: unreadable message: {e}"),
                                },
                                Ok(None) => {}
                                Err(_) => {
                                    if let Some(code) = from_qr {
                                        me.second_pairing(&code, &d);
                                    }
                                    break;
                                }
                            }
                        }
                        Ok(Some(Frame::Peer | Frame::Pong)) => {}
                        _ => break,
                    },
                    _ = tokio::time::sleep_until(end.unwrap_or_else(tokio::time::Instant::now)), if end.is_some() => {
                        if probed {
                            log::info!("link: the other device no longer answers on this connection");
                        }
                        break;
                    }
                    o = rx.recv() => match o {
                        Some(Out::Msg(m)) => {
                            let Ok(frames) = ch.seal(&serde_json::to_vec(&m).unwrap_or_default()) else { break };
                            for f in frames {
                                if p.send(&f).await.is_err() {
                                    break 'conn;
                                }
                            }
                        }
                        Some(Out::Retire) => {
                            probed = false;
                            end = Some(tokio::time::Instant::now() + RETIRE);
                        }
                        Some(Out::Probe) if end.is_none() => {
                            let Ok(frames) = ch.seal(&serde_json::to_vec(&Msg::Ping).unwrap_or_default()) else { break };
                            for f in frames {
                                if p.send(&f).await.is_err() {
                                    break 'conn;
                                }
                            }
                            probed = true;
                            end = Some(tokio::time::Instant::now() + PROBE);
                        }
                        Some(Out::Probe) => {}
                        Some(Out::Close) | None => break,
                    },
                    _ = ping.tick() => {
                        if heard.elapsed() > Duration::from_secs(100) {
                            break;
                        }
                        // Every 10 minutes the PC checks its copies of the phone's logins.
                        ticks += 1;
                        // (Also on the connection the pairing was made on.)
                        if ticks % 20 == 0
                            && me.st().conns.get(&id2).is_some_and(|c| c.serial == serial)
                            && me.role().as_deref() == Some("pc")
                            && let Some(e) = me.engine.get().and_then(Weak::upgrade)
                        {
                            me.rt.spawn_blocking(move || {
                                e.link_heal();
                                // Throttled to every 6 hours inside.
                                e.link_premium_sync();
                            });
                        }
                        let Ok(frames) = ch.seal(&serde_json::to_vec(&Msg::Ping).unwrap_or_default()) else { break };
                        for f in frames {
                            if p.send(&f).await.is_err() {
                                break 'conn;
                            }
                        }
                    }
                }
            }
            me.closed(&id2, serial);
        });
        conn
    }

    /// The PC catches up with the phone: once a minute at most (a connection that keeps dropping
    /// doesn't redo it each time), but what is asked meanwhile is done when the minute ends, and
    /// what failed is tried again, less and less often, while the phone is there.
    pub(crate) fn catch_up(self: &Arc<Self>) {
        {
            let mut st = self.st();
            st.catch_up.again = true;
            if st.catch_up.running {
                // It may be waiting out a longer pause, after a failure.
                self.hurry.notify_one();
                return;
            }
            st.catch_up.running = true;
        }
        let me = self.clone();
        self.rt.spawn(async move {
            let mut failed = 0u32;
            loop {
                let wait = {
                    let st = me.st();
                    let pause = catch_up_wait(if st.catch_up.again { 0 } else { failed });
                    st.synced.map_or(Duration::ZERO, |t| pause.saturating_sub(t.elapsed()))
                };
                if !wait.is_zero() && tokio::time::timeout(wait, me.hurry.notified()).await.is_ok() {
                    continue;
                }
                let engine = me.engine.get().and_then(Weak::upgrade);
                let online = me.host_online();
                {
                    let mut st = me.st();
                    // Gone: the next connection asks again.
                    if !online || engine.is_none() || (!st.catch_up.again && failed == 0) {
                        st.catch_up.running = false;
                        return;
                    }
                    st.catch_up.again = false;
                    st.synced = Some(Instant::now());
                }
                let Some(e) = engine else { return };
                let ok = tokio::task::spawn_blocking(move || {
                    let mut ok = e.link_hosted_sync();
                    ok &= e.link_move(crate::engine_link_move::Ask::Auto).inspect_err(|e| log::info!("link: the accounts are not all here: {e}")).is_ok();
                    e.link_heal();
                    e.link_premium_sync();
                    ok
                })
                .await
                .unwrap_or(false);
                failed = if ok { 0 } else { failed + 1 };
                let mut st = me.st();
                if ok && !st.catch_up.again {
                    st.catch_up.running = false;
                    return;
                }
            }
        });
    }

    /// Catching up now, not a minute after the last one: which chats the phone runs changed.
    pub(crate) fn catch_up_now(self: &Arc<Self>) {
        self.st().synced = None;
        self.catch_up();
    }

    /// Whether this connection is a confirmed one (not a pairing still being compared), or one
    /// that was until another replaced it.
    fn is_paired(&self, id: &str, serial: u64) -> bool {
        let st = self.st();
        st.conns.get(id).is_some_and(|c| c.serial == serial) || st.retired.contains(&serial)
    }

    /// This device's accounts may have changed (a login, a logout, a state): looked at once
    /// things settle, and the paired device hears of it if they did.
    fn accounts_changed(self: &Arc<Self>) {
        {
            let mut st = self.st();
            if st.conns.is_empty() || std::mem::replace(&mut st.accounts_due, true) {
                return;
            }
        }
        let me = Arc::downgrade(self);
        self.rt.spawn(async move {
            tokio::time::sleep(ACCOUNTS_SETTLE).await;
            let Some(me) = me.upgrade() else { return };
            me.st().accounts_due = false;
            if let Some(e) = me.engine.get().and_then(Weak::upgrade) {
                me.rt.spawn_blocking(move || e.link_accounts_moved());
            }
        });
    }

    /// The engine this link is tied to, for work of its own.
    pub(crate) fn engine(&self) -> Option<Arc<Engine>> {
        self.engine.get().and_then(Weak::upgrade)
    }

    pub(crate) fn run_blocking(&self, f: impl FnOnce() + Send + 'static) {
        self.rt.spawn_blocking(f);
    }

    /// The phone tells its computers that its accounts changed (nothing about which: they ask).
    pub(crate) fn tell_accounts(&self) {
        for c in self.st().conns.values() {
            let _ = c.tx.send(Out::Msg(Msg::Change { json: json!({ "kind": "accounts", "data": { "phone": true } }).to_string() }));
        }
    }

    fn closed(&self, id: &str, serial: u64) {
        let (gone, pairing) = {
            let mut st = self.st();
            st.retired.remove(&serial);
            let pairing = st.pairing.take_if(|p| p.conn.serial == serial);
            let gone = match st.conns.get(id) {
                Some(c) if c.serial == serial => st.conns.remove(id).is_some(),
                _ => false,
            };
            (gone, pairing)
        };
        // A pairing whose connection dropped before it was confirmed ends on this side too.
        if let Some(p) = pairing {
            if let Some(w) = p.waiting {
                let _ = w.send(Err(NO_ANSWER.into()));
            }
            self.emit(json!({ "state": "rejected", "why": "closed" }));
        }
        if gone {
            self.emit(json!({ "state": "offline", "device": id }));
        }
        // Also when it was dropped before it closed (`stop`, `forget`), unless another
        // connection took its place: the answers come on that one.
        if self.conn_of(id).is_none() {
            self.fail_calls(id);
        }
        self.wake.notify_waiters();
    }

    fn conn_of(&self, id: &str) -> Option<Conn> {
        self.st().conns.get(id).cloned()
    }

    fn send(&self, id: &str, m: Msg) -> bool {
        match self.conn_of(id).or_else(|| self.st().pairing.as_ref().filter(|p| p.device.id == id).map(|p| p.conn.clone())) {
            Some(c) => c.tx.send(Out::Msg(m)).is_ok(),
            None => false,
        }
    }

    fn on_msg(self: &Arc<Self>, id: &str, serial: u64, m: Msg) {
        // A pairing not confirmed yet only says hello, yes or no: whoever has the QR code
        // must not reach the engine before the user compared the codes.
        if matches!(m, Msg::Call { .. } | Msg::Result { .. } | Msg::Change { .. } | Msg::Addrs { .. } | Msg::Unpair | Msg::Audio { .. }) && !self.is_paired(id, serial) {
            log::info!("link: a message before pairing was confirmed, dropped");
            return;
        }
        match m {
            Msg::Ping => {
                self.send(id, Msg::Pong);
            }
            Msg::Pong => {}
            // The hellos of a pairing are read before its connection runs.
            Msg::Hello { .. } => {}
            Msg::Confirm { room, proof } => {
                // The PC: the phone's yes, bound to this handshake and the code on this screen.
                let Some(p) = self.st().pairing.take_if(|p| p.conn.serial == serial && p.pc) else { return };
                if !valid_room(&room) || !noise::same(&proof, &noise::confirm_proof(&p.hash, &p.code, &room)) {
                    log::warn!("link: a pairing confirmation that doesn't match, refused");
                    let _ = p.conn.tx.send(Out::Msg(Msg::Reject { why: "code".into() }));
                    let _ = p.conn.tx.send(Out::Close);
                    self.emit(json!({ "state": "rejected", "why": "code" }));
                    return;
                }
                let mut device = p.device;
                device.room = room;
                if let Some(code) = p.offer
                    && let Some(o) = self.st().offer.as_mut().filter(|o| o.code == code)
                {
                    o.confirmed = true;
                }
                // One phone per computer: a new one replaces the old, whose connection ends.
                self.save_devices(std::slice::from_ref(&device));
                self.inbox.set_setting("link.role", "pc");
                let old: Vec<Conn> = {
                    let mut st = self.st();
                    let old = st.conns.drain().filter(|(k, _)| *k != device.id).map(|(_, c)| c).collect();
                    st.conns.insert(device.id.clone(), p.conn.clone());
                    old
                };
                for c in old {
                    let _ = c.tx.send(Out::Msg(Msg::Unpair));
                    let _ = c.tx.send(Out::Close);
                }
                // Before any call to the phone: it stores this PC on hearing it.
                let _ = p.conn.tx.send(Out::Msg(Msg::Accepted));
                self.emit(json!({ "state": "paired", "device": device.id, "name": device.name }));
                self.spawn_relay_wait(device.clone());
                if let Some(e) = self.engine.get().and_then(Weak::upgrade) {
                    let name = device.name.clone();
                    self.rt.spawn_blocking(move || e.link_paired_pc(&name));
                }
            }
            Msg::Accepted => self.accepted(serial),
            Msg::Reject { why } => {
                if let Some(p) = self.st().pairing.take_if(|p| p.conn.serial == serial) {
                    let _ = p.conn.tx.send(Out::Close);
                    if let Some(w) = p.waiting {
                        let _ = w.send(Err(reject_text(&why)));
                    }
                    self.emit(json!({ "state": "rejected", "why": why }));
                }
            }
            Msg::Call { id: call, method, args } => {
                let me = self.clone();
                let peer = id.to_string();
                self.rt.spawn_blocking(move || {
                    let mut args = args;
                    // Who asks is the connection's to say, not the message's.
                    if args.get("device_id").is_some() {
                        args["device_id"] = json!(peer);
                    }
                    let r = me.serve(&method, &args);
                    let (ok, err) = match r {
                        Ok(v) => (Some(v), None),
                        Err(e) => (None, Some(e)),
                    };
                    me.send(&peer, Msg::Result { id: call, ok, err });
                });
            }
            Msg::Result { id: call, ok, err } => {
                if let Some((_, tx)) = self.calls.lock().unwrap_or_else(|e| e.into_inner()).remove(&call) {
                    let _ = tx.send(match err {
                        Some(e) => Err(e),
                        None => Ok(ok.unwrap_or(Value::Null)),
                    });
                }
            }
            Msg::Change { json } => {
                // Off the connection's task: copying the change calls the phone back over it.
                if let Some(e) = self.engine.get().and_then(Weak::upgrade) {
                    self.rt.spawn_blocking(move || e.link_remote_change(&json));
                }
            }
            Msg::Addrs { addrs } => {
                self.touch(id, Some(valid_addrs(addrs)));
                // Over the relay: try the local network, and switch if it answers.
                if self.conn_of(id).is_some_and(|c| c.via == "relay")
                    && let Some(d) = self.devices().into_iter().find(|d| d.id == id)
                {
                    let me = self.clone();
                    self.rt.spawn(async move {
                        let _ = me.dial(&d, None).await;
                    });
                }
            }
            Msg::Unpair => self.forget(id, false),
            Msg::Audio { id: call, pcm } => {
                let Some(pcm) = unb64(&pcm) else { return };
                if self.role().as_deref() == Some("phone") {
                    // Only a call of a network the phone runs for the PC (WhatsApp's).
                    if !hosted_networks(&self.inbox).contains(&"whatsapp") || crate::wa::shared_call_account(&call).is_none() {
                        return;
                    }
                    self.voice.relayed_now(&call);
                    if let Some(out) = crate::wa::call_audio(&call, &pcm) {
                        self.send(id, Msg::Audio { id: call, pcm: b64(&out) });
                    }
                } else {
                    self.voice.heard(&call, &pcm);
                }
            }
        }
    }

    /// The PC sends its microphone for a call the phone runs (fire and forget: a lost piece is
    /// a 20 ms gap, never a delay).
    pub(crate) fn voice_send(&self, call: &str, pcm: &[u8]) {
        if let Some(c) = self.st().conns.values().next().cloned() {
            let _ = c.tx.send(Out::Msg(Msg::Audio { id: call.to_string(), pcm: b64(pcm) }));
        }
    }

    /// A call from the paired PC, run on this phone's engine.
    fn serve(&self, method: &str, args: &Value) -> Result<Value, String> {
        // The phone serves. The computer does only for the accounts it offered the phone, when
        // the user takes one there.
        let role = self.role();
        if role.as_deref() == Some("pc") {
            let s = |k: &str| args[k].as_str().unwrap_or("");
            let network = match method {
                "link_accept_telegram" => "telegram",
                "link_accept_discord" => "discord",
                _ => s("network"),
            };
            let e = self.engine().ok_or("the engine is closing")?;
            if !PC_SERVED.contains(&method) || !e.link_offered(network, s("login_id")) {
                return Err(format!("{method} can't be used from another device"));
            }
            return crate::dispatch::dispatch(&e, method, args);
        }
        if role.as_deref() != Some("phone") {
            return Err(format!("{method} can't be used from another device"));
        }
        if CALL_CONTROLS.contains(&method) {
            // A call's controls name the call: it must be one the phone runs for the PC.
            let id = args["id"].as_str().unwrap_or("");
            if !hosted_networks(&self.inbox).contains(&"whatsapp") || crate::wa::shared_call_account(id).is_none() {
                return Err(format!("{method} can't be used from the computer"));
            }
        } else {
            // Never about a chat of the private space (inbox.shared_network_of).
            may_serve(method, args, &hosted_networks(&self.inbox), |r, e| self.inbox.shared_network_of(r, e), &self.inbox.media_dir)?;
        }
        let e = self.engine.get().and_then(Weak::upgrade).ok_or("the engine is closing")?;
        let r = crate::dispatch::dispatch(&e, method, args)?;
        // A call placed or answered from the PC: its sound goes to the PC.
        match method {
            "start_call" | "start_video_call" => {
                if let Some(id) = r.as_str() {
                    self.voice.from_pc(id);
                }
            }
            "answer_call" => self.voice.from_pc(args["id"].as_str().unwrap_or("")),
            _ => {}
        }
        Ok(r)
    }

    /// The PC calls a method of the phone's engine (blocks up to `timeout`).
    pub fn call(&self, method: &str, args: Value, timeout: Duration) -> Result<Value, String> {
        let phone = self.st().conns.keys().next().cloned().ok_or(OFFLINE)?;
        self.call_to(&phone, method, args, timeout)
    }

    /// Calls a method of a paired device's engine (blocks up to `timeout`).
    pub fn call_to(&self, device: &str, method: &str, args: Value, timeout: Duration) -> Result<Value, String> {
        let conn = self.conn_of(device).ok_or(OFFLINE)?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::channel();
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).insert(id, (device.to_string(), tx));
        if conn.tx.send(Out::Msg(Msg::Call { id, method: method.into(), args })).is_err() {
            self.calls.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            return Err(OFFLINE.into());
        }
        let r = rx.recv_timeout(timeout).map_err(|_| NO_REPLY.to_string());
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        r?
    }

    /// The phone passes on the changes of the networks it runs for the PC.
    fn forward_change(self: &Arc<Self>, change: &str) {
        if change.contains("\"kind\":\"accounts\"") {
            self.accounts_changed();
        }
        if self.role().as_deref() != Some("phone") {
            return;
        }
        let conns: Vec<Conn> = self.st().conns.values().cloned().collect();
        if conns.is_empty() {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(change) else { return };
        // Some changes don't name their network: the chat's tells it.
        let net = match v["network"].as_str().filter(|n| !n.is_empty()) {
            Some(n) => n.to_string(),
            None => self.inbox.network_of(v["room_id"].as_str().unwrap_or(""), v["event_id"].as_str().unwrap_or("")).unwrap_or_default(),
        };
        if !hosted_networks(&self.inbox).contains(&net.as_str()) {
            return;
        }
        for c in conns {
            let _ = c.tx.send(Out::Msg(Msg::Change { json: change.to_string() }));
        }
    }

    /// Drops a paired device (`tell`: tell it first, if it's connected).
    pub fn forget(&self, id: &str, tell: bool) {
        if tell {
            self.send(id, Msg::Unpair);
        }
        let conn = self.st().conns.remove(id);
        if let Some(c) = conn {
            // Let the goodbye go out first.
            let tx = c.tx.clone();
            self.rt.spawn(async move {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let _ = tx.send(Out::Close);
            });
        }
        let mut list = self.devices();
        let before = list.len();
        list.retain(|d| d.id != id);
        if list.len() != before {
            let was_pc = self.role().as_deref() == Some("pc");
            self.save_devices(&list);
            self.emit(json!({ "state": "unpaired", "device": id }));
            if was_pc && let Some(e) = self.engine.get().and_then(Weak::upgrade) {
                self.rt.spawn_blocking(move || e.link_unpaired_pc());
            }
        }
        self.wake.notify_waiters();
    }
}

#[cfg(test)]
impl Link {
    /// This computer's QR code, its address made this machine's own (`through`: or another
    /// that leads to it).
    pub(crate) fn local_offer(self: &Arc<Self>, through: impl Fn(String) -> String) -> String {
        let mut o = QrOffer::parse(&self.pair_offer().unwrap()).unwrap();
        o.addrs = vec![through(format!("127.0.0.1:{}", self.st().listening.unwrap()))];
        o.to_text()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catching_up_waits_longer_after_failures() {
        assert_eq!([0, 1, 2, 5, 90].map(|n| catch_up_wait(n).as_secs()), [60, 60, 120, 960, 960]);
    }

    #[test]
    fn qr_round_trip() {
        let q = QrOffer { proto: PROTOCOL, key: [7; 32], code: [9; 16], room: "ab".repeat(16), addrs: vec!["192.168.1.20:47821".into()], name: "Office PC".into(), expires_s: 1_800_000_000 };
        let t = q.to_text();
        assert!(t.starts_with("mosaik://pair?v=1&"));
        let p = QrOffer::parse(&t).unwrap();
        assert_eq!((p.key, p.code, p.room, p.addrs, p.name, p.expires_s), (q.key, q.code, q.room, q.addrs, q.name, q.expires_s));
        assert!(QrOffer::parse("https://example.com").is_none());
        assert!(QrOffer::parse(&t.replace("v=1", "v=2")).is_none());
    }

    #[test]
    fn the_pairing_qr_reads_back_from_a_picture() {
        let q = QrOffer { proto: PROTOCOL, key: [3; 32], code: [5; 16], room: "cd".repeat(16), addrs: vec!["10.0.0.7:47821".into()], name: "PC".into(), expires_s: 1_800_000_000 };
        let text = q.to_text();
        let m = crate::qr_matrix(text.clone()).unwrap();
        // Drawn 4 pixels per module with a white margin, as a camera would see it (stride > width).
        let (scale, quiet) = (4usize, 4usize);
        let side = (m.size as usize + 2 * quiet) * scale;
        let stride = side + 16;
        let mut luma = vec![255u8; stride * side];
        for y in 0..side {
            for x in 0..side {
                let (mx, my) = ((x / scale) as isize - quiet as isize, (y / scale) as isize - quiet as isize);
                let n = m.size as isize;
                if (0..n).contains(&mx) && (0..n).contains(&my) && m.dark[(my * n + mx) as usize] {
                    luma[y * stride + x] = 0;
                }
            }
        }
        assert_eq!(crate::qr_decode(luma, side as u32, side as u32, stride as u32).as_deref(), Some(text.as_str()));
    }

    #[test]
    fn the_pc_reaches_only_the_hosted_chats_and_the_media_folder() {
        let dir = std::env::temp_dir().join(format!("mosaik-serve-{}", std::process::id()));
        let media = dir.join("media");
        std::fs::create_dir_all(&media).unwrap();
        std::fs::write(media.join("a.jpg"), b"x").unwrap();
        std::fs::write(dir.join("inbox.db"), b"secret").unwrap();
        let hosted = ["whatsapp", "signal", "sms"];
        let net = |r: &str, _e: &str| match r {
            "wa-room" => Some("whatsapp".to_string()),
            "ig-room" => Some("instagram".to_string()),
            _ => None,
        };
        let ok = |m: &str, a: Value| may_serve(m, &a, &hosted, net, &media).is_ok();
        // The link's own calls, and a hosted chat's.
        assert!(ok("link_export_session", json!({"network": "instagram", "login_id": ""})));
        assert!(ok("send_text", json!({"room_id": "wa-room", "text": "hi"})));
        assert!(ok("start_chat", json!({"network": "whatsapp", "identifier": "+41"})));
        assert!(ok("send_file", json!({"room_id": "wa-room", "path": media.join("a.jpg").to_str().unwrap()})));
        // Not on the list, not a hosted chat, no chat at all, or a file outside the media folder.
        for m in ["logout", "stop", "start_login", "media_export", "premium_forget", "set_ghost", "purge_media", "seed_demo", "link_call", "transcribe", "set_my_avatar"] {
            assert!(!ok(m, json!({"room_id": "wa-room", "network": "whatsapp"})), "{m}");
        }
        assert!(!ok("send_text", json!({"room_id": "ig-room", "text": "hi"})));
        assert!(!ok("send_text", json!({"room_id": "nowhere", "text": "hi"})));
        assert!(!ok("send_text", json!({"text": "hi"})));
        assert!(!ok("forward_message", json!({"event_id": "$e", "to_room_id": "ig-room"})));
        assert!(!ok("send_file", json!({"room_id": "wa-room", "path": dir.join("inbox.db").to_str().unwrap()})));
        assert!(!ok("send_file", json!({"room_id": "wa-room", "path": format!("{}/../inbox.db", media.display())})));
        assert!(!ok("send_file", json!({"room_id": "wa-room", "path": "/etc/passwd"})));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_qr_code_with_a_strange_room_or_addresses_is_refused() {
        let q = QrOffer { proto: PROTOCOL, key: [7; 32], code: [9; 16], room: "ab".repeat(16), addrs: vec!["192.168.1.20:47821".into(), "evil.example:22".into()], name: "PC".into(), expires_s: 1_800_000_000 };
        assert_eq!(QrOffer::parse(&q.to_text()).unwrap().addrs, vec!["192.168.1.20:47821".to_string()]);
        let bad = QrOffer { room: "../x?y#".into(), ..q };
        assert!(QrOffer::parse(&bad.to_text()).is_none());
    }

    #[test]
    fn a_pairing_not_confirmed_reaches_nothing() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        struct Silent;
        impl crate::inbox::ChangeListener for Silent {
            fn on_change(&self, _: String) {}
        }
        let inbox = Arc::new(Inbox::in_memory(Arc::new(Silent)).unwrap());
        inbox.set_setting("link.role", "phone");
        let link = Link::new(inbox.clone(), rt.handle().clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let conn = Conn { tx, via: "lan", serial: 7 };
        link.st().pairing = Some(Pairing { conn, device: test_device("pc"), code: "123 456".into(), hash: vec![1; 32], pc: false, offer: None, waiting: None });
        link.on_msg("pc", 7, Msg::Call { id: 1, method: "link_export_session".into(), args: json!({"network": "instagram", "login_id": ""}) });
        link.on_msg("pc", 7, Msg::Unpair);
        link.on_msg("pc", 7, Msg::Addrs { addrs: vec!["10.0.0.1:22".into()] });
        // Nothing answered, the pairing still waits for the user.
        assert!(rx.try_recv().is_err());
        assert!(link.st().pairing.is_some());
        assert!(!link.is_paired("pc", 7));
    }

    fn test_device(id: &str) -> Device {
        Device { id: id.into(), name: "Test".into(), platform: "linux".into(), key: String::new(), room: "ab".repeat(16), addrs: vec![], added_ms: 0, last_ms: 0 }
    }

    // ---- Pairing: the check code, the phone's yes, the PC's acceptance ----

    #[derive(Default)]
    struct Heard(Mutex<Vec<Value>>);
    impl crate::inbox::ChangeListener for Heard {
        fn on_change(&self, c: String) {
            if let Ok(v) = serde_json::from_str::<Value>(&c)
                && v["kind"] == "link"
            {
                self.0.lock().unwrap().push(v["data"].clone());
            }
        }
    }
    impl Heard {
        fn wait(&self, state: &str) -> Option<Value> {
            let end = Instant::now() + Duration::from_secs(10);
            while Instant::now() < end {
                if let Some(v) = self.0.lock().unwrap().iter().find(|v| v["state"] == state) {
                    return Some(v.clone());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            None
        }
        fn has(&self, state: &str) -> bool {
            self.0.lock().unwrap().iter().any(|v| v["state"] == state)
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()
    }

    /// A device on this machine, its relay nowhere (the local network only).
    fn device(rt: &tokio::runtime::Runtime, name: &str) -> (Arc<Link>, Arc<Heard>) {
        let heard = Arc::new(Heard::default());
        let inbox = Arc::new(Inbox::in_memory(heard.clone()).unwrap());
        inbox.set_setting("link.relay", "ws://127.0.0.1:9");
        let link = Link::new(inbox, rt.handle().clone());
        link.set_name(name);
        (link, heard)
    }

    /// The PC's QR code, its address made this machine's.
    fn local_qr(pc: &Arc<Link>) -> String {
        let mut o = QrOffer::parse(&pc.pair_offer().unwrap()).unwrap();
        o.addrs = vec![format!("127.0.0.1:{}", pc.st().listening.unwrap())];
        o.to_text()
    }

    fn wait_until(f: impl Fn() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn pairing_shows_the_same_code_and_needs_the_phones_yes() {
        let rt = runtime();
        let (pc, pc_heard) = device(&rt, "Office PC");
        let (phone, _) = device(&rt, "Pixel");
        let qr = local_qr(&pc);
        let (code, name) = phone.pair_scan(&qr).unwrap();
        assert_eq!(name, "Office PC");
        let asked = pc_heard.wait("confirm").expect("the PC shows the code");
        assert_eq!(asked["code"], code.as_str(), "both screens show the same code");
        assert_eq!(asked["name"], "Pixel");
        assert_eq!(code.len(), 7);
        // Before the yes: nothing stored on either side, the PC can't call the phone.
        std::thread::sleep(Duration::from_millis(200));
        assert!(pc.devices().is_empty() && phone.devices().is_empty());
        assert!(pc.role().is_none() && phone.role().is_none());
        assert!(!pc_heard.has("paired"));
        assert!(pc.call("networks", json!({}), Duration::from_millis(200)).is_err());
        // The computer can't say yes for the phone.
        assert!(pc.pair_confirm(true).is_err());
        phone.pair_confirm(true).unwrap();
        assert!(pc_heard.wait("paired").is_some());
        assert_eq!(phone.role().as_deref(), Some("phone"));
        assert_eq!(pc.role().as_deref(), Some("pc"));
        let (on_pc, on_phone) = (pc.devices(), phone.devices());
        assert_eq!(on_pc[0].name, "Pixel");
        assert_eq!(on_phone[0].name, "Office PC");
        assert_eq!(on_pc[0].room, on_phone[0].room, "both use the room the phone chose");
        assert_eq!(on_pc[0].id, phone.my_id());
        assert_eq!(on_phone[0].id, pc.my_id());
        // A QR code serves once: the same phone again is refused.
        let again = phone.pair_scan(&qr).unwrap_err();
        assert_eq!(again, reject_text("used"));
    }

    #[test]
    fn no_on_either_side_stores_nothing() {
        let rt = runtime();
        let (pc, pc_heard) = device(&rt, "PC");
        let (phone, phone_heard) = device(&rt, "Phone");
        // The phone says no.
        phone.pair_scan(&local_qr(&pc)).unwrap();
        pc_heard.wait("confirm").unwrap();
        phone.pair_confirm(false).unwrap();
        let r = pc_heard.wait("rejected").unwrap();
        assert_eq!(r["why"], "refused");
        assert!(pc.st().pairing.is_none() && phone.st().pairing.is_none());
        // The computer says no ("this isn't my phone"): the phone's yes then fails.
        pc_heard.0.lock().unwrap().clear();
        phone.pair_scan(&local_qr(&pc)).unwrap();
        pc_heard.wait("confirm").unwrap();
        pc.pair_confirm(false).unwrap();
        assert_eq!(phone_heard.wait("rejected").unwrap()["why"], "refused");
        assert!(phone.pair_confirm(true).is_err());
        std::thread::sleep(Duration::from_millis(200));
        assert!(!pc_heard.has("paired"));
        assert!(pc.devices().is_empty() && phone.devices().is_empty());
        assert!(pc.role().is_none() && phone.role().is_none());
    }

    #[test]
    fn a_second_device_with_the_same_qr_code_undoes_the_pairing() {
        let rt = runtime();
        let (pc, pc_heard) = device(&rt, "PC");
        let (thief, thief_heard) = device(&rt, "Thief");
        let (phone, _) = device(&rt, "Phone");
        let qr = local_qr(&pc);
        // Someone who saw the screen pairs first, and confirms on their own device.
        thief.pair_scan(&qr).unwrap();
        thief.pair_confirm(true).unwrap();
        assert!(pc_heard.wait("paired").is_some());
        assert_eq!(pc.devices().len(), 1);
        // The user's phone scans the same code: the PC sees the code got out.
        assert_eq!(phone.pair_scan(&qr).unwrap_err(), reject_text("leaked"));
        assert!(pc_heard.wait("leaked").is_some());
        assert!(wait_until(|| pc.devices().is_empty()), "the PC forgets the first device");
        assert!(wait_until(|| thief.devices().is_empty()), "the first device is told");
        assert!(thief_heard.wait("unpaired").is_some());
        assert!(phone.devices().is_empty());
        // The code is gone: a new one is needed.
        assert!(pc.st().offer.is_none());
    }

    #[test]
    fn a_second_device_before_the_yes_ends_both() {
        let rt = runtime();
        let (pc, pc_heard) = device(&rt, "PC");
        let (first, first_heard) = device(&rt, "First");
        let (second, _) = device(&rt, "Second");
        let qr = local_qr(&pc);
        first.pair_scan(&qr).unwrap();
        pc_heard.wait("confirm").unwrap();
        assert_eq!(second.pair_scan(&qr).unwrap_err(), reject_text("leaked"));
        assert_eq!(first_heard.wait("rejected").unwrap()["why"], "leaked");
        assert!(first.pair_confirm(true).is_err());
        std::thread::sleep(Duration::from_millis(200));
        assert!(!pc_heard.has("paired") && pc.devices().is_empty() && first.devices().is_empty());
    }

    #[test]
    fn a_new_phone_refuses_an_old_computers_qr_code() {
        let rt = runtime();
        let (phone, _) = device(&rt, "Phone");
        let q = QrOffer { proto: 1, key: [7; 32], code: [9; 16], room: "ab".repeat(16), addrs: vec!["127.0.0.1:9".into()], name: "PC".into(), expires_s: unix_s() + 60 };
        // Version 1 wrote no "p".
        let v1 = q.to_text().replace("p=1&", "");
        assert_eq!(QrOffer::parse(&v1).unwrap().proto, 1);
        assert_eq!(phone.pair_scan(&v1).unwrap_err(), OLD_PC);
        assert!(phone.devices().is_empty());
    }

    #[test]
    fn an_old_phone_is_refused_before_it_sees_the_computer() {
        let rt = runtime();
        let (pc, pc_heard) = device(&rt, "PC");
        let offer = QrOffer::parse(&local_qr(&pc)).unwrap();
        // What a version 1 phone reads.
        #[derive(Deserialize)]
        #[serde(tag = "t", rename_all = "snake_case")]
        #[allow(dead_code)]
        enum V1 {
            Hello { name: String },
            Reject,
        }
        let seen = rt.block_on(async {
            let mut p = Pipe::connect_tcp(&offer.addrs[0], Duration::from_secs(3)).await.unwrap();
            let mine = Keypair::generate();
            let mut hs = Handshake::pair_initiator(&mine, &offer.key, &offer.code).unwrap();
            let mut m1 = vec![b'P'];
            m1.extend(hs.write(b"").unwrap());
            p.send(&m1).await.unwrap();
            hs.read(&p.recv_data(Duration::from_secs(5)).await.unwrap()).unwrap();
            p.send(&hs.write(b"").unwrap()).await.unwrap();
            let mut ch = hs.finish().unwrap();
            let hello = json!({ "t": "hello", "name": "Old phone", "platform": "android", "key": hex(&mine.public), "addrs": [] });
            for f in ch.seal(hello.to_string().as_bytes()).unwrap() {
                p.send(&f).await.unwrap();
            }
            let d = p.recv_data(Duration::from_secs(5)).await.unwrap();
            ch.open(&d).unwrap().unwrap()
        });
        assert!(matches!(serde_json::from_slice::<Msg>(&seen).unwrap(), Msg::Reject { why } if why == "outdated"));
        // The old phone gets no hello (so no code to confirm): it reads a refusal.
        assert!(matches!(serde_json::from_slice::<V1>(&seen), Ok(V1::Reject)));
        assert!(pc_heard.wait("outdated").is_some());
        assert!(!pc_heard.has("confirm"));
        assert!(pc.st().pairing.is_none() && pc.devices().is_empty());
    }

    /// A pairing waiting on a connection whose messages go to `rx`.
    fn waiting(link: &Link, serial: u64, pc: bool) -> mpsc::UnboundedReceiver<Out> {
        let (tx, rx) = mpsc::unbounded_channel();
        let conn = Conn { tx, via: "relay", serial };
        link.st().pairing = Some(Pairing { conn, device: test_device("dev"), code: "123 456".into(), hash: vec![5; 32], pc, offer: None, waiting: None });
        rx
    }

    fn sent(rx: &mut mpsc::UnboundedReceiver<Out>) -> Vec<String> {
        let mut v = Vec::new();
        while let Ok(o) = rx.try_recv() {
            v.push(match o {
                Out::Msg(m) => serde_json::to_value(&m).unwrap()["t"].as_str().unwrap_or("").to_string(),
                Out::Close => "close".into(),
                Out::Retire => "retire".into(),
                Out::Probe => "probe".into(),
            });
        }
        v
    }

    #[test]
    fn the_computer_takes_only_a_yes_bound_to_its_code() {
        let rt = runtime();
        let (pc, heard) = device(&rt, "PC");
        let room = "cd".repeat(16);
        // No proof (version 1's yes), a proof for another code, for another handshake, for
        // another room: refused, nothing stored.
        for proof in [String::new(), noise::confirm_proof(&[5; 32], "654 321", &room), noise::confirm_proof(&[6; 32], "123 456", &room), noise::confirm_proof(&[5; 32], "123 456", &"ef".repeat(16))] {
            let mut rx = waiting(&pc, 1, true);
            pc.on_msg("dev", 1, Msg::Confirm { room: room.clone(), proof });
            assert_eq!(sent(&mut rx), ["reject", "close"]);
            assert!(pc.devices().is_empty() && pc.role().is_none() && pc.st().pairing.is_none());
        }
        assert!(!heard.has("paired"));
        // The right one: stored, and the phone is told before anything else.
        let mut rx = waiting(&pc, 2, true);
        pc.on_msg("dev", 2, Msg::Confirm { room: room.clone(), proof: noise::confirm_proof(&[5; 32], "123 456", &room) });
        assert_eq!(sent(&mut rx), ["accepted"]);
        assert_eq!(pc.role().as_deref(), Some("pc"));
        assert_eq!(pc.devices()[0].room, room);
        assert!(pc.is_paired("dev", 2));
        // A yes on a connection that isn't the pairing's does nothing.
        let mut rx = waiting(&pc, 3, true);
        pc.on_msg("dev", 4, Msg::Confirm { room: room.clone(), proof: noise::confirm_proof(&[5; 32], "123 456", &room) });
        assert!(sent(&mut rx).is_empty() && pc.st().pairing.is_some());
    }

    #[test]
    fn the_phone_stores_the_computer_only_once_it_took_the_yes() {
        let rt = runtime();
        let (phone, _) = device(&rt, "Phone");
        let mut rx = waiting(&phone, 1, false);
        // The PC's "accepted" without the user's yes: nothing.
        phone.on_msg("dev", 1, Msg::Accepted);
        assert!(phone.devices().is_empty() && phone.st().pairing.is_some());
        // A computer can't confirm on the phone's behalf: its yes is ignored.
        phone.on_msg("dev", 1, Msg::Confirm { room: "ab".repeat(16), proof: String::new() });
        assert!(phone.devices().is_empty() && phone.st().pairing.is_some());
        let p2 = phone.clone();
        let yes = std::thread::spawn(move || p2.pair_confirm(true));
        assert!(wait_until(|| phone.st().pairing.as_ref().is_some_and(|p| p.waiting.is_some())));
        assert!(phone.devices().is_empty(), "not before the computer took it");
        let out = sent(&mut rx);
        assert_eq!(out, ["confirm"]);
        phone.on_msg("dev", 1, Msg::Accepted);
        yes.join().unwrap().unwrap();
        assert_eq!(phone.role().as_deref(), Some("phone"));
        assert_eq!(phone.devices()[0].id, "dev");
        // Refused by the computer after the yes: the error says why, nothing stored.
        let (phone, _) = device(&rt, "Phone 2");
        let _rx = waiting(&phone, 1, false);
        let p2 = phone.clone();
        let yes = std::thread::spawn(move || p2.pair_confirm(true));
        assert!(wait_until(|| phone.st().pairing.as_ref().is_some_and(|p| p.waiting.is_some())));
        phone.on_msg("dev", 1, Msg::Reject { why: "code".into() });
        assert_eq!(yes.join().unwrap().unwrap_err(), reject_text("code"));
        assert!(phone.devices().is_empty() && phone.role().is_none());
    }

    #[test]
    fn a_pairing_left_unconfirmed_ends() {
        let rt = runtime();
        let (pc, heard) = device(&rt, "PC");
        let mut rx = waiting(&pc, 9, true);
        pc.expire_later(9, Duration::from_millis(50));
        assert_eq!(heard.wait("rejected").unwrap()["why"], "expired");
        assert!(pc.st().pairing.is_none());
        assert_eq!(sent(&mut rx), ["reject", "close"]);
        // A later pairing isn't ended by an earlier one's timer.
        let _rx = waiting(&pc, 10, true);
        pc.expire_later(9, Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(100));
        assert!(pc.st().pairing.is_some());
        assert_eq!(pair_confirm_err(&pc), "the phone confirms, not the computer");
    }

    fn pair_confirm_err(l: &Arc<Link>) -> String {
        l.pair_confirm(true).unwrap_err()
    }

    #[test]
    fn a_first_pairing_message_on_a_qr_connection_means_the_code_got_out() {
        let rt = runtime();
        let (pc, heard) = device(&rt, "PC");
        let offer = QrOffer::parse(&pc.pair_offer().unwrap()).unwrap();
        let code = offer.code;
        // Noise from the relay: nothing.
        pc.second_pairing(&code, b"Pxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx");
        assert!(pc.st().offer.is_some() && !heard.has("leaked"));
        // Another device's first message for this QR code.
        let mut hs = Handshake::pair_initiator(&Keypair::generate(), &offer.key, &offer.code).unwrap();
        let mut m1 = vec![b'P'];
        m1.extend(hs.write(b"").unwrap());
        pc.second_pairing(&code, &m1);
        assert!(heard.has("leaked"));
        assert!(pc.st().offer.is_none());
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(unhex(&hex(&[0, 1, 254, 255])).unwrap(), vec![0, 1, 254, 255]);
        assert!(unhex("abc").is_none());
    }
}
