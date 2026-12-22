//! RCS, through a pairing with Google Messages on the user's phone (as messages.google.com
//! does): the phone stays the one that sends and receives; Mosaik is one of its paired
//! computers. Only the phone's RCS chats come here (its SMS chats are Mosaik's own SMS).
//!
//! Written from the behaviour of Google Messages for web, with the open bridge
//! mautrix-gmessages (AGPL) read as a description only; none of its code is copied.
//!
//! - Pairing: Mosaik makes a P-256 key, an AES-256 and an HMAC-SHA256 key, asks the relay for
//!   a pairing key (`RegisterPhoneRelay`, binary protobuf) and shows the QR code
//!   `https://support.google.com/messages/?p=web_computer#?c=<base64 of {pairing key, AES key,
//!   HMAC key}>`. The phone scans it (Google Messages → Device pairing); the long poll then
//!   brings the pairing (the phone and this computer as devices, and a token).
//! - The long poll (`ReceiveMessages`, pblite) streams what the phone sends: each message is
//!   acknowledged (`AckMessages`); the data from the phone is AES-256-CTR with an HMAC-SHA256
//!   (IV, then MAC, after the ciphertext) under the pairing's keys.
//! - Requests to the phone (`SendMessage`, pblite) carry an encrypted protobuf: list the chats,
//!   list a chat's messages, send, mark read; their answers come back on the long poll with
//!   the request's ID, and new messages as update events.
//! - The token is renewed with a request signed by the P-256 key (`RegisterRefresh`).
//! - Or, without a QR code, pairing with the phone's Google account (gaia.rs): the same
//!   requests then go to the `clients6.google.com` host with the Google session's cookies.

mod errors;
mod gaia;
mod liveness;
mod media;
mod msg;
mod pblite;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};

use crate::engine::EngineError;
use crate::inbox::{Inbox, NewMessage, now_ms};
use crate::tt::pb::{self, Msg};
use pblite::W;

pub const NET: &str = "rcs";
/// The one login (one phone).
pub const LOGIN: &str = "google-messages";

const API_KEY: &str = "AIzaSyCA4RsOZUFrm9whhtGosPlJLmVPnfSHKz8";
const UA: &str = "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36";
const SEC_UA: &str = "\"Google Chrome\";v=\"152\", \"Chromium\";v=\"152\", \"Not-A.Brand\";v=\"24\"";
const QR_BASE: &str = "https://support.google.com/messages/?p=web_computer#?c=";
const BASE: &str = "https://instantmessaging-pa.googleapis.com/$rpc/google.internal.communications.instantmessaging.v1";
/// The same, for a pairing through a Google account (with its cookies).
const BASE_GOOGLE: &str = "https://instantmessaging-pa.clients6.google.com/$rpc/google.internal.communications.instantmessaging.v1";
const PBLITE: &str = "application/json+protobuf";
const PROTOBUF: &str = "application/x-protobuf";
/// Google Messages for web's version the requests name (year, month, day, then two numbers).
const CONFIG: (i64, i64, i64, i64, i64) = (2026, 9, 2, 4, 6);

// Actions of requests to the phone.
const LIST_CONVERSATIONS: u64 = 1;
const LIST_MESSAGES: u64 = 2;
const SEND_MESSAGE: u64 = 3;
const MESSAGE_READ: u64 = 10;
const TYPING_UPDATES: u64 = 12;
const GET_UPDATES: u64 = 16;
const ACK_BROWSER_PRESENCE: u64 = 17;
const DELETE_MESSAGE: u64 = 23;
const SEND_REACTION: u64 = 38;
const UPDATE_CONVERSATION: u64 = 15;
const GET_CONVERSATION: u64 = 43;
// Routes of what comes from the relay.
const ROUTE_DATA: i64 = 19;
const ROUTE_PAIR: i64 = 14;
// Message types of requests.
const BUGLE_MESSAGE: i64 = 2;
const BUGLE_ANNOTATION: i64 = 16;
/// Conversation types: only RCS chats come here.
const TYPE_RCS: u64 = 2;
/// Conversation statuses that are not chats to show (deleted, spam, blocked, trash).
const HIDDEN_STATUSES: [u64; 4] = [3, 5, 6, 8];
/// Those of them that are spam or a blocked person.
const SPAM_STATUSES: [u64; 2] = [5, 6];
/// How long after a chat went to spam an update that says otherwise is taken as a late one.
const SPAM_SETTLES_MS: i64 = 60_000;
/// Conversation statuses: in the inbox, archived, archived and kept so ("Keep archived").
const STATUS_ACTIVE: u64 = 1;
const STATUS_ARCHIVED: u64 = 2;
const STATUS_KEEP_ARCHIVED: u64 = 4;
/// Folders of ListConversations: the inbox, the archive.
const FOLDER_INBOX: u64 = 1;
const FOLDER_ARCHIVE: u64 = 2;
/// Actions of UpdateConversation that mute or unmute a conversation.
const ACTION_MUTE: u64 = 5;
const ACTION_UNMUTE: u64 = 6;

/// Whether a conversation's status says it is archived on the phone (None: a status that
/// says neither, such as deleted or spam).
pub(crate) fn status_archived(status: u64) -> Option<bool> {
    match status {
        STATUS_ARCHIVED | STATUS_KEEP_ARCHIVED => Some(true),
        STATUS_ACTIVE => Some(false),
        _ => None,
    }
}

/// An UpdateConversation request that archives a conversation or brings it back to the inbox:
/// its update (1: the conversation 1 and its new status 12), the conversation again in 3.
pub(crate) fn archive_request(conv: &str, on: bool) -> Vec<u8> {
    let mut data = vec![];
    pb::bytes(&mut data, 1, conv.as_bytes());
    pb::num(&mut data, 12, if on { STATUS_ARCHIVED } else { STATUS_ACTIVE });
    let mut req = vec![];
    pb::bytes(&mut req, 1, &data);
    pb::bytes(&mut req, 3, conv.as_bytes());
    req
}

/// An UpdateConversation request that mutes or unmutes a conversation: the action (2), the
/// conversation (3), and the conversation again in its data (6).
pub(crate) fn mute_request(conv: &str, on: bool) -> Vec<u8> {
    let mut data = vec![];
    pb::bytes(&mut data, 1, conv.as_bytes());
    let mut req = vec![];
    pb::num(&mut req, 2, if on { ACTION_MUTE } else { ACTION_UNMUTE });
    pb::bytes(&mut req, 3, conv.as_bytes());
    pb::bytes(&mut req, 6, &data);
    req
}

/// How a mute set here goes to the phone: on for good, off, or not at all for a mute with an
/// end (Google Messages has none: the phone would stay muted after it ended here).
pub(crate) fn mute_for_phone(until: i64) -> Option<bool> {
    match until {
        0 => Some(false),
        u if u < 0 => Some(true),
        _ => None,
    }
}

/// A conversation's ID: newer phones leave it out of item 1 and give it in item 31.
fn conversation_id(c: &Msg) -> String {
    Some(c.str(1)).filter(|i| !i.is_empty()).unwrap_or_else(|| c.msg(31).str(1))
}

/// Answers of SendMessage: sent, or refused for a moment (worth trying again).
const SEND_OK: u64 = 1;
const SEND_RETRY: [u64; 2] = [2, 3];

type R<T> = Result<T, EngineError>;

fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::msg(e.to_string())
}

// ---- Crypto ----

fn encrypt(aes: &[u8], hmac: &[u8], plain: &[u8]) -> Vec<u8> {
    use ctr::cipher::{KeyIvInit, StreamCipher};
    let mut iv = [0u8; 16];
    getrandom::getrandom(&mut iv).expect("random");
    let mut out = plain.to_vec();
    let key: [u8; 32] = aes.try_into().expect("32-byte key");
    ctr::Ctr128BE::<aes::Aes256>::new(&key.into(), &iv.into()).apply_keystream(&mut out);
    out.extend_from_slice(&iv);
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(hmac).expect("hmac key");
    m.update(&out);
    out.extend_from_slice(&m.finalize().into_bytes());
    out
}

fn decrypt(aes: &[u8], hmac: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    use ctr::cipher::{KeyIvInit, StreamCipher};
    if data.len() < 48 {
        return None;
    }
    let (body, mac) = data.split_at(data.len() - 32);
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(hmac).ok()?;
    m.update(body);
    m.verify_slice(mac).ok()?;
    let (ct, iv) = body.split_at(body.len() - 16);
    let mut out = ct.to_vec();
    let key: [u8; 32] = aes.try_into().ok()?;
    let iv: [u8; 16] = iv.try_into().ok()?;
    ctr::Ctr128BE::<aes::Aes256>::new(&key.into(), &iv.into()).apply_keystream(&mut out);
    Some(out)
}

// ---- Devices and auth ----

#[derive(Clone, Debug, Default, PartialEq)]
struct Device {
    user_id: i64,
    source_id: String,
    network: String,
}

impl Device {
    fn parse(b: &[u8]) -> Device {
        let m = Msg::parse(b);
        Device { user_id: m.num(1) as i64, source_id: m.str(2), network: m.str(3) }
    }
    fn pl(&self) -> W {
        let mut w = W::new().int(1, self.user_id).str(2, &self.source_id);
        if !self.network.is_empty() {
            w = w.str(3, &self.network);
        }
        w
    }
    fn from_pl(v: &Value) -> Device {
        Device { user_id: pblite::int(v, 1), source_id: pblite::string(v, 2), network: pblite::string(v, 3) }
    }
    fn json(&self) -> Value {
        json!({ "u": self.user_id, "s": self.source_id, "n": self.network })
    }
    fn of(v: &Value) -> Option<Device> {
        Some(Device { user_id: v["u"].as_i64()?, source_id: v["s"].as_str()?.to_string(), network: v["n"].as_str().unwrap_or_default().to_string() })
    }
}

#[derive(Clone, Default)]
struct Auth {
    aes: Vec<u8>,
    hmac: Vec<u8>,
    /// The P-256 key, PKCS#8.
    key: Vec<u8>,
    token: Vec<u8>,
    /// The token's life (µs) and when it ends (ms).
    ttl_us: i64,
    expiry_ms: i64,
    mobile: Option<Device>,
    browser: Option<Device>,
    /// Pairing through a Google account: the session's cookies, the phone's registration ID
    /// and Google's ID of it, the pairing attempt's ID, and this computer's web device (hex).
    cookies: BTreeMap<String, String>,
    dest: String,
    phone_id: u64,
    pairing: String,
    web_device: String,
}

impl Auth {
    fn new() -> Auth {
        let mut aes = vec![0u8; 32];
        let mut hmac = vec![0u8; 32];
        getrandom::getrandom(&mut aes).expect("random");
        getrandom::getrandom(&mut hmac).expect("random");
        let sk = p256::SecretKey::random(&mut rand_core::OsRng);
        use p256::pkcs8::EncodePrivateKey;
        let key = sk.to_pkcs8_der().map(|d| d.as_bytes().to_vec()).unwrap_or_default();
        Auth { aes, hmac, key, ..Default::default() }
    }
    fn paired(&self) -> bool {
        self.signed_in() && (self.dest.is_empty() || !self.pairing.is_empty())
    }
    /// Devices and a token: requests can go to the phone (a Google account pairing is then
    /// still to finish).
    fn signed_in(&self) -> bool {
        self.browser.is_some() && self.mobile.is_some() && !self.token.is_empty()
    }
    fn google(&self) -> bool {
        !self.dest.is_empty()
    }
    fn secret(&self) -> Option<p256::SecretKey> {
        use p256::pkcs8::DecodePrivateKey;
        p256::SecretKey::from_pkcs8_der(&self.key).ok()
    }
    fn set_token(&mut self, td: &Msg) {
        self.token = td.bytes(1).to_vec();
        let ttl = td.num(2) as i64;
        self.ttl_us = if ttl > 0 { ttl } else { 86_400_000_000 };
        self.expiry_ms = now_ms() + self.ttl_us / 1000;
    }
    fn to_json(&self) -> String {
        json!({
            "aes": B64.encode(&self.aes), "hmac": B64.encode(&self.hmac), "key": B64.encode(&self.key),
            "token": B64.encode(&self.token), "ttl": self.ttl_us, "expiry": self.expiry_ms,
            "mobile": self.mobile.as_ref().map(Device::json), "browser": self.browser.as_ref().map(Device::json),
            "cookies": self.cookies, "dest": self.dest, "phone_id": self.phone_id, "pairing": self.pairing, "web_device": self.web_device,
        })
        .to_string()
    }
    fn from_json(s: &str) -> Option<Auth> {
        let v: Value = serde_json::from_str(s).ok()?;
        let b = |k: &str| v[k].as_str().and_then(|x| B64.decode(x).ok()).unwrap_or_default();
        Some(Auth {
            aes: b("aes"),
            hmac: b("hmac"),
            key: b("key"),
            token: b("token"),
            ttl_us: v["ttl"].as_i64().unwrap_or(0),
            expiry_ms: v["expiry"].as_i64().unwrap_or(0),
            mobile: Device::of(&v["mobile"]),
            browser: Device::of(&v["browser"]),
            cookies: serde_json::from_value(v["cookies"].clone()).unwrap_or_default(),
            dest: v["dest"].as_str().unwrap_or_default().to_string(),
            phone_id: v["phone_id"].as_u64().unwrap_or(0),
            pairing: v["pairing"].as_str().unwrap_or_default().to_string(),
            web_device: v["web_device"].as_str().unwrap_or_default().to_string(),
        })
    }
}

