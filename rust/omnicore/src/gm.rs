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

mod gaia;
mod pblite;

use std::collections::{BTreeMap, HashMap};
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
const GET_UPDATES: u64 = 16;
const ACK_BROWSER_PRESENCE: u64 = 17;
// Routes of what comes from the relay.
const ROUTE_DATA: i64 = 19;
const ROUTE_PAIR: i64 = 14;
// Message types of requests.
const BUGLE_MESSAGE: i64 = 2;
const BUGLE_ANNOTATION: i64 = 16;
/// Conversation types: only RCS chats come here.
const TYPE_RCS: u64 = 2;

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

#[derive(Default)]
struct State {
    auth: Option<Auth>,
    session_id: String,
    error: String,
    live: bool,
    /// Our sends waiting for their echo: tmp ID → event ID.
    sending: HashMap<String, String>,
    /// Conversations: ID → (is group, our participant ID for sending, its SIM payload).
    convs: HashMap<String, (bool, String, Vec<u8>)>,
    /// Messages of the long poll still to take as old (the relay replays what this computer
    /// hadn't acknowledged when it connects, and says how many first): no notification.
    replayed: u32,
    listed: bool,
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
            Err(_) => {
                self.cancel_google_pair(&hs).await;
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
        self.lock().live = false;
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
            ROUTE_DATA => self.data_in(&data, old),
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
            return Err(err(format!("Google Messages answered {status}: {}", String::from_utf8_lossy(&body).chars().take(200).collect::<String>())));
        }
        let Some(rx) = rx else { return Ok(None) };
        match tokio::time::timeout(wait.unwrap_or_default(), rx).await {
            Ok(Ok(b)) => Ok(Some(b)),
            _ => {
                self.0.waiters.lock().unwrap().remove(&request_id);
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
        pb::num(&mut req, 4, 1); // INBOX
        let b = self.request(LIST_CONVERSATIONS, Some(req), if first { BUGLE_ANNOTATION } else { BUGLE_MESSAGE }, None, true, true).await?.unwrap_or_default();
        let resp = Msg::parse(&b);
        let ids: Vec<String> = resp.all(2).into_iter().filter_map(|c| self.conversation_in(c)).collect();
        for id in ids.into_iter().take(30) {
            if let Err(e) = self.list_messages(&id).await {
                log::info!("google messages history: {e}");
            }
        }
        Ok(())
    }

    /// A chat's latest messages.
    pub async fn list_messages(&self, conv: &str) -> R<()> {
        let mut req = vec![];
        pb::bytes(&mut req, 2, conv.as_bytes());
        pb::num(&mut req, 3, 25);
        let b = self.request(LIST_MESSAGES, Some(req), BUGLE_MESSAGE, None, true, true).await?.unwrap_or_default();
        let list = Msg::parse(&b);
        for m in list.all(2) {
            self.message_in(m, false);
        }
        Ok(())
    }

    /// Sends a text (its event shown pending here; the phone's echo confirms it).
    pub async fn send_text(&self, event: &str, conv: &str, text: &str, reply_to: Option<String>) -> R<()> {
        let tmp = format!("tmp_{}", now_ms() % 1_000_000_000_000);
        let (participant, sim) = self.lock().convs.get(conv).map(|c| (c.1.clone(), c.2.clone())).unwrap_or_default();
        self.lock().sending.insert(tmp.clone(), event.to_string());
        let mut content = vec![];
        pb::bytes(&mut content, 1, text.as_bytes());
        let mut info = vec![];
        pb::bytes(&mut info, 2, &content);
        let mut payload = vec![];
        pb::bytes(&mut payload, 1, tmp.as_bytes());
        pb::bytes(&mut payload, 7, conv.as_bytes());
        if !participant.is_empty() {
            pb::bytes(&mut payload, 9, participant.as_bytes());
        }
        pb::bytes(&mut payload, 10, &info);
        pb::bytes(&mut payload, 12, tmp.as_bytes());
        let mut req = vec![];
        pb::bytes(&mut req, 2, conv.as_bytes());
        pb::bytes(&mut req, 3, &payload);
        // The SIM the chat goes through (a phone with two SIMs sends with the chat's own).
        if !sim.is_empty() {
            pb::bytes(&mut req, 4, &sim);
        }
        pb::bytes(&mut req, 5, tmp.as_bytes());
        if let Some(r) = reply_to.filter(|r| !r.is_empty()) {
            let mut rp = vec![];
            pb::bytes(&mut rp, 1, r.as_bytes());
            pb::bytes(&mut req, 8, &rp);
        }
        let b = self.request(SEND_MESSAGE, Some(req), BUGLE_MESSAGE, None, true, true).await;
        let status = b.as_ref().ok().and_then(|b| b.as_ref()).map(|b| Msg::parse(b).num(3)).unwrap_or(0);
        match b {
            Ok(_) if status == 1 => Ok(()),
            Ok(_) => {
                self.lock().sending.remove(&tmp);
                Err(err("The phone couldn't send it."))
            }
            Err(e) => {
                self.lock().sending.remove(&tmp);
                Err(e)
            }
        }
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
        // Newer phones leave the chat's ID out of item 1 and give it in item 31.
        let id = Some(c.str(1)).filter(|i| !i.is_empty()).unwrap_or_else(|| c.msg(31).str(1));
        if id.is_empty() {
            return None;
        }
        let group = c.num(10) != 0;
        let name = c.str(2);
        let (room, _) = self.0.inbox.room_for(NET, LOGIN, &id, !group, &name);
        if !name.is_empty() {
            self.0.inbox.set_room_field(&room, "name", &name);
        }
        let mut mine = c.str(11);
        let mut sim = Vec::new();
        for p in c.all(20) {
            let p = Msg::parse(p);
            let pid = p.msg(1).str(3);
            if p.num(6) != 0 {
                // Ours: the participant that sends, and its SIM.
                if mine.is_empty() || mine == pid {
                    mine = pid;
                    sim = p.bytes(7).to_vec();
                }
                continue;
            }
            let shown = Some(p.str(3)).filter(|n| !n.is_empty()).or_else(|| Some(p.str(2)).filter(|n| !n.is_empty())).unwrap_or_else(|| p.msg(1).str(2));
            if !pid.is_empty() {
                self.0.inbox.set_member(&room, &Inbox::user_id(NET, &pid), &shown, "");
            }
        }
        self.lock().convs.insert(id.clone(), (group, mine, sim));
        let last_us = c.num(5) as i64;
        if last_us > 0 {
            self.0.inbox.server_bump(&room, last_us / 1000, false, false);
        }
        Some(id)
    }

    /// A message: shown in its chat (a send of ours confirmed by its echo).
    fn message_in(&self, b: &[u8], live: bool) {
        let m = Msg::parse(b);
        // Newer phones leave items 1 and 7 out: the IDs are then in items 24 and 23.
        let id = Some(m.str(1)).filter(|i| !i.is_empty()).unwrap_or_else(|| m.msg(24).str(1));
        let conv = Some(m.str(7)).filter(|i| !i.is_empty()).unwrap_or_else(|| m.msg(23).str(1));
        let Some(room) = self.room(&conv) else { return };
        let status = m.msg(4).num(2);
        // Tombstones (joined, renamed, protocol changes…): not shown.
        if status >= 200 {
            return;
        }
        let mine = status < 100;
        let text: Vec<String> = m.all(10).into_iter().map(|i| Msg::parse(i).msg(2).str(1)).filter(|t| !t.is_empty()).collect();
        let has_media = m.all(10).into_iter().any(|i| !Msg::parse(i).msg(3).0.is_empty());
        let body = if text.is_empty() && has_media { "Photo or file: open Google Messages to see it".to_string() } else { text.join("\n") };
        if body.is_empty() {
            return;
        }
        let tmp = m.str(12);
        if mine && let Some(ev) = self.lock().sending.remove(&tmp) {
            self.0.inbox.sent(&ev, Some(&id), None);
            return;
        }
        let ts = (m.num(5) as i64 / 1000).max(1);
        let sender = if mine { String::new() } else { m.str(9) };
        self.0.inbox.add_message(NET, NewMessage {
            room: &room,
            remote_id: &id,
            remote_sender: &sender,
            mine,
            ts,
            content: json!({ "msgtype": "m.text", "body": body }),
            status: "sent",
            live: live && !mine,
        });
    }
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
}