fn config_pl() -> W {
    let (y, m, d, v1, v2) = CONFIG;
    W::new().int(3, y).int(4, m).int(5, d).int(7, v1).int(9, v2)
}

fn config_pb(out: &mut Vec<u8>) {
    let (y, m, d, v1, v2) = CONFIG;
    let mut c = vec![];
    pb::num(&mut c, 3, y as u64);
    pb::num(&mut c, 4, m as u64);
    pb::num(&mut c, 5, d as u64);
    pb::num(&mut c, 7, v1 as u64);
    pb::num(&mut c, 9, v2 as u64);
    pb::bytes(out, 7, &c);
}

/// How this computer shows on the phone's list of paired devices.
fn browser_details() -> Vec<u8> {
    let mut bd = vec![];
    pb::bytes(&mut bd, 1, UA.as_bytes());
    pb::num(&mut bd, 2, 1); // OTHER
    pb::bytes(&mut bd, 3, b"Mosaik");
    pb::num(&mut bd, 6, 2); // TABLET
    bd
}

fn uuid() -> String {
    crate::instagram::uuid4()
}

// ---- Pairing events ----

pub enum PairEvent {
    Qr(String),
    /// The emoji to pick on the phone (a Google account pairing).
    Emoji(String),
    Done,
    Failed(String),
}

/// A conversation, as sending to it and reading its events need it.
#[derive(Clone, Debug, Default)]
struct Conv {
    group: bool,
    /// Our participant ID in it (the one that sends) and its SIM payload.
    mine: String,
    sim: Vec<u8>,
    /// The others: (participant ID, phone number).
    people: Vec<(String, String)>,
}

impl Conv {
    /// The participant of a phone number (typing events name people by number).
    fn participant_of(&self, number: &str) -> Option<&str> {
        let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
        let n = digits(number);
        self.people.iter().find(|(_, num)| *num == number || (!n.is_empty() && digits(num) == n)).map(|(p, _)| p.as_str())
    }

    /// The one other person's number of a one-to-one chat (its identity across conversation
    /// IDs: Google gives a chat a new ID when it moves, from SMS to RCS for one).
    fn other_phone(&self) -> Option<&str> {
        if self.group {
            return None;
        }
        let mut numbers: Vec<&str> = self.people.iter().map(|(_, n)| n.as_str()).filter(|n| !n.is_empty()).collect();
        numbers.dedup();
        match numbers.as_slice() {
            [one] => Some(one),
            _ => None,
        }
    }
}

#[derive(Default)]
struct State {
    auth: Option<Auth>,
    session_id: String,
    error: String,
    live: bool,
    /// Our sends waiting for their echo: tmp ID → (conversation ID, local event ID).
    sending: HashMap<String, (String, String)>,
    last_tmp: u64,
    /// Conversations: ID → what sending and reading them needs.
    convs: HashMap<String, Conv>,
    /// Messages of the long poll still to take as old (the relay replays what this computer
    /// hadn't acknowledged when it connects, and says how many first): no notification.
    replayed: u32,
    listed: bool,
    /// Whether the phone answers (its pings).
    phone: liveness::Liveness,
    /// Conversations deleted, in spam or blocked on the phone: their messages don't notify.
    hidden: HashSet<String>,
    /// When a conversation went to spam (ms).
    spam_since: HashMap<String, i64>,
}

impl State {
    fn remember_send(&mut self, now: i64, conv: &str, event: &str) -> String {
        let now = now.max(0) as u64;
        // Sent again: an earlier try that comes back late is a message of its own.
        self.sending.retain(|_, (_, e)| e != event);
        loop {
            self.last_tmp = now.max(self.last_tmp + 1);
            let tmp = format!("tmp_{}", self.last_tmp % 1_000_000_000_000);
            if !self.sending.contains_key(&tmp) {
                self.sending.insert(tmp.clone(), (conv.to_string(), event.to_string()));
                return tmp;
            }
        }
    }

    fn take_send(&mut self, tmp: &str, conv: &str) -> Option<String> {
        if self.sending.get(tmp).is_some_and(|(expected, _)| expected == conv) {
            self.sending.remove(tmp).map(|(_, event)| event)
        } else {
            None
        }
    }
}

struct Inner {
    inbox: Arc<Inbox>,
    http: reqwest::Client,
    state: Mutex<State>,
    waiters: Mutex<HashMap<String, oneshot::Sender<Vec<u8>>>>,
    acks: Mutex<Vec<String>>,
    pair_tx: Mutex<Option<mpsc::UnboundedSender<PairEvent>>>,
    pair_rx: tokio::sync::Mutex<Option<mpsc::UnboundedReceiver<PairEvent>>>,
    /// Bumped to end the running poll loop.
    generation: AtomicU64,
    running: AtomicBool,
    /// A request went unanswered: the phone is pinged now rather than at its next turn.
    ping_now: tokio::sync::Notify,
}

#[derive(Clone)]
pub struct Gm(Arc<Inner>);

impl Gm {
    pub fn new(inbox: Arc<Inbox>) -> Gm {
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).build().expect("http client");
        let auth = inbox.setting("rcs.auth").and_then(|s| Auth::from_json(&s));
        let g = Gm(Arc::new(Inner {
            inbox,
            http,
            state: Mutex::new(State { auth, ..Default::default() }),
            waiters: Mutex::default(),
            acks: Mutex::default(),
            pair_tx: Mutex::default(),
            pair_rx: tokio::sync::Mutex::new(None),
            generation: AtomicU64::new(0),
            running: AtomicBool::new(false),
            ping_now: tokio::sync::Notify::new(),
        }));
        g
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self) {
        let s = self.lock().auth.as_ref().map(Auth::to_json).unwrap_or_default();
        self.0.inbox.set_setting("rcs.auth", &s);
    }

    pub fn paired(&self) -> bool {
        self.lock().auth.as_ref().is_some_and(Auth::paired)
    }

    pub fn bridge_state(&self) -> &'static str {
        let s = self.lock();
        match (s.auth.as_ref().is_some_and(Auth::paired), s.live, s.error.is_empty()) {
            (false, ..) => "LOGGED_OUT",
            // Connected to Google, but the phone everything goes through doesn't answer.
            (true, true, _) if s.phone.quiet => "PHONE_OFFLINE",
            (true, true, _) => "CONNECTED",
            (true, false, false) => "TRANSIENT_DISCONNECT",
            (true, false, true) => "CONNECTING",
        }
    }

    /// The Google session's cookies, when paired through a Google account.
    fn cookies(&self) -> BTreeMap<String, String> {
        self.lock().auth.as_ref().map(|a| a.cookies.clone()).unwrap_or_default()
    }

    fn base(&self) -> &'static str {
        if self.cookies().is_empty() { BASE } else { BASE_GOOGLE }
    }

    /// Keeps the cookies Google renews in its answers.
    fn cookies_from(&self, h: &reqwest::header::HeaderMap) {
        let mut changed = false;
        {
            let mut s = self.lock();
            let Some(a) = s.auth.as_mut().filter(|a| !a.cookies.is_empty()) else { return };
            for v in h.get_all("set-cookie").iter().filter_map(|v| v.to_str().ok()) {
                let pair = v.split(';').next().unwrap_or_default();
                if let Some((k, val)) = pair.split_once('=') {
                    let (k, val) = (k.trim(), val.trim());
                    if !k.is_empty() && a.cookies.get(k).map(String::as_str) != Some(val) {
                        a.cookies.insert(k.to_string(), val.to_string());
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.save();
        }
    }

    /// The Google session's cookies and their `SAPISIDHASH`, when paired through an account.
    fn with_cookies(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let cookies = self.cookies();
        if cookies.is_empty() {
            return rb;
        }
        let line = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
        let rb = rb.header("cookie", line);
        match cookies.get("SAPISID") {
            Some(s) => rb.header("authorization", gaia::sapisid_hash(now_ms() / 1000, s)),
            None => rb,
        }
    }

    fn headers(&self, rb: reqwest::RequestBuilder, content_type: &str) -> reqwest::RequestBuilder {
        self.with_cookies(rb)
            .header("sec-ch-ua", SEC_UA)
            .header("x-user-agent", "grpc-web-javascript/0.1")
            .header("x-goog-api-key", API_KEY)
            .header("content-type", content_type)
            .header("sec-ch-ua-mobile", "?1")
            .header("user-agent", UA)
            .header("sec-ch-ua-platform", "\"Android\"")
            .header("accept", "*/*")
            .header("origin", "https://messages.google.com")
            .header("sec-fetch-site", "cross-site")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .header("referer", "https://messages.google.com/")
            .header("accept-language", crate::client_id::accept_language())
    }

    async fn post(&self, path: &str, body: Vec<u8>, content_type: &str) -> R<(u16, Vec<u8>)> {
        let rb = self.headers(self.0.http.post(format!("{}.{path}", self.base())), content_type).timeout(Duration::from_secs(30)).body(body);
        let r = rb.send().await.map_err(err)?;
        self.cookies_from(r.headers());
        let status = r.status().as_u16();
        Ok((status, r.bytes().await.map_err(err)?.to_vec()))
    }

    fn auth_pl(&self, request_id: &str) -> W {
        let (token, google) = self.lock().auth.as_ref().map(|a| (a.token.clone(), a.google())).unwrap_or_default();
        let w = W::new().str(1, request_id).bytes(6, &token).msg(7, config_pl());
        if google { w.str(3, gaia::NETWORK) } else { w }
    }

    // ---- Pairing ----

    /// Starts a pairing: new keys, a pairing key from the relay, then the QR code to show
    /// (the first event of [Gm::next_pair_event]); the long poll waits for the phone.
    pub fn start_pair(&self, rt: &tokio::runtime::Handle) {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.0.pair_tx.lock().unwrap() = Some(tx.clone());
        if let Ok(mut g) = self.0.pair_rx.try_lock() {
            *g = Some(rx);
        }
        self.stop();
        self.lock().auth = Some(Auth::new());
        let me = self.clone();
        rt.spawn(async move {
            match me.register_relay().await {
                Ok(qr) => {
                    let _ = tx.send(PairEvent::Qr(qr));
                    me.run(false).await;
                }
                Err(e) => {
                    let _ = tx.send(PairEvent::Failed(e.to_string()));
                }
            }
        });
    }

    /// The next step of the pairing (5 minutes at most for the phone to scan the code).
    pub async fn next_pair_event(&self) -> PairEvent {
        let mut g = self.0.pair_rx.lock().await;
        let Some(rx) = g.as_mut() else { return PairEvent::Failed("No pairing going on.".into()) };
        match tokio::time::timeout(Duration::from_secs(300), rx.recv()).await {
            Ok(Some(e)) => e,
            Ok(None) => PairEvent::Failed("The pairing stopped.".into()),
            Err(_) => PairEvent::Failed("The code wasn't scanned in time.".into()),
        }
    }

    /// Starts a pairing through the phone's Google account, with the cookies of a Google
    /// session (signed in on accounts.google.com): the emoji to pick on the phone comes as
    /// the first event of [Gm::next_pair_event], then the end of the pairing.
    pub fn start_google_pair(&self, rt: &tokio::runtime::Handle, cookies: BTreeMap<String, String>) {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.0.pair_tx.lock().unwrap() = Some(tx.clone());
        if let Ok(mut g) = self.0.pair_rx.try_lock() {
            *g = Some(rx);
        }
        self.stop();
        let mut a = Auth::new();
        a.cookies = cookies;
        self.lock().auth = Some(a);
        let me = self.clone();
        rt.spawn(async move {
            if let Err(e) = me.google_pair(&tx).await {
                log::warn!("google messages: account pairing: {e}");
                me.stop();
                me.lock().auth = None;
                let _ = tx.send(PairEvent::Failed(e.to_string()));
            }
        });
    }

    async fn google_pair(&self, tx: &mpsc::UnboundedSender<PairEvent>) -> R<()> {
        // This computer's web device, as messages.google.com knows it for this account.
        let device = match self.web_device().await {
            Ok(d) => d,
            Err(e) => {
                log::info!("google messages: web config: {e}");
                uuid().replace('-', "")
            }
        };
        if let Some(a) = self.lock().auth.as_mut() {
            a.web_device = device;
        }
        let mut phones = self.sign_in().await?;
        if phones.is_empty() {
            // Seen once: a first sign-in without the phone, the next one with it.
            tokio::time::sleep(Duration::from_secs(3)).await;
            phones = self.sign_in().await?;
        }
        let phone = phones.first().cloned().ok_or_else(|| {
            err("No phone with Google Messages on this Google account. On the phone, Google Messages → Device pairing should show the same account.")
        })?;
        if phones.len() > 1 {
            log::info!("google messages: {} phones on the account, pairing with the one seen last", phones.len());
        }
        if let Some(a) = self.lock().auth.as_mut() {
            a.dest = phone.reg_id.clone();
            a.phone_id = phone.id;
        }
        // The long poll first: the phone's answers come on it.
        let me = self.clone();
        tokio::spawn(async move { me.run(false).await });
        for _ in 0..30 {
            if self.lock().live {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let mut hs = gaia::Handshake::new(uuid(), now_ms());
        let bd = browser_details();
        const KEEP: i64 = 300_000_000;
        let answer = match self.rpc(gaia::ACTION_INIT, Some(hs.init_request(&bd)), true, gaia::GAIA_2, None, Some(KEEP), Some(Duration::from_secs(20))).await {
            Ok(a) => a.unwrap_or_default(),
            Err(e) => {
                self.cancel_google_pair(&hs).await;
                // Google itself may have refused this account (error 49 and the like): said as is.
                if errors::is_refusal(&e.to_string()) {
                    return Err(e);
                }
                return Err(err("The phone didn't answer. Open Google Messages on it, check it's online, and try again."));
            }
        };
        let emoji = match hs.server_init(&answer) {
            Ok(e) => e,
            Err(e) => {
                self.cancel_google_pair(&hs).await;
                return Err(err(e));
            }
        };
        log::info!("google messages: account pairing, emoji shown");
        let _ = tx.send(PairEvent::Emoji(emoji.to_string()));
        // The phone answers our finish once the user picked an emoji on it.
        let answer = self
            .rpc(gaia::ACTION_FINISH, Some(hs.finish_request(&bd)), true, BUGLE_MESSAGE, None, Some(KEEP), Some(Duration::from_secs(290)))
            .await
            .map_err(|_| err("No emoji was picked on the phone in time."))?
            .unwrap_or_default();
        if let Some(e) = gaia::finish_error(&answer) {
            return Err(err(e));
        }
        let (aes, hmac) = hs.keys().map_err(err)?;
        if let Some(a) = self.lock().auth.as_mut() {
            a.aes = aes;
            a.hmac = hmac;
            a.pairing = hs.id.clone();
        }
        self.save();
        log::info!("google messages: paired through the Google account");
        if let Some(tx) = self.0.pair_tx.lock().unwrap().take() {
            let _ = tx.send(PairEvent::Done);
        }
        self.stop();
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            me.connect().await;
        });
        Ok(())
    }

    async fn cancel_google_pair(&self, hs: &gaia::Handshake) {
        let _ = self.rpc(gaia::ACTION_CANCEL, None, true, gaia::GAIA_2, Some(hs.id.clone()), Some(300_000_000), None).await;
    }

    /// The ID of this computer's web device for the account (messages.google.com/web/config),
    /// as hex.
    async fn web_device(&self) -> R<String> {
        let rb = self
            .with_cookies(self.0.http.get("https://messages.google.com/web/config"))
            .header("sec-ch-ua", SEC_UA)
            .header("x-goog-api-key", API_KEY)
            .header("user-agent", UA)
            .header("accept", "*/*")
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .header("referer", "https://messages.google.com/")
            .header("accept-language", crate::client_id::accept_language())
            .timeout(Duration::from_secs(30));
        let r = rb.send().await.map_err(err)?;
        self.cookies_from(r.headers());
        let status = r.status().as_u16();
        let body = r.bytes().await.map_err(err)?;
        if status != 200 {
            return Err(err(format!("HTTP {status}")));
        }
        let id = match serde_json::from_slice::<Value>(&body) {
            Ok(v) => pblite::f(&v, 5).map(|d| pblite::string(d, 4)).unwrap_or_default(),
            Err(_) => Msg::parse(&body).msg(5).str(4),
        };
        let hex = id.replace('-', "").to_lowercase();
        if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(err("no device ID"));
        }
        Ok(hex)
    }

    /// Signs in with the Google session: a token, this computer's device, and the
    /// account's phones.
    async fn sign_in(&self) -> R<Vec<gaia::Phone>> {
        let (device, spki) = {
            let s = self.lock();
            let a = s.auth.as_ref().ok_or_else(|| err("no keys"))?;
            let sk = a.secret().ok_or_else(|| err("no key"))?;
            use p256::pkcs8::EncodePublicKey;
            (a.web_device.clone(), sk.public_key().to_public_key_der().map_err(err)?.as_bytes().to_vec())
        };
        let body = gaia::sign_in_body(&uuid(), &device, &spki, config_pl());
        let (status, resp) = self.post("Registration/SignInGaia", body.to_string().into_bytes(), PBLITE).await?;
        // A refusal Google explains (an account that can't pair, a security check it wants)
        // comes first: it is a 403 too, and signing in again wouldn't help.
        if let Some(text) = errors::pairing_refusal(&resp) {
            return Err(err(text));
        }
        if status == 401 || status == 403 {
            return Err(err("Google didn't accept this session: sign in to the Google account again."));
        }
        if status != 200 {
            return Err(err(format!("Google answered {status}: {}", String::from_utf8_lossy(&resp).chars().take(200).collect::<String>())));
        }
        let v: Value = serde_json::from_slice(&resp).map_err(err)?;
        let td = pblite::f(&v, 4).cloned().unwrap_or(Value::Null);
        let token = pblite::bytes(&td, 1);
        let me = pblite::f(&v, 3).and_then(|d| pblite::f(d, 1)).and_then(|w| pblite::f(w, 1)).map(Device::from_pl);
        let (Some(me), false) = (me, token.is_empty()) else { return Err(err("Google gave no token for this account.")) };
        if let Some(a) = self.lock().auth.as_mut() {
            a.token = token;
            let ttl = pblite::int(&td, 2);
            a.ttl_us = if ttl > 0 { ttl } else { 86_400_000_000 };
            a.expiry_ms = now_ms() + a.ttl_us / 1000;
            a.mobile = Some(Device { source_id: me.source_id.to_lowercase(), ..me.clone() });
            a.browser = Some(me);
        }
        Ok(gaia::phones(&v))
    }

    async fn register_relay(&self) -> R<String> {
        let (spki, aes, hmac) = {
            let s = self.lock();
            let a = s.auth.as_ref().ok_or_else(|| err("no keys"))?;
            let sk = a.secret().ok_or_else(|| err("no key"))?;
            use p256::pkcs8::EncodePublicKey;
            let spki = sk.public_key().to_public_key_der().map_err(err)?.as_bytes().to_vec();
            (spki, a.aes.clone(), a.hmac.clone())
        };
        let mut am = vec![];
        pb::bytes(&mut am, 1, uuid().as_bytes());
        pb::bytes(&mut am, 3, b"Bugle");
        config_pb(&mut am);
        let bd = browser_details();
        let mut ek = vec![];
        pb::num(&mut ek, 1, 2);
        pb::bytes(&mut ek, 2, &spki);
        let mut kd = vec![];
        pb::bytes(&mut kd, 6, &ek);
        let mut body = vec![];
        pb::bytes(&mut body, 1, &am);
        pb::bytes(&mut body, 3, &bd);
        pb::bytes(&mut body, 4, &kd);
        let (status, resp) = self.post("Pairing/RegisterPhoneRelay", body, PROTOBUF).await?;
        if status != 200 {
            return Err(err(format!("Google Messages answered {status}")));
        }
        let m = Msg::parse(&resp);
        let pairing_key = m.bytes(3).to_vec();
        if pairing_key.is_empty() {
            return Err(err("Google Messages gave no pairing key"));
        }
        if let Some(a) = self.lock().auth.as_mut() {
            a.set_token(&m.msg(5));
        }
        let mut url_data = vec![];
        pb::bytes(&mut url_data, 1, &pairing_key);
        pb::bytes(&mut url_data, 2, &aes);
        pb::bytes(&mut url_data, 3, &hmac);
        Ok(format!("{QR_BASE}{}", B64.encode(url_data)))
    }

    fn paired_in(&self, data: &[u8]) {
        let m = Msg::parse(data);
        let p = m.msg(4);
        if p.0.is_empty() {
            if !m.msg(5).0.is_empty() {
                log::warn!("google messages: the phone ended the pairing");
                self.unpaired();
            }
            return;
        }
        {
            let mut s = self.lock();
            let Some(a) = s.auth.as_mut() else { return };
            a.mobile = Some(Device::parse(p.bytes(1)));
            a.browser = Some(Device::parse(p.bytes(3)));
            a.set_token(&p.msg(2));
        }
        self.save();
        log::info!("google messages: paired");
        if let Some(tx) = self.0.pair_tx.lock().unwrap().take() {
            let _ = tx.send(PairEvent::Done);
        }
        // As the web client does: the poll opens again, logged in.
        self.stop();
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            me.connect().await;
        });
    }

    fn unpaired(&self) {
        self.lock().auth = None;
        self.0.inbox.set_setting("rcs.auth", "");
        self.stop();
        self.0.inbox.emit("bridge_state", "", "", NET, None);
    }

    /// Unpairs this computer from the phone (and forgets the pairing here).
    pub async fn logout(&self) {
        let browser = self.lock().auth.as_ref().and_then(|a| a.browser.clone());
        let pairing = self.lock().auth.as_ref().filter(|a| a.google()).map(|a| a.pairing.clone());
        if let Some(p) = pairing {
            // A Google account pairing ends on the phone.
            let mut req = vec![];
            pb::bytes(&mut req, 1, p.as_bytes());
            let _ = self.request(gaia::ACTION_UNPAIR, Some(req), BUGLE_MESSAGE, None, true, false).await;
        } else if let Some(b) = browser {
            let token = self.lock().auth.as_ref().map(|a| a.token.clone()).unwrap_or_default();
            let mut am = vec![];
            pb::bytes(&mut am, 1, uuid().as_bytes());
            pb::bytes(&mut am, 6, &token);
            config_pb(&mut am);
            let mut bd = vec![];
            pb::num(&mut bd, 1, b.user_id as u64);
            pb::bytes(&mut bd, 2, b.source_id.as_bytes());
            pb::bytes(&mut bd, 3, b.network.as_bytes());
            let mut body = vec![];
            pb::bytes(&mut body, 1, &am);
            pb::bytes(&mut body, 2, &bd);
            let _ = self.post("Pairing/RevokeRelayPairing", body, PROTOBUF).await;
        }
        self.unpaired();
    }

    // ---- Connection ----

    fn stop(&self) {
        self.0.generation.fetch_add(1, Ordering::SeqCst);
        let mut s = self.lock();
        s.live = false;
        s.phone = Default::default();
    }

    pub fn disconnect(&self) {
        self.stop();
        self.0.inbox.emit("bridge_state", "", "", NET, None);
    }

    /// Connects with the saved pairing: the token renewed when near its end, the long poll,
    /// then the phone told this computer is active and the chats read.
    pub async fn connect(&self) {
        if !self.paired() || self.0.running.load(Ordering::SeqCst) {
            return;
        }
        if let Err(e) = self.refresh_token().await {
            log::warn!("google messages token: {e}");
        }
        let me = self.clone();
        tokio::spawn(async move { me.run(true).await });
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            me.send_acks().await;
            if let Err(e) = me.set_active().await {
                log::warn!("google messages active session: {e}");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Err(e) = me.list_conversations().await {
                log::warn!("google messages chats: {e}");
            }
        });
        // Acknowledgements every 5 s while connected.
        let me = self.clone();
        let round = self.0.generation.load(Ordering::SeqCst);
        tokio::spawn(async move {
            while me.0.generation.load(Ordering::SeqCst) == round {
                tokio::time::sleep(Duration::from_secs(5)).await;
                me.send_acks().await;
            }
        });
        let me = self.clone();
        tokio::spawn(async move { me.watch_phone(round).await });
    }

    /// Pings the phone while connected, so one that stopped answering is shown as such rather
    /// than as connected.
    async fn watch_phone(&self, round: u64) {
        let current = || self.0.generation.load(Ordering::SeqCst) == round;
        while current() {
            let wait = self.lock().phone.wait();
            let urgent = tokio::select! {
                _ = tokio::time::sleep(wait) => false,
                _ = self.0.ping_now.notified() => true,
            };
            let sent = now_ms();
            {
                let mut s = self.lock();
                // Not connected ourselves: nothing to say of the phone.
                if !s.live || !s.phone.due(sent, urgent) {
                    continue;
                }
                s.phone.last_ping_ms = sent;
            }
            if let Err(e) = self.request(liveness::PING, Some(liveness::PING_BODY.to_vec()), BUGLE_MESSAGE, None, true, false).await {
                log::info!("google messages ping: {e}");
                continue;
            }
            tokio::time::sleep(if urgent { liveness::ANSWER_URGENT } else { liveness::ANSWER }).await;
            let (quiet, rearm) = {
                let mut s = self.lock();
                if !current() || !s.live {
                    continue;
                }
                let before = s.phone.timeouts;
                let quiet = s.phone.missed(sent);
                (quiet, s.phone.timeouts > before && s.phone.timeouts == liveness::REARM_AFTER)
            };
            if quiet {
                log::info!("google messages: the phone doesn't answer");
                self.0.inbox.emit("bridge_state", "", "", NET, None);
            }
            if rearm && let Err(e) = self.set_active().await {
                log::info!("google messages active session: {e}");
            }
        }
    }

    /// The phone sent something: it answers (again), and what was missed meanwhile is read.
    fn phone_sign(&self) {
        let back = self.lock().phone.sign(now_ms());
        if back.shown {
            log::info!("google messages: the phone answers again");
            self.0.inbox.emit("bridge_state", "", "", NET, None);
        }
        if back.catch_up && tokio::runtime::Handle::try_current().is_ok() {
            let me = self.clone();
            tokio::spawn(async move {
                if let Err(e) = me.set_active().await {
                    log::info!("google messages active session: {e}");
                }
                if let Err(e) = me.list_conversations().await {
                    log::info!("google messages chats: {e}");
                }
            });
        }
    }

    async fn refresh_token(&self) -> R<()> {
        let (expiry, browser, token, sk) = {
            let s = self.lock();
            let a = s.auth.as_ref().ok_or_else(|| err("not paired"))?;
            (a.expiry_ms, a.browser.clone(), a.token.clone(), a.secret())
        };
        let google = self.lock().auth.as_ref().is_some_and(Auth::google);
        // Renewed an hour before its end.
        if expiry - now_ms() > 3_600_000 {
            return Ok(());
        }
        let (Some(browser), Some(sk)) = (browser, sk) else { return Err(err("not paired")) };
        let request_id = uuid();
        let ts = now_ms() * 1000;
        let digest = Sha256::digest(format!("{request_id}:{ts}").as_bytes());
        use p256::ecdsa::{Signature, SigningKey, signature::hazmat::PrehashSigner};
        let sig: Signature = SigningKey::from(&sk).sign_prehash(&digest).map_err(err)?;
        let body = W::new()
            .msg(1, {
                let w = W::new().str(1, &request_id).bytes(6, &token).msg(7, config_pl());
                if google { w.str(3, gaia::NETWORK) } else { w }
            })
            .msg(2, browser.pl())
            .int(3, ts)
            .bytes(4, sig.to_der().as_bytes())
            .msg(13, W::new().raw(9, pblite::empty()))
            .int(16, 2)
            .done();
        let url = "https://instantmessaging-pa.clients6.google.com/$rpc/google.internal.communications.instantmessaging.v1.Registration/RegisterRefresh";
        let r = self.headers(self.0.http.post(url), PBLITE).timeout(Duration::from_secs(30)).body(body.to_string()).send().await.map_err(err)?;
        self.cookies_from(r.headers());
        let status = r.status().as_u16();
        let text = r.text().await.map_err(err)?;
        if status != 200 {
            return Err(err(format!("token renewal answered {status}")));
        }
        let v: Value = serde_json::from_str(&text).map_err(err)?;
        let td = pblite::f(&v, 2).cloned().unwrap_or(Value::Null);
        let new = pblite::bytes(&td, 1);
        if new.is_empty() {
            return Err(err("no token in the answer"));
        }
        if let Some(a) = self.lock().auth.as_mut() {
            a.token = new;
            let ttl = pblite::int(&td, 2);
            a.ttl_us = if ttl > 0 { ttl } else { 86_400_000_000 };
            a.expiry_ms = now_ms() + a.ttl_us / 1000;
        }
        self.save();
        Ok(())
    }

    /// The long poll, again and again while this generation lasts (`logged_in`: after
    /// pairing; before, it only waits for the pairing).
    async fn run(&self, logged_in: bool) {
        let round = self.0.generation.load(Ordering::SeqCst);
        if logged_in {
            self.0.running.store(true, Ordering::SeqCst);
        }
        let mut wait = 2u64;
        while self.0.generation.load(Ordering::SeqCst) == round {
            match self.poll_once(round).await {
                Ok(()) => wait = 2,
                Err(e) => {
                    log::info!("google messages poll: {e}");
                    {
                        let mut s = self.lock();
                        s.live = false;
                        s.error = e.to_string();
                    }
                    self.0.inbox.emit("bridge_state", "", "", NET, None);
                    if e.to_string().contains("401") || e.to_string().contains("403") {
                        if logged_in && self.refresh_token().await.is_err() {
                            break;
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    wait = (wait * 2).min(120);
                }
            }
            if logged_in && self.refresh_token().await.is_err() {
                log::warn!("google messages: the token couldn't be renewed");
            }
        }
        if logged_in {
            self.0.running.store(false, Ordering::SeqCst);
        }
    }

    async fn poll_once(&self, round: u64) -> R<()> {
        let body = W::new()
            .msg(1, self.auth_pl(&uuid()))
            .msg(4, W::new().raw(2, pblite::empty()))
            .done();
        let rb = self.headers(self.0.http.post(format!("{}.Messaging/ReceiveMessages", self.base())), PBLITE).body(body.to_string());
        let mut r = rb.send().await.map_err(err)?;
        self.cookies_from(r.headers());
        let status = r.status().as_u16();
        if status != 200 {
            return Err(err(format!("HTTP {status}")));
        }
        {
            let mut s = self.lock();
            s.error.clear();
            if s.auth.as_ref().is_some_and(Auth::signed_in) {
                s.live = true;
            }
        }
        self.0.inbox.emit("bridge_state", "", "", NET, None);
        let mut stream = StreamSplitter::default();
        loop {
            if self.0.generation.load(Ordering::SeqCst) != round {
                return Ok(());
            }
            // The server keeps the stream open; a minute without anything: open it again.
            let chunk = match tokio::time::timeout(Duration::from_secs(70), r.chunk()).await {
                Ok(Ok(Some(c))) => c,
                Ok(Ok(None)) | Err(_) => return Ok(()),
                Ok(Err(e)) => return Err(err(e)),
            };
            for item in stream.feed(&chunk) {
                if let Some(data) = pblite::f(&item, 2).filter(|d| !d.is_null()) {
                    let old = {
                        let mut s = self.lock();
                        let old = s.replayed > 0;
                        s.replayed = s.replayed.saturating_sub(1);
                        old
                    };
                    self.incoming(data, old);
                } else if let Some(ack) = pblite::f(&item, 4).filter(|a| !a.is_null()) {
                    self.lock().replayed = pblite::int(ack, 1).max(0) as u32;
                }
            }
        }
    }

    /// One message of the relay (an IncomingRPCMessage).
    fn incoming(&self, m: &Value, old: bool) {
        let response_id = pblite::string(m, 1);
        if !response_id.is_empty() {
            self.0.acks.lock().unwrap().push(response_id);
        }
        let data = pblite::bytes(m, 12);
        match pblite::int(m, 2) {
            ROUTE_PAIR => self.paired_in(&data),
            ROUTE_DATA => {
                // What the relay kept from before says nothing of the phone now.
                if !old {
                    self.phone_sign();
                }
                self.data_in(&data, old)
            }
            _ => {}
        }
    }

    fn data_in(&self, data: &[u8], old: bool) {
        let d = Msg::parse(data);
        let session_id = d.str(1);
        let action = d.num(4);
        let enc = d.bytes(8);
        // The phone's answers in a Google account pairing's handshake come in the clear.
        if matches!(action, gaia::ACTION_INIT | gaia::ACTION_FINISH) && !d.bytes(5).is_empty() {
            if let Some(tx) = self.0.waiters.lock().unwrap().remove(&session_id) {
                let _ = tx.send(d.bytes(5).to_vec());
            }
            return;
        }
        if enc.is_empty() {
            return;
        }
        let (aes, hmac) = {
            let s = self.lock();
            let Some(a) = s.auth.as_ref() else { return };
            (a.aes.clone(), a.hmac.clone())
        };
        let Some(plain) = decrypt(&aes, &hmac, enc) else {
            log::info!("google messages: data that doesn't open with this pairing's keys");
            return;
        };
        // The answer to one of our requests.
        if let Some(tx) = self.0.waiters.lock().unwrap().remove(&session_id) {
            let _ = tx.send(plain);
            return;
        }
        if action == GET_UPDATES {
            self.updates_in(&plain, old);
        }
    }

    /// Update events: conversations and messages, as they change on the phone.
    fn updates_in(&self, b: &[u8], old: bool) {
        let u = Msg::parse(b);
        for c in u.msg(2).all(2) {
            self.conversation_in(c);
        }
        for m in u.msg(3).all(2) {
            self.message_in(m, !old);
        }
        if !old && !u.bytes(4).is_empty() {
            self.typing_in(u.bytes(4));
        }
        // The phone asks whether this computer is still there: it answers, as the web
        // client does (or the phone stops sending it updates).
        if u.0.iter().any(|(f, _)| *f == 7) && !old {
            let me = self.clone();
            tokio::spawn(async move {
                if let Err(e) = me.request(ACK_BROWSER_PRESENCE, None, BUGLE_MESSAGE, None, true, false).await {
                    log::info!("google messages presence: {e}");
                }
            });
        }
    }

    async fn send_acks(&self) {
        let ids: Vec<String> = std::mem::take(&mut *self.0.acks.lock().unwrap());
        if ids.is_empty() {
            return;
        }
        let browser = self.lock().auth.as_ref().and_then(|a| a.browser.clone()).unwrap_or_default();
        let acks: Vec<Value> = ids.iter().map(|id| W::new().str(1, id).msg(2, browser.pl()).done()).collect();
        let body = W::new().msg(1, self.auth_pl(&uuid())).raw(2, pblite::empty()).raw(4, Value::Array(acks)).done();
        if let Err(e) = self.post("Messaging/AckMessages", body.to_string().into_bytes(), PBLITE).await {
            log::info!("google messages acks: {e}");
        }
    }

    // ---- Requests to the phone ----

    /// Sends a request to the phone (`data`: its protobuf, encrypted here); with `answer`,
    /// waits (30 s at most) for the phone's answer, decrypted.
    async fn request(&self, action: u64, data: Option<Vec<u8>>, message_type: i64, request_id: Option<String>, ttl: bool, answer: bool) -> R<Option<Vec<u8>>> {
        let ttl_us = if ttl { Some(self.lock().auth.as_ref().map(|a| a.ttl_us).unwrap_or(0)) } else { None };
        self.rpc(action, data, false, message_type, request_id, ttl_us, answer.then(|| Duration::from_secs(30))).await
    }

    /// [Gm::request] in full: `plain` sends the data unencrypted (a Google account pairing's
    /// handshake), `ttl_us` how long the relay keeps it, `wait` how long to wait for the answer.
    async fn rpc(&self, action: u64, data: Option<Vec<u8>>, plain: bool, message_type: i64, request_id: Option<String>, ttl_us: Option<i64>, wait: Option<Duration>) -> R<Option<Vec<u8>>> {
        let request_id = request_id.unwrap_or_else(uuid);
        let (mobile, aes, hmac, session, dest) = {
            let s = self.lock();
            let a = s.auth.as_ref().filter(|a| a.signed_in()).ok_or_else(|| err("Google Messages isn't paired"))?;
            (a.mobile.clone().unwrap_or_default(), a.aes.clone(), a.hmac.clone(), s.session_id.clone(), a.dest.clone())
        };
        let mut rpc = vec![];
        pb::bytes(&mut rpc, 1, request_id.as_bytes());
        pb::num(&mut rpc, 2, action);
        match data {
            Some(d) if plain => pb::bytes(&mut rpc, 3, &d),
            Some(d) => pb::bytes(&mut rpc, 5, &encrypt(&aes, &hmac, &d)),
            None => {}
        }
        pb::bytes(&mut rpc, 6, session.as_bytes());
        let mut w = W::new()
            .msg(1, mobile.pl())
            .msg(
                2,
                W::new().str(1, &request_id).int(2, ROUTE_DATA).bytes(12, &rpc).msg(23, W::new().raw(1, pblite::empty()).int(2, message_type)),
            )
            .msg(3, W::new().str(1, &request_id).bytes(6, &self.lock().auth.as_ref().map(|a| a.token.clone()).unwrap_or_default()).msg(7, config_pl()))
            .raw(9, Value::Array(if dest.is_empty() { vec![] } else { vec![json!(B64.encode(&dest))] }));
        if let Some(t) = ttl_us {
            w = w.int(5, t);
        }
        let rx = if wait.is_some() {
            let (tx, rx) = oneshot::channel();
            self.0.waiters.lock().unwrap().insert(request_id.clone(), tx);
            Some(rx)
        } else {
            None
        };
        let (status, body) = self.post("Messaging/SendMessage", w.done().to_string().into_bytes(), PBLITE).await?;
        if status != 200 {
            self.0.waiters.lock().unwrap().remove(&request_id);
            if let Some(text) = errors::pairing_refusal(&body) {
                return Err(err(text));
            }
            return Err(err(format!("Google Messages answered {status}: {}", String::from_utf8_lossy(&body).chars().take(200).collect::<String>())));
        }
        let Some(rx) = rx else { return Ok(None) };
        match tokio::time::timeout(wait.unwrap_or_default(), rx).await {
            Ok(Ok(b)) => Ok(Some(b)),
            _ => {
                self.0.waiters.lock().unwrap().remove(&request_id);
                self.0.ping_now.notify_one();
                Err(err("The phone didn't answer (is it online?)."))
            }
        }
    }

    /// Tells the phone this computer is the active one: it then sends its updates here.
    async fn set_active(&self) -> R<()> {
        let id = uuid();
        self.lock().session_id = id.clone();
        self.request(GET_UPDATES, None, BUGLE_MESSAGE, Some(id), false, false).await.map(|_| ())
    }

    /// The phone's chats (the 50 latest of the inbox), each with its latest messages.
    pub async fn list_conversations(&self) -> R<()> {
        let first = !std::mem::replace(&mut self.lock().listed, true);
        let mut req = vec![];
        pb::num(&mut req, 2, 50);
        pb::num(&mut req, 4, FOLDER_INBOX);
        let b = self.request(LIST_CONVERSATIONS, Some(req), if first { BUGLE_ANNOTATION } else { BUGLE_MESSAGE }, None, true, true).await?.unwrap_or_default();
        let resp = Msg::parse(&b);
        let ids: Vec<String> = resp.all(2).into_iter().filter_map(|c| self.conversation_in(c)).collect();
        // The phone's archive: the chats known here that were archived there meanwhile.
        if let Err(e) = self.list_archived().await {
            log::info!("google messages archive: {e}");
        }
        for id in ids.into_iter().take(30) {
            if let Err(e) = self.list_messages(&id).await {
                log::info!("google messages history: {e}");
            }
        }
        Ok(())
    }

    /// The phone's archived chats: those that have a chat here take their status (archived);
    /// the others are not made here (their messages were never read).
    async fn list_archived(&self) -> R<()> {
        let mut req = vec![];
        pb::num(&mut req, 2, 50);
        pb::num(&mut req, 4, FOLDER_ARCHIVE);
        let b = self.request(LIST_CONVERSATIONS, Some(req), BUGLE_MESSAGE, None, true, true).await?.unwrap_or_default();
        for c in Msg::parse(&b).all(2) {
            if self.room(&conversation_id(&Msg::parse(c))).is_some() {
                self.conversation_in(c);
            }
        }
        Ok(())
    }

    /// Archives a chat on the phone, or brings it back to its inbox.
    pub async fn set_archived(&self, conv: &str, on: bool) -> R<()> {
        let b = self.request(UPDATE_CONVERSATION, Some(archive_request(conv, on)), BUGLE_MESSAGE, None, true, true).await?.unwrap_or_default();
        if Msg::parse(&b).num(1) == 0 {
            return Err(err("The phone couldn't archive it."));
        }
        Ok(())
    }

    /// Mutes a chat's notifications on the phone, or turns them back on.
    pub async fn set_muted(&self, conv: &str, on: bool) -> R<()> {
        let b = self.request(UPDATE_CONVERSATION, Some(mute_request(conv, on)), BUGLE_MESSAGE, None, true, true).await?.unwrap_or_default();
        if Msg::parse(&b).num(1) == 0 {
            return Err(err("The phone couldn't mute it."));
        }
        Ok(())
    }

    /// A chat's latest messages.
    pub async fn list_messages(&self, conv: &str) -> R<()> {
        let req = list_messages_request(conv, 25, None);
        let b = self.request(LIST_MESSAGES, Some(req), BUGLE_MESSAGE, None, true, true).await?.unwrap_or_default();
        let list = Msg::parse(&b);
        for m in list.all(2) {
            self.message_in(m, false);
        }
        Ok(())
    }

    /// Sends a text (its event shown pending here; the phone's echo confirms it).
    pub async fn send_text(&self, event: &str, conv: &str, text: &str, reply_to: Option<String>) -> R<()> {
        let mut content = vec![];
        pb::bytes(&mut content, 1, text.as_bytes());
        let mut info = vec![];
        pb::bytes(&mut info, 2, &content);
        self.send_parts(event, conv, vec![info], reply_to).await
    }

    /// Sends a photo, video, audio or file (put up encrypted first), its caption in the same
    /// message as the web client does.
    pub async fn send_media(&self, event: &str, conv: &str, data: Vec<u8>, name: &str, mime: &str, caption: &str, reply_to: Option<String>) -> R<()> {
        let content = self.upload(&data, name, mime).await?;
        let mut info = vec![];
        pb::bytes(&mut info, 3, &content);
        let mut parts = vec![info];
        if !caption.is_empty() {
            let mut c = vec![];
            pb::bytes(&mut c, 1, caption.as_bytes());
            let mut t = vec![];
            pb::bytes(&mut t, 2, &c);
            parts.push(t);
        }
        self.send_parts(event, conv, parts, reply_to).await
    }

    /// Sends a message of these parts (MessageInfo). A refusal the phone says is passing is
    /// tried again a few times (after 3, 8 and 20 s), as the web client does.
    async fn send_parts(&self, event: &str, conv: &str, parts: Vec<Vec<u8>>, reply_to: Option<String>) -> R<()> {
        let c = self.conv(conv);
        let tmp = self.lock().remember_send(now_ms(), conv, event);
        let req = send_request(conv, &tmp, &c, &parts, reply_to.as_deref());
        let mut tries = [3u64, 8, 20].into_iter();
        loop {
            // No answer isn't a refusal: Google hands the message to the phone once it is back
            // online, which sends it then. Its echo must find this message (`sending`), or it
            // would show twice, the first one as failed and ready to be sent again.
            let b = self.request(SEND_MESSAGE, Some(req.clone()), BUGLE_MESSAGE, None, true, true).await?;
            let status = b.as_ref().map(|b| Msg::parse(b).num(3)).unwrap_or(0);
            if status == SEND_OK {
                return Ok(());
            }
            match tries.next().filter(|_| SEND_RETRY.contains(&status)) {
                Some(wait) => tokio::time::sleep(Duration::from_secs(wait)).await,
                None => {
                    self.lock().sending.remove(&tmp);
                    return Err(err("The phone couldn't send it."));
                }
            }
        }
    }

    fn conv(&self, conv: &str) -> Conv {
        self.lock().convs.get(conv).cloned().unwrap_or_default()
    }

    /// Puts a file up on Google's server, encrypted with a new key: its MediaContent.
    async fn upload(&self, data: &[u8], name: &str, mime: &str) -> R<Vec<u8>> {
        let mut key = vec![0u8; 32];
        getrandom::getrandom(&mut key).map_err(err)?;
        let sealed = media::encrypt(&key, data);
        let (auth, mobile) = self.media_auth()?;
        let size = sealed.len().to_string();
        let up = |rb: reqwest::RequestBuilder| {
            rb.header("sec-ch-ua", SEC_UA)
                .header("x-goog-upload-header-content-length", &size)
                .header("sec-ch-ua-mobile", "?1")
                .header("user-agent", UA)
                .header("content-type", "application/x-www-form-urlencoded;charset=UTF-8")
                .header("sec-ch-ua-platform", "\"Android\"")
                .header("accept", "*/*")
                .header("origin", "https://messages.google.com")
                .header("sec-fetch-site", "cross-site")
                .header("sec-fetch-mode", "cors")
                .header("sec-fetch-dest", "empty")
                .header("referer", "https://messages.google.com/")
                .header("accept-language", crate::client_id::accept_language())
        };
        let r = up(self.0.http.post(media::UPLOAD_URL))
            .header("x-goog-upload-protocol", "resumable")
            .header("x-goog-upload-header-content-type", mime)
            .header("x-goog-upload-command", "start")
            .timeout(Duration::from_secs(30))
            .body(media::upload_start_body(&auth, &mobile))
            .send()
            .await
            .map_err(err)?;
        let url = r.headers().get("x-goog-upload-url").and_then(|v| v.to_str().ok()).map(str::to_string);
        let (status, Some(url)) = (r.status().as_u16(), url) else { return Err(err("Google didn't take the file.")) };
        if status != 200 {
            return Err(err(format!("upload start answered {status}")));
        }
        let r = up(self.0.http.post(url))
            .header("x-goog-upload-command", "upload, finalize")
            .header("x-goog-upload-offset", "0")
            .header("x-goog-upload-header-content-type", mime)
            .timeout(Duration::from_secs(300))
            .body(sealed)
            .send()
            .await
            .map_err(err)?;
        let status = r.status().as_u16();
        let body = r.bytes().await.map_err(err)?;
        if status != 200 {
            return Err(err(format!("upload answered {status}")));
        }
        let id = media::uploaded_id(&body).ok_or_else(|| err("Google didn't take the file."))?;
        Ok(media::content(&id, &key, name, data.len(), mime))
    }

    /// The auth message and the phone's device, as the upload server takes them (protobuf).
    fn media_auth(&self) -> R<(Vec<u8>, Vec<u8>)> {
        let s = self.lock();
        let a = s.auth.as_ref().filter(|a| a.signed_in()).ok_or_else(|| err("Google Messages isn't paired"))?;
        let mut auth = vec![];
        pb::bytes(&mut auth, 1, uuid().as_bytes());
        if a.google() {
            pb::bytes(&mut auth, 3, gaia::NETWORK.as_bytes());
        }
        pb::bytes(&mut auth, 6, &a.token);
        config_pb(&mut auth);
        let m = a.mobile.clone().unwrap_or_default();
        let mut mobile = vec![];
        pb::num(&mut mobile, 1, m.user_id as u64);
        pb::bytes(&mut mobile, 2, m.source_id.as_bytes());
        pb::bytes(&mut mobile, 3, m.network.as_bytes());
        Ok((auth, mobile))
    }

    /// Downloads a message's file (its source as message_in kept it) and opens it.
    pub async fn download(&self, source: &Value) -> R<Vec<u8>> {
        let id = source["id"].as_str().unwrap_or_default();
        let key = source["key"].as_str().and_then(|k| B64.decode(k).ok()).unwrap_or_default();
        let (auth, _) = self.media_auth()?;
        let r = self
            .0
            .http
            .get(media::UPLOAD_URL)
            .header("x-goog-download-metadata", media::download_metadata(id, &auth))
            .header("sec-ch-ua", SEC_UA)
            .header("sec-ch-ua-mobile", "?1")
            .header("user-agent", UA)
            .header("sec-ch-ua-platform", "\"Android\"")
            .header("accept", "*/*")
            .header("origin", "https://messages.google.com")
            .header("sec-fetch-site", "cross-site")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .header("referer", "https://messages.google.com/")
            .timeout(Duration::from_secs(300))
            .send()
            .await
            .map_err(err)?;
        let status = r.status().as_u16();
        let body = r.bytes().await.map_err(err)?;
        if !(200..300).contains(&status) {
            return Err(err(format!("download answered {status}")));
        }
        media::decrypt(&key, &body).ok_or_else(|| err("The file couldn't be opened."))
    }

    /// Reacts to a message (`emoji` empty: takes back `old`), as the phone sends reactions.
    pub async fn react(&self, conv: &str, message_id: &str, emoji: &str, old: &str) -> R<()> {
        // Add, switch from another one, or remove.
        let (action, key) = match (emoji.is_empty(), old.is_empty()) {
            (true, _) => (2, old),
            (false, true) => (1, emoji),
            (false, false) => (3, emoji),
        };
        let mut req = vec![];
        pb::bytes(&mut req, 1, message_id.as_bytes());
        pb::bytes(&mut req, 2, &msg::reaction_data(key));
        pb::num(&mut req, 3, action);
        let sim = self.conv(conv).sim;
        if !sim.is_empty() {
            pb::bytes(&mut req, 4, &sim);
        }
        let b = self.request(SEND_REACTION, Some(req), BUGLE_MESSAGE, None, true, true).await?.unwrap_or_default();
        if Msg::parse(&b).num(1) == 0 {
            return Err(err("The phone couldn't react to it."));
        }
        Ok(())
    }

    /// Deletes a message on the phone (Google Messages deletes for the user only).
    pub async fn delete_message(&self, message_id: &str) -> R<()> {
        let mut req = vec![];
        pb::bytes(&mut req, 2, message_id.as_bytes());
        let b = self.request(DELETE_MESSAGE, Some(req), BUGLE_MESSAGE, None, true, true).await?.unwrap_or_default();
        if Msg::parse(&b).num(2) == 0 {
            return Err(err("The phone couldn't delete it."));
        }
        Ok(())
    }

    /// Tells the chat the user is typing (or stopped).
    pub async fn typing(&self, conv: &str, on: bool) {
        let mut data = vec![];
        pb::bytes(&mut data, 1, conv.as_bytes());
        pb::num(&mut data, 3, on as u64);
        let mut req = vec![];
        pb::bytes(&mut req, 2, &data);
        let sim = self.conv(conv).sim;
        if !sim.is_empty() {
            pb::bytes(&mut req, 3, &sim);
        }
        if let Err(e) = self.request(TYPING_UPDATES, Some(req), BUGLE_MESSAGE, None, true, false).await {
            log::info!("google messages typing: {e}");
        }
    }

    /// Someone typing (or stopped): named by their number, found among the chat's people.
    fn typing_in(&self, b: &[u8]) {
        let t = Msg::parse(b).msg(2);
        let conv = t.str(1);
        let number = t.msg(2).str(2);
        let Some(room) = self.room(&conv) else { return };
        let Some(pid) = self.conv(&conv).participant_of(&number).map(str::to_string) else { return };
        let timeout = if t.num(3) == 1 { 15_000 } else { 0 };
        self.0.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": Inbox::user_id(NET, &pid), "timeout_ms": timeout, "type": "text" })));
    }

    /// Scrolled up to the oldest message here: the page before it, in the background (one at
    /// a time per chat; the phone's cursor kept until there is no more).
    pub fn want_older(&self, room: &str, conv: &str) {
        static BUSY: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
        let busy = BUSY.get_or_init(Default::default);
        let key = format!("rcs.older.{room}");
        if self.0.inbox.setting(&key).is_some_and(|c| c == "end") || !self.paired() || !busy.lock().unwrap_or_else(|e| e.into_inner()).insert(room.to_string()) {
            return;
        }
        let (me, room, conv) = (self.clone(), room.to_string(), conv.to_string());
        tokio::spawn(async move {
            if let Err(e) = me.load_older(&room, &conv, &key).await {
                log::info!("google messages older messages: {e}");
            }
            busy.lock().unwrap_or_else(|e| e.into_inner()).remove(&room);
        });
    }

    async fn load_older(&self, room: &str, conv: &str, key: &str) -> R<()> {
        // The cursor: the phone's last one, or the oldest message here.
        let saved = self.0.inbox.setting(key).and_then(|c| serde_json::from_str::<(String, i64)>(&c).ok());
        let cursor = match saved {
            Some(c) => c,
            None => self
                .0
                .inbox
                .db()
                .query_row(
                    "SELECT m.remote_id, e.ts FROM rs_message m JOIN event e ON e.event_id=m.event_id WHERE m.room_id=? AND m.remote_id NOT LIKE '%/%' AND m.remote_id NOT LIKE 'pending-%' ORDER BY e.ts LIMIT 1",
                    [room],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? * 1000)),
                )
                .map_err(|_| err("no message here yet"))?,
        };
        let req = list_messages_request(conv, 25, Some(&cursor));
        let b = self.request(LIST_MESSAGES, Some(req), BUGLE_MESSAGE, None, true, true).await?.unwrap_or_default();
        let list = Msg::parse(&b);
        let msgs = list.all(2);
        for m in &msgs {
            self.message_in(m, false);
        }
        let next = list.msg(5);
        let value = if msgs.is_empty() || next.str(1).is_empty() { "end".to_string() } else { json!([next.str(1), next.num(2) as i64]).to_string() };
        self.0.inbox.set_setting(key, &value);
        Ok(())
    }

    /// Marks a chat read up to a message (the phone sends the read receipt, as RCS does).
    pub async fn mark_read(&self, conv: &str, message_id: &str) {
        let mut req = vec![];
        pb::bytes(&mut req, 2, conv.as_bytes());
        pb::bytes(&mut req, 3, message_id.as_bytes());
        if let Err(e) = self.request(MESSAGE_READ, Some(req), BUGLE_MESSAGE, None, true, false).await {
            log::info!("google messages read: {e}");
        }
    }

    // ---- Into the inbox ----

    fn room(&self, conv: &str) -> Option<String> {
        self.0
            .inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, LOGIN, conv], |r| r.get(0))
            .ok()
    }

    /// A conversation (RCS only): its chat here, its name and its people. Its ID.
    fn conversation_in(&self, b: &[u8]) -> Option<String> {
        let c = Msg::parse(b);
        if c.num(22) != TYPE_RCS {
            return None;
        }
        let id = conversation_id(&c);
        if id.is_empty() {
            return None;
        }
        let group = c.num(10) != 0;
        let mut conv = Conv { group, mine: c.str(11), ..Default::default() };
        let mut names = vec![];
        for p in c.all(20) {
            let p = Msg::parse(p);
            let pid = p.msg(1).str(3);
            if p.num(6) != 0 {
                // Ours: the participant that sends, and its SIM.
                if conv.mine.is_empty() || conv.mine == pid {
                    conv.mine = pid;
                    conv.sim = p.bytes(7).to_vec();
                }
                continue;
            }
            let number = p.msg(1).str(2);
            let shown = Some(p.str(3)).filter(|n| !n.is_empty()).or_else(|| Some(p.str(2)).filter(|n| !n.is_empty())).unwrap_or_else(|| number.clone());
            // Hidden participants (an old number of a contact) are not the chat's people.
            if !pid.is_empty() && (p.num(8) != 0 || group) {
                conv.people.push((pid.clone(), number));
                names.push((pid, shown));
            }
        }
        let last_us = c.num(5) as i64;
        let status = c.num(12);
        let known = self.room(&id);
        if !self.note_status(&id, status, now_ms()) {
            return None;
        }
        // A chat deleted, in spam or blocked on the phone: not one to show (or create) here.
        if known.is_none() && HIDDEN_STATUSES.contains(&status) {
            return None;
        }
        // One chat per person: a one-to-one chat that moved to a new ID takes its chat here
        // along, and an older ID of a person whose newer chat is here isn't shown again.
        if known.is_none()
            && let Some(phone) = conv.other_phone()
            && !self.dedup_dm(&id, phone, last_us)
        {
            return None;
        }
        if let Some(phone) = conv.other_phone() {
            self.note_dm(&id, phone, last_us);
        }
        let name = c.str(2);
        let (room, _) = self.0.inbox.room_for(NET, LOGIN, &id, !group, &name);
        if !name.is_empty() {
            self.0.inbox.set_room_field(&room, "name", &name);
        }
        for (pid, shown) in names {
            self.0.inbox.set_member(&room, &Inbox::user_id(NET, &pid), &shown, "");
        }
        self.lock().convs.insert(id.clone(), conv);
        if last_us > 0 {
            self.0.inbox.server_bump(&room, last_us / 1000, false, false);
        }
        // Archived on the phone, or back in its inbox (as a list: only a change is applied,
        // so what was set here alone stays).
        // Deleted, blocked or in spam there since: out of the inbox here, its messages kept.
        if let Some(archived) = status_archived(status).or(HIDDEN_STATUSES.contains(&status).then_some(true)) {
            self.0.inbox.chat_state_from_network(&room, &crate::inbox::NetChatState { archived: Some(archived), ..Default::default() }, false);
        }
        Some(id)
    }

    /// Keeps whether a conversation is out of the phone's inbox (deleted, spam, blocked);
    /// false for an update to ignore: one that says a chat just put in spam isn't any more
    /// (the phone sends such late ones as it moves it).
    fn note_status(&self, conv: &str, status: u64, now: i64) -> bool {
        let mut s = self.lock();
        if SPAM_STATUSES.contains(&status) {
            s.spam_since.entry(conv.to_string()).or_insert(now);
        } else if !HIDDEN_STATUSES.contains(&status) {
            if s.spam_since.get(conv).is_some_and(|t| now - t < SPAM_SETTLES_MS) {
                return false;
            }
            s.spam_since.remove(conv);
        }
        if HIDDEN_STATUSES.contains(&status) {
            s.hidden.insert(conv.to_string());
        } else {
            s.hidden.remove(conv);
        }
        true
    }

    /// The one-to-one chats known here: phone number → (conversation ID, its last message, µs).
    fn dms(&self) -> HashMap<String, (String, i64)> {
        self.0.inbox.setting("rcs.dms").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    fn set_dms(&self, dms: &HashMap<String, (String, i64)>) {
        self.0.inbox.set_setting("rcs.dms", &serde_json::to_string(dms).unwrap_or_default());
    }

    /// Keeps a one-to-one chat's latest message time (the newer of two IDs for a person wins).
    fn note_dm(&self, conv: &str, phone: &str, last_us: i64) {
        let mut dms = self.dms();
        let changed = match dms.get_mut(phone) {
            None => {
                dms.insert(phone.to_string(), (conv.to_string(), last_us));
                true
            }
            Some(e) if e.0 == conv && last_us > e.1 => {
                e.1 = last_us;
                true
            }
            Some(_) => false,
        };
        if changed {
            self.set_dms(&dms);
        }
    }

    /// A one-to-one chat seen under a conversation ID that has no chat here yet: when the same
    /// person's chat is here under another ID, it moves to the new one (its messages with it)
    /// if the new one is more recent; an older ID is not shown (false).
    fn dedup_dm(&self, conv: &str, phone: &str, last_us: i64) -> bool {
        let mut dms = self.dms();
        // This ID was another number's: that number's chat lost it.
        dms.retain(|p, (c, _)| c != conv || p == phone);
        let decision = match dms.get(phone).cloned() {
            None => true,
            Some((old, _)) if old == conv => true,
            Some((old, old_us)) if last_us > old_us => {
                let moved = self
                    .0
                    .inbox
                    .db()
                    .execute("UPDATE room SET portal_id=? WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![conv, NET, LOGIN, old])
                    .unwrap_or(0);
                if moved > 0 {
                    log::info!("google messages: a one-to-one chat moved to a new conversation ID");
                    let conv_info = self.lock().convs.remove(&old);
                    if let Some(c) = conv_info {
                        self.lock().convs.insert(conv.to_string(), c);
                    }
                }
                true
            }
            Some(_) => false,
        };
        if decision {
            dms.insert(phone.to_string(), (conv.to_string(), last_us));
        }
        self.set_dms(&dms);
        decision
    }

    /// Asks the phone for one conversation (a message came for a chat not seen yet).
    async fn get_conversation(&self, conv: &str) -> R<Option<String>> {
        let mut req = vec![];
        pb::bytes(&mut req, 1, conv.as_bytes());
        let b = self.request(GET_CONVERSATION, Some(req), BUGLE_MESSAGE, None, true, true).await?.unwrap_or_default();
        let c = Msg::parse(&b).bytes(1).to_vec();
        Ok(if c.is_empty() { None } else { self.conversation_in(&c) })
    }

    /// A message: shown in its chat (a send of ours confirmed by its echo), or the changes
    /// to one shown already (its status, reactions, a file now downloaded, deleted). A message
    /// for a chat not seen yet fetches that chat first (`live`: as it comes, not history).
    fn message_in(&self, b: &[u8], live: bool) {
        let m = msg::Message::parse(b);
        if m.id.is_empty() || m.conv.is_empty() {
            return;
        }
        if self.room(&m.conv).is_none() {
            if live && !m.deleted() && !m.tombstone() {
                let (me, b) = (self.clone(), b.to_vec());
                tokio::spawn(async move {
                    match me.get_conversation(&m.conv).await {
                        Ok(Some(_)) => me.message_in_room(&b, live),
                        Ok(None) => {}
                        Err(e) => log::info!("google messages: chat of a new message: {e}"),
                    }
                });
            }
            return;
        }
        self.message_in_room(b, live);
    }

    fn message_in_room(&self, b: &[u8], live: bool) {
        let m = msg::Message::parse(b);
        let Some(room) = self.room(&m.conv) else { return };
        let (conv, hidden) = {
            let s = self.lock();
            (s.convs.get(&m.conv).cloned().unwrap_or_default(), s.hidden.contains(&m.conv))
        };
        // In spam, blocked or deleted on the phone: kept, without a notification.
        let live = live && !hidden;
        if m.deleted() {
            self.0.inbox.redact(&room, &m.id);
            for p in m.media().into_iter().skip(1) {
                self.0.inbox.redact(&room, &part_id(&m.id, &p.action_id));
            }
            return;
        }
        // Tombstones (joined, renamed, protocol changes…): not shown.
        if m.tombstone() {
            return;
        }
        let mine = m.mine();
        if mine && let Some(ev) = self.lock().take_send(&m.tmp_id, &m.conv) {
            self.0.inbox.sent(&ev, Some(&m.id), None);
        }
        let reply = Some(&m.reply_to).filter(|r| !r.is_empty()).and_then(|r| self.0.inbox.event_of(&room, r));
        let ts = (m.ts_us / 1000).max(1);
        let sender = if mine { String::new() } else { m.sender.clone() };
        let contents = self.contents(&room, &m);
        let existed = self.0.inbox.event_of(&room, &m.id).is_some();
        for (i, (remote, mut content)) in contents.into_iter().enumerate() {
            if self.0.inbox.event_of(&room, &remote).is_some() {
                // A file the phone was still downloading is there now.
                let ready = content.get(PENDING_MEDIA).is_none();
                self.0.inbox.update_content(&room, &remote, |c| {
                    if c.get(PENDING_MEDIA).is_some() && ready {
                        let rel = c.get("m.relates_to").cloned();
                        *c = content;
                        if let Some(rel) = rel {
                            c["m.relates_to"] = rel;
                        }
                        true
                    } else {
                        false
                    }
                });
                continue;
            }
            if i == 0 && let Some(ev) = &reply {
                content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
            }
            self.0.inbox.add_message(NET, NewMessage {
                room: &room,
                remote_id: &remote,
                remote_sender: &sender,
                mine,
                ts,
                content,
                status: "sent",
                live: live && !mine && !existed,
            });
        }
        if mine {
            match msg::outgoing(m.status) {
                msg::Outgoing::Delivered => self.0.inbox.set_status(&room, &m.id, "delivered"),
                msg::Outgoing::Read => self.0.inbox.set_status(&room, &m.id, "read"),
                msg::Outgoing::Failed(why) => self.0.inbox.delivery_failed(&room, &m.id, why),
                msg::Outgoing::Sent | msg::Outgoing::Pending => {}
            }
        }
        self.reactions_in(&room, &conv, &m, live);
    }

    /// What a message shows as: (its ID here, content), the first under the message's own ID;
    /// a second photo or file of the same message under `<id>/<part>`.
    fn contents(&self, room: &str, m: &msg::Message) -> Vec<(String, Value)> {
        let text = m.text();
        let media = m.media();
        let mut out = vec![];
        for (i, p) in media.iter().enumerate() {
            let Some(md) = &p.media else { continue };
            let caption = if i == 0 && media.len() == 1 { text.as_str() } else { "" };
            let id = if i == 0 { m.id.clone() } else { part_id(&m.id, &p.action_id) };
            out.push((id, self.media_content(room, md, caption)));
        }
        if media.len() > 1 && !text.is_empty() {
            out.push((part_id(&m.id, "text"), json!({ "msgtype": "m.text", "body": text })));
        }
        if out.is_empty() && !text.is_empty() {
            out.push((m.id.clone(), json!({ "msgtype": "m.text", "body": text })));
        }
        out
    }

    /// A photo, video or file: downloaded on first view (media_path), or, while the phone
    /// hasn't put it up yet, a line saying so (filled in when it has).
    fn media_content(&self, room: &str, md: &msg::Media, caption: &str) -> Value {
        if !md.ready() {
            let mut c = json!({ "msgtype": "m.notice", "body": WAITING_MEDIA, PENDING_MEDIA: true });
            if !caption.is_empty() {
                c["body"] = json!(format!("{WAITING_MEDIA}\n{caption}"));
            }
            return c;
        }
        let source = json!({ "type": "gm", "id": md.id, "key": B64.encode(&md.key), "mime": md.mime, "name": md.name });
        let uri = self.0.inbox.media_later(room, &source);
        let mut info = json!({ "mimetype": md.mime });
        if md.size > 0 {
            info["size"] = json!(md.size);
        }
        if md.w > 0 && md.h > 0 {
            info["w"] = json!(md.w);
            info["h"] = json!(md.h);
        }
        let mut c = json!({ "msgtype": md.msgtype(), "url": uri, "info": info, "body": md.name });
        if !md.name.is_empty() {
            c["filename"] = json!(md.name);
        }
        crate::inbox::set_caption(&mut c, caption);
        c
    }

    /// A message's reactions as the phone has them now (all of them, each person's one).
    fn reactions_in(&self, room: &str, conv: &Conv, m: &msg::Message, live: bool) {
        let Some(target) = self.0.inbox.event_of(room, &m.id) else { return };
        let mut senders = vec![];
        for (emoji, who) in &m.reactions {
            for pid in who {
                let mine = !conv.mine.is_empty() && *pid == conv.mine;
                let user = if mine { crate::inbox::ME.to_string() } else { Inbox::user_id(NET, pid) };
                let had: Option<String> = self
                    .0
                    .inbox
                    .db()
                    .query_row("SELECT key FROM reaction WHERE target=? AND sender=?", rusqlite::params![target, user], |r| r.get(0))
                    .ok();
                if had.as_deref() != Some(emoji.as_str()) {
                    if live {
                        self.0.inbox.react(NET, room, &m.id, pid, mine, emoji, now_ms());
                    } else {
                        self.0.inbox.react_from_history(NET, room, &m.id, pid, mine, emoji, (m.ts_us / 1000).max(1));
                    }
                }
                senders.push(user);
            }
        }
        self.0.inbox.keep_reactions(room, &m.id, &senders);
    }
}

/// Marks a message whose file the phone is still downloading (replaced once it has).
const PENDING_MEDIA: &str = "com.mosaik.gm_pending";
const WAITING_MEDIA: &str = "Waiting for the phone to download this file.";

/// The ID here of a message's second photo or file (and its text, then).
fn part_id(id: &str, part: &str) -> String {
    format!("{id}/{part}")
}

/// A SendMessage request: the message's parts, from our participant, with the chat's SIM.
fn send_request(conv: &str, tmp: &str, c: &Conv, parts: &[Vec<u8>], reply_to: Option<&str>) -> Vec<u8> {
    let mut payload = vec![];
    pb::bytes(&mut payload, 1, tmp.as_bytes());
    pb::bytes(&mut payload, 7, conv.as_bytes());
    if !c.mine.is_empty() {
        pb::bytes(&mut payload, 9, c.mine.as_bytes());
    }
    for p in parts {
        pb::bytes(&mut payload, 10, p);
    }
    pb::bytes(&mut payload, 12, tmp.as_bytes());
    let mut req = vec![];
    pb::bytes(&mut req, 2, conv.as_bytes());
    pb::bytes(&mut req, 3, &payload);
    // The SIM the chat goes through (a phone with two SIMs sends with the chat's own).
    if !c.sim.is_empty() {
        pb::bytes(&mut req, 4, &c.sim);
    }
    pb::bytes(&mut req, 5, tmp.as_bytes());
    if let Some(r) = reply_to.filter(|r| !r.is_empty()) {
        let mut rp = vec![];
        pb::bytes(&mut rp, 1, r.as_bytes());
        pb::bytes(&mut req, 8, &rp);
    }
    req
}

/// A ListMessages request: `count` messages, before a cursor (a message ID and its time, µs).
fn list_messages_request(conv: &str, count: u64, cursor: Option<&(String, i64)>) -> Vec<u8> {
    let mut req = vec![];
    pb::bytes(&mut req, 2, conv.as_bytes());
    pb::num(&mut req, 3, count);
    if let Some((id, ts)) = cursor {
        let mut c = vec![];
        pb::bytes(&mut c, 1, id.as_bytes());
        pb::num(&mut c, 2, *ts as u64);
        pb::bytes(&mut req, 5, &c);
    }
    req
}

/// Splits the long poll's stream ("[[" then the messages, comma-separated, then "]]") into
/// its JSON messages, whatever the chunks' boundaries.
#[derive(Default)]
struct StreamSplitter {
    opened: bool,
    buf: Vec<u8>,
}

impl StreamSplitter {
    fn feed(&mut self, chunk: &[u8]) -> Vec<Value> {
        self.buf.extend_from_slice(chunk);
        let mut out = vec![];
        if !self.opened {
            if self.buf.len() < 2 {
                return out;
            }
            if self.buf.starts_with(b"[[") {
                self.buf.drain(..2);
                self.opened = true;
            } else {
                self.buf.clear();
                return out;
            }
        }
        loop {
            // Separators and the end marker between messages.
            while matches!(self.buf.first(), Some(b',' | b' ' | b'\n' | b'\r' | b']')) {
                self.buf.remove(0);
            }
            if self.buf.first() != Some(&b'[') {
                return out;
            }
            let Some(end) = json_end(&self.buf) else { return out };
            let item: Vec<u8> = self.buf.drain(..end).collect();
            if let Ok(v) = serde_json::from_slice::<Value>(&item) {
                out.push(v);
            }
        }
    }
}

/// Where the JSON array at the start of `b` ends (its length), when it is all there.
fn json_end(b: &[u8]) -> Option<usize> {
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for (i, &c) in b.iter().enumerate() {
        if in_str {
            match (esc, c) {
                (true, _) => esc = false,
                (false, b'\\') => esc = true,
                (false, b'"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            b'"' => in_str = true,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_opens_with_the_pairing_keys_only() {
        let (aes, hmac) = ([1u8; 32], [2u8; 32]);
        let sealed = encrypt(&aes, &hmac, b"hello phone");
        assert_eq!(sealed.len(), 11 + 16 + 32);
        assert_eq!(decrypt(&aes, &hmac, &sealed).as_deref(), Some(b"hello phone".as_slice()));
        assert!(decrypt(&aes, &[3u8; 32], &sealed).is_none());
        let mut tampered = sealed.clone();
        tampered[0] ^= 1;
        assert!(decrypt(&aes, &hmac, &tampered).is_none());
    }

    #[test]
    fn the_stream_splits_into_messages_across_chunks() {
        let mut s = StreamSplitter::default();
        let mut got = s.feed(b"[[[null,[\"a\",19]],");
        got.extend(s.feed(b"[null,null,[]],[null,[\"b\\\"]\"]"));
        got.extend(s.feed(b"]]]"));
        assert_eq!(got.len(), 3);
        assert_eq!(pblite::string(pblite::f(&got[0], 2).unwrap(), 1), "a");
        assert_eq!(pblite::string(pblite::f(&got[2], 2).unwrap(), 1), "b\"]");
    }

    #[test]
    fn the_pairing_is_kept_and_read_back() {
        let mut a = Auth::new();
        a.token = b"t".to_vec();
        a.mobile = Some(Device { user_id: 1, source_id: "m".into(), network: "Bugle".into() });
        a.browser = Some(Device { user_id: 2, source_id: "b".into(), network: String::new() });
        let b = Auth::from_json(&a.to_json()).unwrap();
        assert!(b.paired());
        assert!(b.secret().is_some());
        assert_eq!((b.aes, b.mobile, b.browser), (a.aes, a.mobile, a.browser));
    }

    struct Sink;
    impl crate::inbox::ChangeListener for Sink {
        fn on_change(&self, _: String) {}
    }

    fn gm(tag: &str) -> Gm {
        let dir = std::env::temp_dir().join(format!("omni-gm-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Gm::new(Arc::new(Inbox::open(&dir, Arc::new(Sink)).unwrap()))
    }

    fn participant(pid: &str, number: &str, name: &str, me: bool) -> Vec<u8> {
        let mut id = vec![];
        pb::num(&mut id, 1, 1);
        pb::bytes(&mut id, 2, number.as_bytes());
        pb::bytes(&mut id, 3, pid.as_bytes());
        let mut p = vec![];
        pb::bytes(&mut p, 1, &id);
        pb::bytes(&mut p, 3, name.as_bytes());
        if me {
            pb::num(&mut p, 6, 1);
            pb::bytes(&mut p, 7, b"sim");
        }
        pb::num(&mut p, 8, 1);
        p
    }

    fn conversation(id: &str, last_us: u64, other: (&str, &str)) -> Vec<u8> {
        conversation_with_status(id, last_us, other, STATUS_ACTIVE)
    }

    fn conversation_with_status(id: &str, last_us: u64, other: (&str, &str), status: u64) -> Vec<u8> {
        let mut c = vec![];
        pb::bytes(&mut c, 1, id.as_bytes());
        pb::bytes(&mut c, 2, b"Alice");
        pb::num(&mut c, 5, last_us);
        pb::bytes(&mut c, 11, b"me1");
        pb::num(&mut c, 12, status);
        pb::bytes(&mut c, 20, &participant("me1", "+15550000", "", true));
        pb::bytes(&mut c, 20, &participant(other.0, other.1, "Alice", false));
        pb::num(&mut c, 22, TYPE_RCS);
        c
    }

    fn content_of(g: &Gm, room: &str, remote: &str) -> Value {
        let ev = g.0.inbox.event_of(room, remote).expect("message stored");
        let c: String = g.0.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap();
        serde_json::from_str(&c).unwrap()
    }

    /// Archived on the phone (or kept archived) shows archived here, back in the inbox there
    /// comes back here; what was archived here alone stays.
    #[test]
    fn the_phones_archive_both_ways() {
        assert_eq!(status_archived(STATUS_ARCHIVED), Some(true));
        assert_eq!(status_archived(STATUS_KEEP_ARCHIVED), Some(true));
        assert_eq!(status_archived(STATUS_ACTIVE), Some(false));
        assert_eq!(status_archived(3), None, "deleted says nothing of the archive");
        let g = gm("archive");
        let archived = |g: &Gm, conv: &str| -> bool {
            let room = g.room(conv).unwrap();
            let tags: String = g.0.inbox.db().query_row("SELECT tags FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
            tags.contains(crate::inbox::TAG_ARCHIVED)
        };
        g.conversation_in(&conversation("c1", 1_000, ("p2", "+15551234")));
        assert!(!archived(&g, "c1"));
        g.conversation_in(&conversation_with_status("c1", 1_100, ("p2", "+15551234"), STATUS_ARCHIVED));
        assert!(archived(&g, "c1"), "archived on the phone");
        g.conversation_in(&conversation_with_status("c1", 1_200, ("p2", "+15551234"), STATUS_ACTIVE));
        assert!(!archived(&g, "c1"), "unarchived on the phone");
        // Archived here only: the phone's list saying "inbox" again doesn't undo it.
        let room = g.room("c1").unwrap();
        g.0.inbox.tag_from_network(&room, crate::inbox::TAG_ARCHIVED, true);
        g.conversation_in(&conversation_with_status("c1", 1_300, ("p2", "+15551234"), STATUS_ACTIVE));
        assert!(archived(&g, "c1"));
        // A new chat first seen archived is archived here.
        g.conversation_in(&conversation_with_status("c3", 3_000, ("p4", "+15559999"), STATUS_KEEP_ARCHIVED));
        assert!(archived(&g, "c3"));
    }

    /// Deleted, in spam or blocked on the phone: out of the inbox here, its messages kept; back
    /// there, back here. A late "not spam" right after the move is ignored.
    #[test]
    fn deleted_and_spam_chats_leave_the_inbox() {
        let g = gm("hidden");
        let archived = |conv: &str| -> bool {
            let room = g.room(conv).unwrap();
            let tags: String = g.0.inbox.db().query_row("SELECT tags FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
            tags.contains(crate::inbox::TAG_ARCHIVED)
        };
        let status = |conv: &str, us: u64, st: u64| g.conversation_in(&conversation_with_status(conv, us, ("p2", if conv == "c1" { "+15551234" } else { "+15559999" }), st));
        for (n, st) in HIDDEN_STATUSES.into_iter().enumerate() {
            // Never seen here: not created.
            assert_eq!(status(&format!("new{n}"), 1, st), None);
            assert!(g.room(&format!("new{n}")).is_none());
        }
        status("c1", 1_000, STATUS_ACTIVE);
        status("c1", 1_100, 3);
        assert!(archived("c1") && g.lock().hidden.contains("c1"), "deleted on the phone");
        status("c1", 1_200, STATUS_ACTIVE);
        assert!(!archived("c1") && !g.lock().hidden.contains("c1"), "a new message there brought it back");
        status("c1", 1_300, 5);
        assert!(archived("c1"), "in spam");
        assert_eq!(status("c1", 1_300, STATUS_ACTIVE), None, "a late update");
        assert!(archived("c1"));
        g.lock().spam_since.insert("c1".into(), now_ms() - SPAM_SETTLES_MS - 1);
        status("c1", 1_400, STATUS_ACTIVE);
        assert!(!archived("c1"), "out of spam");
    }

    /// The account's state says when the phone, not Google, is what doesn't answer.
    #[test]
    fn a_phone_that_stopped_answering_shows() {
        let g = gm("quiet");
        let mut a = Auth::new();
        a.token = b"t".to_vec();
        a.mobile = Some(Device { user_id: 1, source_id: "m".into(), network: "Bugle".into() });
        a.browser = Some(Device { user_id: 2, source_id: "b".into(), network: String::new() });
        {
            let mut s = g.lock();
            s.auth = Some(a);
            s.live = true;
        }
        assert_eq!(g.bridge_state(), "CONNECTED");
        g.lock().phone.missed(now_ms());
        assert_eq!(g.bridge_state(), "PHONE_OFFLINE");
        // What the relay replays is old; anything new from the phone is a sign.
        let from_phone = W::new().str(1, "r1").int(2, ROUTE_DATA).done();
        g.incoming(&from_phone, true);
        assert_eq!(g.bridge_state(), "PHONE_OFFLINE");
        g.incoming(&from_phone, false);
        assert_eq!(g.bridge_state(), "CONNECTED");
    }

    /// Archiving and muting as the phone takes them (UpdateConversationRequest).
    #[test]
    fn archive_and_mute_requests() {
        let (on, mute) = (archive_request("c1", true), mute_request("c1", true));
        let a = Msg::parse(&on);
        assert_eq!((a.msg(1).str(1).as_str(), a.msg(1).num(12), a.str(3).as_str()), ("c1", STATUS_ARCHIVED, "c1"));
        assert_eq!(Msg::parse(&archive_request("c1", false)).msg(1).num(12), STATUS_ACTIVE);
        let m = Msg::parse(&mute);
        assert_eq!((m.num(2), m.str(3).as_str(), m.msg(6).str(1).as_str()), (ACTION_MUTE, "c1", "c1"));
        assert_eq!(Msg::parse(&mute_request("c1", false)).num(2), ACTION_UNMUTE);
        assert_eq!(mute_for_phone(-1), Some(true));
        assert_eq!(mute_for_phone(0), Some(false));
        assert_eq!(mute_for_phone(crate::inbox::now_ms() + 3_600_000), None, "a mute with an end stays here");
    }

    #[test]
    fn a_moved_one_to_one_chat_keeps_its_chat_here() {
        let g = gm("dedup");
        assert_eq!(g.conversation_in(&conversation("c1", 1_000, ("p2", "+15551234"))).as_deref(), Some("c1"));
        let room = g.room("c1").unwrap();
        // The same person under a new ID, more recent: the chat moves along, no second chat.
        assert_eq!(g.conversation_in(&conversation("c2", 2_000, ("p9", "+15551234"))).as_deref(), Some("c2"));
        assert_eq!(g.room("c2").as_deref(), Some(room.as_str()));
        assert!(g.room("c1").is_none());
        // The old ID showing up again, older: not a chat again.
        assert_eq!(g.conversation_in(&conversation("c1", 1_500, ("p2", "+15551234"))), None);
        assert!(g.room("c1").is_none());
        let n: i64 = g.0.inbox.db().query_row("SELECT COUNT(*) FROM room WHERE network=?", [NET], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        // Someone else is a chat of their own.
        g.conversation_in(&conversation("c3", 3_000, ("p4", "+15559999")));
        assert_ne!(g.room("c3"), Some(room));
    }

    #[test]
    fn messages_their_files_reactions_replies_and_deletions() {
        use msg::tests::*;
        let g = gm("recv");
        g.conversation_in(&conversation("c1", 1_000, ("p2", "+15551234")));
        let room = g.room("c1").unwrap();
        g.message_in(&message("m0", "c1", 100, "p2", &[text_part("first")]), false);
        assert_eq!(content_of(&g, &room, "m0")["body"], "first");
        // A photo still downloading on the phone, then ready: filled in, reply kept.
        let pending = with_reply(message("m1", "c1", 105, "p2", &[media_part("a1", "", "image/jpeg")]), "m0");
        g.message_in(&pending, true);
        let c = content_of(&g, &room, "m1");
        assert!(c.get(PENDING_MEDIA).is_some());
        assert!(c["m.relates_to"]["m.in_reply_to"]["event_id"].is_string());
        let ready = with_reply(message("m1", "c1", 100, "p2", &[media_part("a1", "media-1", "image/jpeg"), text_part("look")]), "m0");
        g.message_in(&ready, true);
        let c = content_of(&g, &room, "m1");
        assert_eq!((c["msgtype"].as_str(), c["info"]["w"].as_i64()), (Some("m.image"), Some(640)));
        assert!(c.get(PENDING_MEDIA).is_none() && c["m.relates_to"].is_object());
        let (_, source) = g.0.inbox.media_source(c["url"].as_str().unwrap()).unwrap();
        assert_eq!((source["type"].as_str(), source["id"].as_str()), (Some("gm"), Some("media-1")));
        // Reactions: the whole set each time; ours (me1) as the user's.
        let ev = g.0.inbox.event_of(&room, "m0").unwrap();
        let reacted = |g: &Gm| -> Vec<(String, String)> {
            let db = g.0.inbox.db();
            let mut st = db.prepare("SELECT sender, key FROM reaction WHERE target=? ORDER BY sender").unwrap();
            st.query_map([&ev], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
        };
        g.message_in(&with_reaction(message("m0", "c1", 100, "p2", &[text_part("first")]), 1, "", &["p2", "me1"]), true);
        assert_eq!(reacted(&g).len(), 2);
        assert!(reacted(&g).iter().any(|(s, k)| s == crate::inbox::ME && k == "👍"));
        g.message_in(&with_reaction(message("m0", "c1", 100, "p2", &[text_part("first")]), 12, "", &["p2"]), true);
        assert_eq!(reacted(&g), vec![(Inbox::user_id(NET, "p2"), "❤️".to_string())]);
        // Deleted on the phone.
        g.message_in(&message("m0", "c1", 300, "", &[]), true);
        let redacted: bool = g.0.inbox.db().query_row("SELECT redacted FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap();
        assert!(redacted);
    }

    #[test]
    fn simultaneous_sends_stay_with_their_own_conversations() {
        let mut state = State::default();
        let a = state.remember_send(16, "conversation-a", "event-a");
        let b = state.remember_send(16, "conversation-b", "event-b");
        assert_ne!(a, b);
        assert!(state.take_send(&a, "conversation-b").is_none());
        assert_eq!(state.take_send(&b, "conversation-b").as_deref(), Some("event-b"));
        assert_eq!(state.take_send(&a, "conversation-a").as_deref(), Some("event-a"));
    }

    /// A send without an answer may still go out once the phone is back: its late echo is this
    /// message, not a second one. Sent again, only the new try is waited for.
    #[tokio::test]
    async fn a_send_without_an_answer_still_knows_its_late_echo() {
        use msg::tests::*;
        let g = gm("late-echo");
        g.conversation_in(&conversation("c1", 1_000, ("p2", "+15551234")));
        let room = g.room("c1").unwrap();
        let ev = g.0.inbox.add_pending(NET, &room, json!({ "msgtype": "m.text", "body": "hi" }));
        // Not paired here: the request fails without the phone having refused anything.
        let e = g.send_parts(&ev, "c1", vec![text_part("hi")], None).await.expect_err("nothing answers");
        g.0.inbox.sent(&ev, None, Some(&e.to_string()));
        let tmp = g.lock().sending.keys().next().cloned().expect("the send is still waited for");
        let mut echo = message("m5", "c1", 5, "me1", &[text_part("hi")]);
        pb::bytes(&mut echo, 12, tmp.as_bytes());
        g.message_in(&echo, true);
        let (n, status): (i64, String) = g.0.inbox.db().query_row("SELECT COUNT(*), MAX(status) FROM event WHERE room_id=?", [&room], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((n, status.as_str()), (1, "sent"), "one message, no longer failed");

        let mut state = State::default();
        let first = state.remember_send(16, "c1", "event-a");
        let again = state.remember_send(17, "c1", "event-a");
        assert!(state.take_send(&first, "c1").is_none());
        assert_eq!(state.take_send(&again, "c1").as_deref(), Some("event-a"));
    }

    #[test]
    fn a_phone_delivery_refusal_is_not_confused_with_a_local_timeout() {
        use msg::tests::*;
        let g = gm("failed-status");
        g.conversation_in(&conversation("c1", 1_000, ("p2", "+15551234")));
        let room = g.room("c1").unwrap();
        let ev = g.0.inbox.add_pending(NET, &room, json!({ "msgtype":"m.text", "body":"fixture" }));
        let tmp = g.lock().remember_send(1, "c1", &ev);
        let status = || g.0.inbox.db().query_row("SELECT status FROM event WHERE event_id=?", [&ev], |r| r.get::<_, String>(0)).unwrap();
        let mut accepted = message("m5", "c1", 5, "me1", &[text_part("fixture")]);
        pb::bytes(&mut accepted, 12, tmp.as_bytes());
        g.message_in(&accepted, true);
        g.0.inbox.sent(&ev, None, Some("late local timeout"));
        assert_eq!(status(), "sent");
        g.message_in(&message("m5", "c1", 8, "me1", &[text_part("fixture")]), true);
        assert_eq!(status(), "failed");
        g.message_in(&message("m5", "c1", 2, "me1", &[text_part("fixture")]), true);
        assert_eq!(status(), "delivered");
        g.message_in(&message("m5", "c1", 8, "me1", &[text_part("fixture")]), true);
        assert_eq!(status(), "delivered");
    }

    #[test]
    fn our_sends_are_confirmed_then_delivered_and_read() {
        use msg::tests::*;
        let g = gm("status");
        g.conversation_in(&conversation("c1", 1_000, ("p2", "+15551234")));
        let room = g.room("c1").unwrap();
        let ev = g.0.inbox.add_pending(NET, &room, json!({ "msgtype": "m.text", "body": "hi" }));
        let tmp = g.lock().remember_send(1, "c1", &ev);
        let mut echo = message("m5", "c1", 5, "me1", &[text_part("hi")]);
        pb::bytes(&mut echo, 12, tmp.as_bytes());
        g.message_in(&echo, true);
        let status = |g: &Gm| -> String { g.0.inbox.db().query_row("SELECT status FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap() };
        assert_eq!(status(&g), "sent");
        assert_eq!(g.0.inbox.event_of(&room, "m5").as_deref(), Some(ev.as_str()));
        g.message_in(&message("m5", "c1", 2, "me1", &[text_part("hi")]), true);
        assert_eq!(status(&g), "delivered");
        g.message_in(&message("m5", "c1", 11, "me1", &[text_part("hi")]), true);
        assert_eq!(status(&g), "read");
        // Only one message for the send and its echo.
        let n: i64 = g.0.inbox.db().query_row("SELECT COUNT(*) FROM event WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn typing_is_found_by_number_and_requests_are_built() {
        let mut c = Conv { mine: "me1".into(), sim: b"sim".to_vec(), ..Default::default() };
        c.people.push(("p2".into(), "+1 555 1234".into()));
        assert_eq!(c.participant_of("+15551234"), Some("p2"));
        assert_eq!(c.other_phone(), Some("+1 555 1234"));
        c.group = true;
        assert_eq!(c.other_phone(), None);
        let mut info = vec![];
        pb::bytes(&mut info, 2, b"x");
        let req = Msg::parse(&send_request("c1", "tmp_1", &c, &[info], Some("m0"))).0.iter().map(|(f, _)| *f).collect::<Vec<_>>();
        assert_eq!(req, vec![2, 3, 4, 5, 8]);
        let r = list_messages_request("c1", 25, Some(&("m9".into(), 42)));
        let m = Msg::parse(&r);
        assert_eq!((m.str(2), m.num(3), m.msg(5).str(1), m.msg(5).num(2)), ("c1".to_string(), 25, "m9".to_string(), 42));
    }
}
