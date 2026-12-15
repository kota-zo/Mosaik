//! Messenger's end-to-end encrypted chats, the client half Mosaik writes itself.
//!
//! Meta runs them on WhatsApp's multi-device stack: a Noise XX handshake behind the `WA 06 03`
//! header on `wss://web-chat-e2ee.facebook.com/ws/chat`, binary nodes, Signal sessions, and
//! Messenger's own message protobufs (`e2ee_proto.rs`). What differs from WhatsApp, as a fresh
//! messenger.com client does it (lab captures):
//!
//! 1. the device is not paired by QR: the page (`GET https://www.messenger.com/` with the
//!    session cookies) carries a "CAT" (`cryptoAuthToken.encrypted_serialized_cat`), the device
//!    registers its Signal keys with `POST reg-e2ee.facebook.com/v2/fb_register_v2` (fbid + CAT)
//!    and gets a `wa_device_id`, then `POST /messenger/armadillo/link_device/` ties it to the
//!    account;
//! 2. the ClientPayload logs in with username = fbid, device = wa_device_id, product MESSENGER,
//!    fbCat, fbUserAgent, fbAppId, fbDeviceId (our UUID);
//! 3. users are `<fbid>@msgr`, device lists come from `fbid:devices`, plaintexts are
//!    `MessageTransport` (`<enc v="3">`, no padding at the Signal layer).
//!
//! `E2ee` is a standalone client the Messenger network (`messenger.rs`)
//! drives (register once, then `run` per connection, `send_*`, `mark_read`, `logout`).
//! The stanza building ported from whatsmeow is in `e2ee_send.rs` (MPL-2.0).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_websockets::Message as WsMessage;
use wacore::libsignal::protocol::{
    CiphertextMessage, PreKeySignalMessage, PreKeyStore, ProtocolAddress, SenderKeyDistributionMessage,
    SenderKeyName, SignalMessage, UsePQRatchet, group_decrypt, message_decrypt,
    process_sender_key_distribution_message,
};
use wacore::noise::{NoiseCertPolicy, NoiseCipher, XxHandshakeState};
use whatsapp_rust::wacore_binary::consts::WA_CONN_HEADER;
use whatsapp_rust::wacore_binary::{Jid, Node, NodeContent, NodeRef, NodeValue, OwnedNodeRef, Server, util::unpack};

use super::e2ee_proto::{self as proto, Consumer, Quoted};
pub use super::e2ee_send::GroupInfo;
use super::e2ee_store::{Db, Device, SignalStore};
use super::pb::W;

pub type Result<T> = anyhow::Result<T>;

/// messenger.com's Facebook app ID (x-dgw-appid, fb_register_v2 `app_id`, ClientPayload fbAppId).
pub const APP_ID: u64 = crate::client_id::MESSENGER_APP_ID_NUM;
const CHAT_HOST: &str = "web-chat-e2ee.facebook.com";
const REGISTER_URL: &str = "https://reg-e2ee.facebook.com/v2/fb_register_v2";
const LINK_URL: &str = "https://www.messenger.com/messenger/armadillo/link_device/";
pub(super) const SERVER_JID: &str = "s.whatsapp.net";
const IQ_TIMEOUT: Duration = Duration::from_secs(30);
const KEEPALIVE: Duration = Duration::from_secs(25);
/// Pre-keys kept on the server (whatsmeow prekeys.go: WantedPreKeyCount / MinPreKeyCount).
const WANTED_PREKEYS: u32 = 50;
const MIN_PREKEYS: u32 = 5;

// ---- Public types ----

/// A chat: `<fbid>@msgr` for a one-to-one chat, `<id>@g.us` for a group.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChatId {
    pub jid: String,
    pub is_group: bool,
}

impl ChatId {
    /// The other person's fbid (one-to-one) or the group ID.
    pub fn id(&self) -> &str {
        self.jid.split('@').next().unwrap_or_default()
    }
}

#[derive(Debug, Clone)]
pub struct IncomingMessage {
    pub id: String,
    pub chat: ChatId,
    pub sender_fbid: String,
    pub sender_device: u16,
    pub from_me: bool,
    /// Server time, milliseconds.
    pub timestamp_ms: i64,
    pub content: Consumer,
    pub quoted: Option<Quoted>,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// Logged in on the encrypted socket.
    Connected { wa_device_id: u16 },
    Message(IncomingMessage),
    /// A message this device could not decrypt (a retry receipt was sent).
    Undecryptable { id: String, chat: ChatId, sender_fbid: String, error: String },
    /// Delivery / read receipts from others (`kind`: "" = delivered, "read", "played"…).
    Receipt { chat: ChatId, sender_fbid: String, ids: Vec<String>, kind: String, timestamp_ms: i64 },
    /// Someone is typing (or recording a voice message, `audio`) in a chat, or stopped.
    Typing { chat: ChatId, sender_fbid: String, typing: bool, audio: bool },
    /// The server ended the session for good (device removed, CAT refused…).
    LoggedOut { reason: String },
}

/// A `<chatstate>` node (whatsmeow `handleChatState`): the chat, who, and whether they are
/// typing (`composing`, `media="audio"` when recording) or stopped (`paused`). In a group the
/// chat is `from` and the person `participant`.
pub(super) fn chat_state(n: &NodeRef<'_>) -> Option<(ChatId, String, bool, bool)> {
    let from = jid_attr(n, "from")?;
    let is_group = from.server == Server::Group;
    let sender = if is_group { jid_attr(n, "participant")? } else { from.clone() };
    let [state] = children(n) else { return None };
    let typing = match state.tag() {
        "composing" => true,
        "paused" => false,
        _ => return None,
    };
    let audio = attr(state, "media").as_deref() == Some("audio");
    Some((ChatId { jid: from.to_non_ad().to_string(), is_group }, sender.user.to_string(), typing, audio))
}

/// The `<chatstate>` node that says we type (or record, `audio`) in a chat, or stopped
/// (whatsmeow `SendChatPresence`, MPL-2.0: the same node).
pub(super) fn chat_state_node(chat: &ChatId, typing: bool, audio: bool) -> Node {
    let state = if typing {
        node("composing", if audio { vec![("media", "audio".into())] } else { vec![] }, None)
    } else {
        node("paused", vec![], None)
    };
    node("chatstate", vec![("to", chat.jid.clone())], kids(vec![state]))
}

/// What `fetch_page` reads from messenger.com.
#[derive(Clone)]
pub struct PageInfo {
    pub fbid: String,
    pub fb_dtsg: String,
    /// `cryptoAuthToken.encrypted_serialized_cat`, as found (base64url text).
    pub cat: String,
    /// Unix seconds, 0 when the page did not say.
    pub cat_expires: i64,
    /// "302.0.<__spin_r>", as messenger.com sends in `debug_info`.
    pub app_version: String,
}

impl std::fmt::Debug for PageInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageInfo")
            .field("fbid_len", &self.fbid.len())
            .field("dtsg_len", &self.fb_dtsg.len())
            .field("cat_len", &self.cat.len())
            .field("cat_expires", &self.cat_expires)
            .field("app_version", &self.app_version)
            .finish()
    }
}

// ---- Page and registration (plain HTTP) ----

fn cookie_value<'a>(cookies: &'a str, name: &str) -> Option<&'a str> {
    cookies.split(';').map(str::trim).find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
}

/// The text after `start` up to `end` (exclusive), searched from the first `start`.
fn between<'a>(s: &'a str, start: &str, end: char) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let j = s[i..].find(end)? + i;
    Some(&s[i..j])
}

fn digits_after(s: &str, start: &str) -> Option<String> {
    let i = s.find(start)? + start.len();
    let d: String = s[i..].chars().skip_while(|c| *c == '"' || *c == ' ').take_while(|c| c.is_ascii_digit()).collect();
    (!d.is_empty()).then_some(d)
}

/// Reads fbid, fb_dtsg and the CAT out of the messenger.com page.
pub fn parse_page(html: &str, cookies: &str) -> Result<PageInfo> {
    let fbid = cookie_value(cookies, "c_user")
        .map(str::to_string)
        .or_else(|| between(html, "\"USER_ID\":\"", '"').map(str::to_string))
        .filter(|f| !f.is_empty() && f != "0" && f.chars().all(|c| c.is_ascii_digit()))
        .ok_or_else(|| anyhow!("not logged in to Messenger (no user ID in the page)"))?;
    let fb_dtsg = between(html, "\"DTSGInitialData\",[],{\"token\":\"", '"')
        .ok_or_else(|| anyhow!("no fb_dtsg in the Messenger page"))?
        .to_string();
    let cat = between(html, "\"encrypted_serialized_cat\":\"", '"')
        .ok_or_else(|| anyhow!("no encrypted-chat token (CAT) in the Messenger page"))?
        .to_string();
    let cat_expires = html
        .find("\"cryptoAuthToken\"")
        .and_then(|i| digits_after(crate::client_id::head(&html[i..], 4000), "\"expiration_time_in_seconds\":"))
        .and_then(|d| d.parse().ok())
        .unwrap_or(0);
    let spin = digits_after(html, "\"__spin_r\":").unwrap_or_else(|| "0".into());
    Ok(PageInfo { fbid, fb_dtsg, cat, cat_expires, app_version: format!("302.0.{spin}") })
}

/// `jazoest` as Facebook's forms compute it: "2" + the sum of the char codes of fb_dtsg.
pub fn jazoest(fb_dtsg: &str) -> String {
    format!("2{}", fb_dtsg.chars().map(|c| c as u32).sum::<u32>())
}

fn b64(b: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// The fb_register_v2 form, field for field as messenger.com sends it.
pub fn register_form(dev: &Device, page: &PageInfo) -> Vec<(&'static str, String)> {
    let identity = dev.identity();
    let spk = dev.signed_prekey();
    vec![
        ("fbid", page.fbid.clone()),
        ("fb_cat", page.cat.clone()),
        ("app_id", APP_ID.to_string()),
        ("device_id", dev.uuid.clone()),
        ("e_regid", b64(&dev.registration_id.to_be_bytes())),
        ("e_keytype", b64(&[5])),
        ("e_ident", b64(identity.public_key().public_key_bytes())),
        ("e_skey_id", b64(&dev.signed_prekey_id.to_be_bytes()[1..])),
        ("e_skey_val", b64(spk.public_key.public_key_bytes())),
        ("e_skey_sig", b64(&dev.signed_prekey_signature)),
        ("debug_info", format!("appVersion:{}", page.app_version)),
    ]
}

/// The Messenger ClientPayload (whatsapp.proto ClientPayload field numbers).
pub fn client_payload(dev: &Device, cat: &str, user_agent: &str, app_version: &str) -> Result<Vec<u8>> {
    let fbid: u64 = dev.fbid.parse().context("fbid")?;
    let device = dev.wa_device_id.ok_or_else(|| anyhow!("device not registered"))?;
    let mut v = app_version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let (a, b, c) = (v.next().unwrap_or(302), v.next().unwrap_or(0), v.next().unwrap_or(0));
    // The phone's language, as the browser's ("fr_CH" → "fr", "CH").
    let locale = crate::client_id::meta_locale();
    let (lang, country) = locale.split_once('_').unwrap_or(("en", "US"));
    let mut w = W::new();
    w.uint(1, fbid); // username
    w.boolean(3, false); // passive
    w.msg(5, |u| {
        u.uint(1, 32); // platform BLUE_WEB
        u.msg(2, |ver| {
            ver.uint(1, a as u64);
            ver.uint(2, b as u64);
            ver.uint(3, c as u64);
        });
        u.string(3, "000"); // mcc
        u.string(4, "000"); // mnc
        u.string(5, "0.1"); // osVersion
        u.string(6, ""); // manufacturer
        u.string(7, "Desktop"); // device
        u.string(8, "0.1"); // osBuildNumber
        u.uint(10, 0); // releaseChannel RELEASE
        u.string(11, lang);
        u.string(12, country);
    });
    w.uint(12, 1); // connectType WIFI_UNKNOWN
    w.uint(13, 1); // connectReason USER_ACTIVATED
    w.uint(18, device as u64);
    w.uint(20, 1); // product MESSENGER
    w.bytes(21, cat.as_bytes()); // fbCat
    w.bytes(22, user_agent.as_bytes()); // fbUserAgent
    w.uint(31, APP_ID); // fbAppId
    w.bytes(32, dev.uuid.as_bytes()); // fbDeviceId
    w.boolean(33, true); // pull
    Ok(w.finish())
}

// ---- The client ----

struct Inner {
    db: Arc<Db>,
    dev: StdMutex<Device>,
    signal: Mutex<SignalStore>,
    http: wreq::Client,
    out: StdMutex<Option<mpsc::UnboundedSender<Vec<u8>>>>,
    pending: StdMutex<HashMap<String, oneshot::Sender<OwnedNodeRef>>>,
    events: StdMutex<Option<mpsc::UnboundedSender<Event>>>,
    counter: AtomicU64,
    prefix: String,
    /// Serializes sends (session use and device fetches).
    pub(super) send_lock: Mutex<()>,
    /// Cached page facts (CAT, app version) from the last fetch.
    page: StdMutex<Option<PageInfo>>,
    logged_in: AtomicBool,
    /// Messages sent from here, for retry receipts (`e2ee_send::Recent`).
    recent: super::e2ee_send::RecentMessages,
    /// One `run` at a time: a new one waits for the old to have cleaned up.
    run_lock: Mutex<()>,
    /// Bumped by `restart`: the running `run` ends.
    epoch: AtomicU64,
    wake: tokio::sync::Notify,
}

/// Messenger's encrypted-chat client for one Facebook account.
#[derive(Clone)]
pub struct E2ee {
    inner: Arc<Inner>,
}

/// MOSAIK_MSGR_TRACE=1 logs the shape (tags and attribute names) of every stanza.
fn trace() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var("MOSAIK_MSGR_TRACE").is_ok())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub(super) fn node(tag: &'static str, attrs: Vec<(&'static str, String)>, content: Option<NodeContent>) -> Node {
    let mut b = whatsapp_rust::wacore_binary::builder::NodeBuilder::new(tag);
    for (k, v) in attrs {
        b = b.attr(k, NodeValue::from(v));
    }
    b.apply_content(content).build()
}

pub(super) fn kids(v: Vec<Node>) -> Option<NodeContent> {
    Some(NodeContent::Nodes(v))
}

pub(super) fn bytes(v: impl Into<Vec<u8>>) -> Option<NodeContent> {
    Some(NodeContent::Bytes(v.into()))
}

pub(super) fn attr(n: &NodeRef<'_>, k: &str) -> Option<String> {
    n.attrs().optional_string(k).map(|c| c.into_owned())
}

pub(super) fn jid_attr(n: &NodeRef<'_>, k: &str) -> Option<Jid> {
    n.attrs().optional_jid(k)
}

pub(super) fn child<'b, 'a>(n: &'b NodeRef<'a>, tag: &str) -> Option<&'b NodeRef<'a>> {
    n.get_optional_child(tag)
}

pub(super) fn children<'b, 'a>(n: &'b NodeRef<'a>) -> &'b [NodeRef<'a>] {
    n.children().unwrap_or(&[])
}

/// The Signal address of a device JID (whatsmeow `SignalAddress`: user, device; no agent for
/// Messenger users).
pub(super) fn signal_addr(j: &Jid) -> ProtocolAddress {
    let user = if j.agent != 0 { format!("{}_{}", j.user, j.agent) } else { j.user.to_string() };
    ProtocolAddress::new(&user, (j.device as u32).into())
}

fn signal_addr_string(j: &Jid) -> String {
    let a = signal_addr(j);
    format!("{}:{}", a.name(), u32::from(a.device_id()))
}

pub(super) fn msgr_jid(fbid: &str, device: u16) -> Jid {
    let j = Jid::new(fbid, Server::Messenger);
    if device == 0 { j } else { j.with_device(device) }
}

impl E2ee {
    /// Opens (or creates) the encrypted-chat state of `fbid` under `dir`. A new device is
    /// generated, not yet registered, when none is stored.
    pub fn open(dir: &Path, fbid: &str) -> Result<Self> {
        Self::open_as(dir, fbid, crate::client_id::Browser::current(crate::client_id::Platform::Linux))
    }

    /// [`Self::open`], its requests made as the account's browser (the one its page, its
    /// Lightspeed socket and its ClientPayload name: one browser for the whole account).
    pub fn open_as(dir: &Path, fbid: &str, browser: crate::client_id::Browser) -> Result<Self> {
        let db = Db::open(dir, fbid)?;
        let dev = match db.device() {
            Some(d) if d.fbid == fbid => d,
            _ => {
                let d = Device::generate(fbid);
                db.save_device(&d);
                d
            }
        };
        let signal = SignalStore::new(db.clone(), &dev);
        // Each request names the account's browser (its User-Agent and client hints).
        let http = crate::chrome_net::client(browser).timeout(Duration::from_secs(40)).build()?;
        let mut r = [0u8; 4];
        let _ = getrandom::getrandom(&mut r);
        Ok(E2ee {
            inner: Arc::new(Inner {
                db,
                dev: StdMutex::new(dev),
                signal: Mutex::new(signal),
                http,
                out: StdMutex::new(None),
                pending: StdMutex::new(HashMap::new()),
                events: StdMutex::new(None),
                counter: AtomicU64::new(1),
                prefix: format!("{}.{}", u32::from_be_bytes(r) % 100_000, now_ms() % 100_000),
                send_lock: Mutex::new(()),
                page: StdMutex::new(None),
                logged_in: AtomicBool::new(false),
                recent: StdMutex::new(std::collections::VecDeque::new()),
                run_lock: Mutex::new(()),
                epoch: AtomicU64::new(0),
                wake: tokio::sync::Notify::new(),
            }),
        })
    }

    pub fn fbid(&self) -> String {
        self.inner.dev.lock().unwrap().fbid.clone()
    }

    /// The device number Meta gave this client, once registered.
    pub fn wa_device_id(&self) -> Option<u16> {
        self.inner.dev.lock().unwrap().wa_device_id
    }

    pub fn is_registered(&self) -> bool {
        let d = self.inner.dev.lock().unwrap();
        d.wa_device_id.is_some() && d.linked
    }

    pub fn is_connected(&self) -> bool {
        self.inner.logged_in.load(Ordering::Relaxed)
    }

    pub(super) fn device(&self) -> Device {
        self.inner.dev.lock().unwrap().clone()
    }

    pub(super) fn signal(&self) -> &Mutex<SignalStore> {
        &self.inner.signal
    }

    // ---- The encrypted backup's device (`backup`, `labyrinth`), kept with the keys ----

    /// The identity key pair (private, public) of this registered device: the backup's
    /// "Armadillo" key.
    pub fn identity_keys(&self) -> Option<(zeroize::Zeroizing<[u8; 32]>, [u8; 32])> {
        let pair = self.device().identity();
        let private: [u8; 32] = *pair.private_key().serialize();
        let public: [u8; 32] = *pair.public_key().public_key_bytes();
        Some((zeroize::Zeroizing::new(private), public))
    }

    /// This device's membership in the account's backup: `(device, device_info)`, the info kept
    /// while the server hasn't confirmed the enrollment (the device's ID is empty then).
    pub fn history_device(&self) -> Option<(super::labyrinth::HistoryDevice, serde_json::Value)> {
        let v: serde_json::Value = serde_json::from_slice(&self.inner.db.get("history", "device")?).ok()?;
        Some((serde_json::from_value(v["device"].clone()).ok()?, v["info"].clone()))
    }

    pub fn save_history_device(&self, device: Option<(&super::labyrinth::HistoryDevice, &serde_json::Value)>) {
        match device {
            Some((d, info)) => {
                let v = serde_json::json!({ "device": d, "info": info });
                self.inner.db.put("history", "device", &serde_json::to_vec(&v).expect("history json"));
            }
            None => self.inner.db.delete("history", "device"),
        }
    }

    pub(super) fn send_lock(&self) -> &Mutex<()> {
        &self.inner.send_lock
    }

    /// Keeps a sent message for retry receipts (the newest `RECENT_KEPT`).
    pub(super) fn remember(&self, r: super::e2ee_send::Recent) {
        let mut q = self.inner.recent.lock().unwrap();
        q.retain(|o| o.id != r.id);
        q.push_back(r);
        while q.len() > super::e2ee_send::RECENT_KEPT {
            q.pop_front();
        }
    }

    /// A kept message for a retry from `device`, counting the request; None when unknown or
    /// asked `max` times already.
    pub(super) fn recent_for_retry(&self, id: &str, device: &str, max: u32) -> Option<super::e2ee_send::Recent> {
        let mut q = self.inner.recent.lock().unwrap();
        let r = q.iter_mut().find(|r| r.id == id)?;
        let n = r.retries.entry(device.to_string()).or_insert(0);
        *n += 1;
        (*n <= max).then(|| r.clone())
    }

    /// `GET https://www.messenger.com/` as a browser navigation, with the session cookies.
    pub async fn fetch_page(&self, cookies: &str, user_agent: &str) -> Result<PageInfo> {
        let resp = self
            .inner
            .http
            .get("https://www.messenger.com/")
            .header("Cookie", cookies)
            .header("User-Agent", user_agent)
            .headers(crate::client_id::hints_for(user_agent))
            .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
            .header("Accept-Language", crate::client_id::accept_language())
            .header("Sec-Fetch-Dest", "document")
            .header("Sec-Fetch-Mode", "navigate")
            .header("Sec-Fetch-Site", "none")
            .header("Sec-Fetch-User", "?1")
            .header("Upgrade-Insecure-Requests", "1")
            .send()
            .await?;
        let status = resp.status();
        let html = resp.text().await?;
        if !status.is_success() {
            bail!("messenger.com answered {status}");
        }
        let page = parse_page(&html, cookies)?;
        *self.inner.page.lock().unwrap() = Some(page.clone());
        Ok(page)
    }

    /// Registers this device with Meta (fb_register_v2) and links it (link_device). Safe to
    /// call again: an already registered and linked device is left as it is.
    pub async fn register(&self, cookies: &str, user_agent: &str) -> Result<u16> {
        let page = self.fetch_page(cookies, user_agent).await?;
        if page.fbid != self.fbid() {
            bail!("the cookies belong to another Facebook account");
        }
        let dev = self.device();
        if let (Some(id), true) = (dev.wa_device_id, dev.linked) {
            return Ok(id);
        }
        let wa_device_id = match dev.wa_device_id {
            Some(id) => id,
            None => {
                let form = register_form(&dev, &page);
                let resp = self
                    .inner
                    .http
                    .post(REGISTER_URL)
                    .header("User-Agent", user_agent)
                    .headers(crate::client_id::hints_for(user_agent))
                    .header("Referer", "https://www.messenger.com/")
                    .header("Origin", "https://www.messenger.com")
                    .form(&form)
                    .send()
                    .await?;
                let status = resp.status();
                let body = resp.text().await?;
                let v: serde_json::Value = serde_json::from_str(&body)
                    .map_err(|_| anyhow!("fb_register_v2 answered {status} ({} bytes, not JSON)", body.len()))?;
                let id = v["wa_device_id"].as_u64().filter(|_| v["status"].as_u64() == Some(200));
                let Some(id) = id else {
                    bail!(
                        "fb_register_v2 refused the device ({status}, status {}, type {})",
                        v["status"],
                        v["type"].as_str().unwrap_or("?")
                    );
                };
                log::info!("messenger e2ee: device registered (type {}, device {id})", v["type"].as_str().unwrap_or("?"));
                let mut d = self.inner.dev.lock().unwrap();
                d.wa_device_id = Some(id as u16);
                self.inner.db.save_device(&d);
                id as u16
            }
        };
        let form = [("device_id", dev.uuid.clone()), ("fb_dtsg", page.fb_dtsg.clone()), ("jazoest", jazoest(&page.fb_dtsg))];
        let resp = self
            .inner
            .http
            .post(LINK_URL)
            .header("Cookie", cookies)
            .header("User-Agent", user_agent)
            .headers(crate::client_id::hints_for(user_agent))
            .header("Origin", "https://www.messenger.com")
            .header("Referer", "https://www.messenger.com/")
            .form(&form)
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() || body.contains("\"error\"") {
            bail!("link_device answered {status} ({} bytes)", body.len());
        }
        log::info!("messenger e2ee: device linked ({status}, {} bytes)", body.len());
        let mut d = self.inner.dev.lock().unwrap();
        d.linked = true;
        self.inner.db.save_device(&d);
        Ok(wa_device_id)
    }

    fn emit(&self, e: Event) {
        if let Some(tx) = self.inner.events.lock().unwrap().as_ref() {
            let _ = tx.send(e);
        }
    }

    fn next_id(&self) -> String {
        format!("{}-{}", self.inner.prefix, self.inner.counter.fetch_add(1, Ordering::Relaxed))
    }

    pub(super) fn send_node(&self, n: &Node) -> Result<()> {
        if trace() {
            let keys: Vec<String> = n.attrs.keys().map(|k| k.to_string()).collect();
            log::info!("messenger e2ee: -> {} attrs {keys:?}", n.tag);
        }
        let bytes = super::wire::marshal_node(n);
        let out = self.inner.out.lock().unwrap();
        out.as_ref().ok_or_else(|| anyhow!("not connected"))?.send(bytes).map_err(|_| anyhow!("not connected"))
    }

    /// Sends `n` (whose `id` attribute is `id`) and waits for the iq/ack answering it.
    pub(super) async fn send_and_wait(&self, id: &str, n: &Node, timeout: Duration) -> Result<OwnedNodeRef> {
        let (tx, rx) = oneshot::channel();
        self.inner.pending.lock().unwrap().insert(id.to_string(), tx);
        if let Err(e) = self.send_node(n) {
            self.inner.pending.lock().unwrap().remove(id);
            return Err(e);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(resp)) => Ok(resp),
            Ok(Err(_)) => bail!("disconnected while waiting for an answer"),
            Err(_) => {
                self.inner.pending.lock().unwrap().remove(id);
                bail!("no answer from the server")
            }
        }
    }

    /// An `<iq>` to `to` (the server when `None`); errors on `type="error"`.
    pub(super) async fn iq(&self, xmlns: &str, typ: &str, to: Option<String>, content: Option<NodeContent>) -> Result<OwnedNodeRef> {
        let id = self.next_id();
        let n = node(
            "iq",
            vec![("id", id.clone()), ("xmlns", xmlns.into()), ("type", typ.into()), ("to", to.unwrap_or_else(|| SERVER_JID.into()))],
            content,
        );
        let resp = self.send_and_wait(&id, &n, IQ_TIMEOUT).await?;
        if attr(resp.get(), "type").as_deref() == Some("error") {
            let code = resp.get().get_optional_child("error").and_then(|e| attr(e, "code")).unwrap_or_default();
            let text = resp.get().get_optional_child("error").and_then(|e| attr(e, "text")).unwrap_or_default();
            bail!("{xmlns} {typ} failed: {code} {text}");
        }
        Ok(resp)
    }

    /// The media servers of the encrypted chats (`media_conn`), as the official client asks
    /// before downloading an attachment.
    pub async fn media_hosts(&self) -> Result<Vec<String>> {
        Ok(self.media_conn().await?.1)
    }

    /// The upload authorisation and the media servers (`media_conn`).
    pub async fn media_conn(&self) -> Result<(String, Vec<String>)> {
        let resp = self.iq("w:m", "set", None, kids(vec![node("media_conn", vec![], None)])).await?;
        let r = resp.get();
        let mc = children(r).iter().find(|c| &*c.tag == "media_conn").ok_or_else(|| anyhow::anyhow!("no media_conn in the answer"))?;
        let hosts: Vec<String> = children(mc).iter().filter(|c| &*c.tag == "host").filter_map(|c| attr(c, "hostname")).collect();
        if hosts.is_empty() {
            bail!("no media host given");
        }
        Ok((attr(mc, "auth").unwrap_or_default(), hosts))
    }

    async fn cat(&self, cookies: &str, user_agent: &str) -> Result<PageInfo> {
        let cached = self.inner.page.lock().unwrap().clone();
        if let Some(p) = cached {
            if p.cat_expires == 0 || p.cat_expires > now_ms() / 1000 + 600 {
                return Ok(p);
            }
        }
        self.fetch_page(cookies, user_agent).await
    }

    /// Ends the running `run` (its socket may be dead after a network change, or a new
    /// connection takes over); the caller's loop starts the next one.
    pub fn restart(&self) {
        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
        self.inner.wake.notify_waiters();
    }

    /// Connects, logs in and handles the socket until it closes. Events go to `events`.
    /// `cookies` refresh the CAT when the cached one is missing or about to expire.
    pub async fn run(&self, cookies: &str, user_agent: &str, events: mpsc::UnboundedSender<Event>) -> Result<()> {
        if !self.is_registered() {
            bail!("the encrypted-chat device is not registered yet");
        }
        let _one = self.inner.run_lock.lock().await;
        let epoch = self.inner.epoch.load(Ordering::SeqCst);
        *self.inner.events.lock().unwrap() = Some(events);
        let page = self.cat(cookies, user_agent).await?;
        let dev = self.device();
        let payload = client_payload(&dev, &page.cat, user_agent, &page.app_version)?;

        let mut ws = connect_ws(user_agent).await?;
        let (write_cipher, read_cipher, mut decoder) = handshake(&mut ws, &dev, payload).await?;
        let (mut sink, mut stream) = ws.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        *self.inner.out.lock().unwrap() = Some(tx);
        let writer = tokio::spawn(async move {
            let mut counter = 0u32;
            while let Some(plain) = rx.recv().await {
                let Ok(enc) = write_cipher.encrypt_with_counter(counter, &plain) else { break };
                counter = counter.wrapping_add(1);
                let Ok(frame) = wacore::framing::encode_frame(&enc, None) else { break };
                if sink.send(WsMessage::binary(frame)).await.is_err() {
                    break;
                }
            }
            let _ = sink.close().await;
        });
        let me = self.clone();
        let keepalive = tokio::spawn(async move {
            loop {
                tokio::time::sleep(KEEPALIVE).await;
                let ping = node("ping", vec![], None);
                if me.iq("w:p", "get", None, kids(vec![ping])).await.is_err() {
                    // The socket is dead: it ends now (the caller opens a new one) rather than
                    // after 90 s more of silence, during which nothing could come.
                    log::warn!("messenger e2ee: keepalive got no answer, reconnecting");
                    *me.inner.out.lock().unwrap() = None;
                    me.restart();
                    break;
                }
            }
        });

        let mut read_counter = 0u32;
        let result: Result<()> = async {
            loop {
                if self.inner.epoch.load(Ordering::SeqCst) != epoch {
                    bail!("reconnecting");
                }
                while let Some(frame) = decoder.decode_frame() {
                    let mut buf = frame.to_vec();
                    read_cipher.decrypt_in_place_with_counter(read_counter, &mut buf).map_err(|e| anyhow!("frame decrypt: {e}"))?;
                    read_counter = read_counter.wrapping_add(1);
                    let plain = unpack(&buf)?.into_owned();
                    let n = OwnedNodeRef::new(plain)?;
                    if let Some(stop) = self.route(n).await {
                        return stop;
                    }
                }
                let next = tokio::select! {
                    r = tokio::time::timeout(Duration::from_secs(90), stream.next()) => r,
                    _ = self.inner.wake.notified() => continue,
                };
                match next {
                    Ok(Some(Ok(msg))) => {
                        if msg.is_close() {
                            bail!("the server closed the socket");
                        }
                        decoder.feed(&msg.as_payload()[..]);
                    }
                    Ok(Some(Err(e))) => bail!("socket error: {e}"),
                    Ok(None) => bail!("the server closed the socket"),
                    Err(_) => bail!("the socket went silent"),
                }
            }
        }
        .await;
        self.inner.logged_in.store(false, Ordering::Relaxed);
        *self.inner.out.lock().unwrap() = None;
        // The caller's event follower ends with this sender; it was kept here before, so the
        // follower never ended and the encrypted socket was never opened again.
        *self.inner.events.lock().unwrap() = None;
        self.inner.pending.lock().unwrap().clear();
        keepalive.abort();
        writer.abort();
        result
    }

    /// Handles one incoming node; `Some` ends the connection with that result.
    async fn route(&self, n: OwnedNodeRef) -> Option<Result<()>> {
        let tag = n.tag().to_string();
        if trace() {
            let keys: Vec<String> = n.get().attrs_iter().map(|(k, _)| k.to_string()).collect();
            let kids: Vec<String> = children(n.get()).iter().map(|c| c.tag.to_string()).collect();
            log::info!("messenger e2ee: <- {tag} attrs {keys:?} type {:?} children {kids:?}", attr(n.get(), "type"));
        }
        let id = attr(n.get(), "id").unwrap_or_default();
        if matches!(tag.as_str(), "iq" | "ack") && !id.is_empty() {
            let typ = attr(n.get(), "type").unwrap_or_default();
            if tag == "ack" || typ == "result" || typ == "error" {
                if let Some(tx) = self.inner.pending.lock().unwrap().remove(&id) {
                    let _ = tx.send(n);
                    return None;
                }
            }
        }
        match tag.as_str() {
            "success" => {
                self.inner.logged_in.store(true, Ordering::Relaxed);
                let dev = self.wa_device_id().unwrap_or(0);
                log::info!("messenger e2ee: logged in (device {dev})");
                self.emit(Event::Connected { wa_device_id: dev });
                let me = self.clone();
                tokio::spawn(async move {
                    if let Err(e) = me.after_login().await {
                        log::warn!("messenger e2ee: post-login setup failed: {e}");
                    }
                });
            }
            "failure" => {
                let reason = attr(n.get(), "reason").unwrap_or_default();
                let msg = format!("login refused (reason {reason})");
                if matches!(reason.as_str(), "401" | "403" | "406") {
                    self.emit(Event::LoggedOut { reason: msg.clone() });
                }
                return Some(Err(anyhow!(msg)));
            }
            "stream:error" => {
                let code = attr(n.get(), "code").unwrap_or_default();
                let conflict = child(n.get(), "conflict").and_then(|c| attr(c, "type")).unwrap_or_default();
                let tags: Vec<String> = children(n.get()).iter().map(|c| c.tag.to_string()).collect();
                let text = children(n.get()).iter().find_map(|c| attr(c, "text")).unwrap_or_default();
                log::warn!("messenger e2ee: stream error code {code:?}, children {tags:?}, text {text:?}");
                if code == "401" || conflict == "device_removed" {
                    self.emit(Event::LoggedOut { reason: format!("stream error {code} {conflict}") });
                }
                return Some(Err(anyhow!("stream error {code} {conflict}")));
            }
            "iq" => {
                let n = n.get();
                if attr(n, "type").as_deref() == Some("get") && attr(n, "xmlns").as_deref() == Some("urn:xmpp:ping") {
                    let pong = node("iq", vec![("id", id), ("type", "result".into()), ("to", SERVER_JID.into())], None);
                    let _ = self.send_node(&pong);
                }
            }
            "message" => self.handle_message(n.get()).await,
            "receipt" => {
                self.handle_receipt(n.get());
                if attr(n.get(), "type").as_deref() == Some("retry") {
                    // Answered off the read loop: it may need pre-keys (an iq this loop routes).
                    let me = self.clone();
                    tokio::spawn(async move {
                        if let Err(e) = super::e2ee_send::answer_retry(&me, n.get()).await {
                            log::warn!("messenger e2ee: retry not answered: {e}");
                        }
                    });
                }
            }
            "notification" => {
                let typ = attr(n.get(), "type").unwrap_or_default();
                self.ack(n.get());
                if typ == "encrypt" && child(n.get(), "count").is_some() {
                    let me = self.clone();
                    tokio::spawn(async move {
                        if let Err(e) = me.upload_prekeys(false).await {
                            log::warn!("messenger e2ee: pre-key refill failed: {e}");
                        }
                    });
                }
            }
            "call" => self.ack(n.get()),
            "chatstate" => {
                if let Some((chat, sender_fbid, typing, audio)) = chat_state(n.get())
                    && sender_fbid != self.fbid()
                {
                    self.emit(Event::Typing { chat, sender_fbid, typing, audio });
                }
            }
            "xmlstreamend" => return Some(Err(anyhow!("the server ended the stream"))),
            _ => {}
        }
        None
    }

    async fn after_login(&self) -> Result<()> {
        let resp = self.iq("encrypt", "get", None, kids(vec![node("count", vec![], None)])).await?;
        let count: u32 = child(resp.get(), "count").and_then(|c| attr(c, "value")).and_then(|v| v.parse().ok()).unwrap_or(0);
        log::info!("messenger e2ee: {count} pre-keys on the server");
        if count < MIN_PREKEYS {
            self.upload_prekeys(count == 0).await?;
        }
        self.iq("passive", "set", None, kids(vec![node("active", vec![], None)])).await?;
        Ok(())
    }

    /// Uploads one-time pre-keys with our identity and signed pre-key (whatsmeow uploadPreKeys).
    pub async fn upload_prekeys(&self, initial: bool) -> Result<()> {
        let n = if initial { 812 } else { WANTED_PREKEYS };
        let (dev, keys) = {
            let mut d = self.inner.dev.lock().unwrap();
            let keys = self.inner.db.generate_prekeys(&mut d, n);
            (d.clone(), keys)
        };
        let list = keys
            .iter()
            .map(|(id, pubkey)| {
                node("key", vec![], kids(vec![node("id", vec![], bytes(&id.to_be_bytes()[1..])), node("value", vec![], bytes(pubkey.to_vec()))]))
            })
            .collect();
        let spk = node(
            "skey",
            vec![],
            kids(vec![
                node("id", vec![], bytes(&dev.signed_prekey_id.to_be_bytes()[1..])),
                node("value", vec![], bytes(dev.signed_prekey().public_key.public_key_bytes().to_vec())),
                node("signature", vec![], bytes(dev.signed_prekey_signature.clone())),
            ]),
        );
        let content = vec![
            node("registration", vec![], bytes(dev.registration_id.to_be_bytes().to_vec())),
            node("type", vec![], bytes(vec![5])),
            node("identity", vec![], bytes(dev.identity().public_key().public_key_bytes().to_vec())),
            node("list", vec![], kids(list)),
            spk,
        ];
        self.iq("encrypt", "set", None, kids(content)).await?;
        log::info!("messenger e2ee: uploaded {n} pre-keys");
        Ok(())
    }

    fn ack(&self, n: &NodeRef<'_>) {
        let mut a = vec![("class", n.tag.to_string()), ("id", attr(n, "id").unwrap_or_default())];
        if let Some(from) = attr(n, "from") {
            a.push(("to", from));
        }
        if let Some(p) = attr(n, "participant") {
            a.push(("participant", p));
        }
        if let Some(r) = attr(n, "recipient") {
            a.push(("recipient", r));
        }
        if &*n.tag != "message" {
            if let Some(t) = attr(n, "type") {
                a.push(("type", t));
            }
        }
        let _ = self.send_node(&node("ack", a, None));
    }

    fn handle_receipt(&self, n: &NodeRef<'_>) {
        self.ack(n);
        let Some(from) = jid_attr(n, "from") else { return };
        let is_group = from.server == Server::Group;
        let sender = if is_group { jid_attr(n, "participant").unwrap_or_else(|| from.clone()) } else { from.clone() };
        let chat = if is_group {
            ChatId { jid: from.to_non_ad().to_string(), is_group: true }
        } else if sender.user.as_str() == self.fbid() {
            // Our own other device read something: the chat is the recipient.
            match jid_attr(n, "recipient") {
                Some(r) => ChatId { jid: r.to_non_ad().to_string(), is_group: false },
                None => return,
            }
        } else {
            ChatId { jid: from.to_non_ad().to_string(), is_group: false }
        };
        let mut ids = vec![attr(n, "id").unwrap_or_default()];
        if let Some(list) = child(n, "list") {
            ids.extend(children(list).iter().filter_map(|i| attr(i, "id")));
        }
        let ts = attr(n, "t").and_then(|t| t.parse::<i64>().ok()).unwrap_or(0).saturating_mul(1000);
        self.emit(Event::Receipt {
            chat,
            sender_fbid: sender.user.to_string(),
            ids,
            kind: attr(n, "type").unwrap_or_default(),
            timestamp_ms: ts,
        });
    }

    async fn handle_message(&self, n: &NodeRef<'_>) {
        let id = attr(n, "id").unwrap_or_default();
        let opened = {
            let mut st = self.inner.signal.lock().await;
            open_message(&mut st, &self.fbid(), n).await
        };
        let Some(o) = opened else {
            self.ack(n);
            return;
        };
        for m in o.messages {
            log::info!("messenger e2ee: message, kind {}{}", kind_name(&m.content), if m.chat.is_group { " (group)" } else { "" });
            self.emit(Event::Message(m));
        }
        if let (Some(err), false) = (o.failed, o.got_content) {
            self.emit(Event::Undecryptable { id: id.clone(), chat: o.chat, sender_fbid: o.sender.user.to_string(), error: err });
            let dev = self.device();
            let _ = self.send_node(&super::e2ee_send::retry_receipt(n, &id, dev.registration_id));
            self.ack(n);
            return;
        }
        self.receipt_for(n, &id, o.from_me);
    }

    /// The delivery receipt for a handled message (whatsmeow sendMessageReceipt).
    fn receipt_for(&self, n: &NodeRef<'_>, id: &str, from_me: bool) {
        let mut a = vec![("id", id.to_string())];
        if let Some(from) = attr(n, "from") {
            a.push(("to", from));
        }
        if let Some(r) = attr(n, "recipient") {
            a.push(("recipient", r));
        }
        if let Some(p) = attr(n, "participant") {
            a.push(("participant", p));
        }
        if from_me {
            a.push(("type", "sender".into()));
        }
        let _ = self.send_node(&node("receipt", a, None));
    }

    /// Marks messages of a chat as read (whatsmeow MarkRead). `sender_fbid` matters in groups.
    pub fn mark_read(&self, chat: &ChatId, sender_fbid: &str, ids: &[String]) -> Result<()> {
        let Some((first, rest)) = ids.split_first() else { return Ok(()) };
        let mut a = vec![("id", first.clone()), ("type", "read".into()), ("to", chat.jid.clone()), ("t", (now_ms() / 1000).to_string())];
        if chat.is_group && !sender_fbid.is_empty() {
            a.push(("participant", msgr_jid(sender_fbid, 0).to_string()));
        }
        let content = (!rest.is_empty())
            .then(|| kids(vec![node("list", vec![], kids(rest.iter().map(|i| node("item", vec![("id", i.clone())], None)).collect()))]))
            .flatten();
        self.send_node(&node("receipt", a, content))
    }

    /// Says we type (or record a voice message) in a chat, or stopped.
    pub fn chat_presence(&self, chat: &ChatId, typing: bool, audio: bool) -> Result<()> {
        self.send_node(&chat_state_node(chat, typing, audio))
    }

    /// Removes this device from the account (whatsmeow Logout, Messenger branch) and wipes
    /// the local state.
    pub async fn logout(&self) -> Result<()> {
        let dev = self.device();
        if let Some(id) = dev.wa_device_id {
            let remove = node(
                "remove",
                vec![("id", id.to_string())],
                kids(vec![node("identity", vec![], bytes(dev.identity().public_key().public_key_bytes().to_vec()))]),
            );
            self.iq("fbid:devices", "set", None, kids(vec![remove])).await?;
        }
        *self.inner.out.lock().unwrap() = None;
        self.inner.db.wipe();
        let fresh = Device::generate(&dev.fbid);
        self.inner.db.save_device(&fresh);
        *self.inner.signal.lock().await = SignalStore::new(self.inner.db.clone(), &fresh);
        *self.inner.dev.lock().unwrap() = fresh;
        Ok(())
    }

    /// Sends a text to a person (`to` = fbid) or a group (`to` = "<id>@g.us").
    pub async fn send_text(&self, to: &str, text: &str, reply_to: Option<Quoted>) -> Result<String> {
        self.send(&chat_for(to), Consumer::Text(proto::MessageText::plain(text)), reply_to).await
    }

    /// Sends any consumer content (text, reaction, edit, unsend) to a chat.
    pub async fn send(&self, chat: &ChatId, content: Consumer, reply_to: Option<Quoted>) -> Result<String> {
        super::e2ee_send::send(self, chat, content, reply_to).await
    }

    /// An encrypted group's subject and members (`w:g2` interactive query).
    pub async fn group_info(&self, group: &str) -> Result<GroupInfo> {
        super::e2ee_send::group_info(self, group).await
    }

    /// The device numbers of a Messenger user (`fbid:devices`).
    pub async fn devices_of(&self, fbid: &str) -> Result<Vec<u16>> {
        Ok(super::e2ee_send::user_devices(self, &[fbid.to_string()]).await?.iter().map(|j| j.device).collect())
    }

    pub(super) fn new_message_id(&self) -> String {
        super::e2ee_send::facebook_message_id()
    }

    pub(super) async fn wait_ack(&self, id: &str, n: &Node) -> Result<OwnedNodeRef> {
        self.send_and_wait(id, n, Duration::from_secs(45)).await
    }
}

/// What one incoming `<message>` gave once decrypted.
#[derive(Debug)]
pub(super) struct Opened {
    pub chat: ChatId,
    /// The sending device.
    pub sender: Jid,
    pub from_me: bool,
    pub messages: Vec<IncomingMessage>,
    /// The message's content was read (or had been already: a duplicate delivery).
    pub got_content: bool,
    /// The last decryption error, if any `enc` failed.
    pub failed: Option<String>,
}

/// Decrypts every `enc` child of an incoming `<message>` (None without a `from`).
///
/// One-to-one: a `pkmsg`/`msg` in our Signal session with the sender's device. Group: the
/// sender's device puts its sender key (SKDM) in a `pkmsg`/`msg` for us, then the message
/// itself comes once as the `skmsg`, encrypted with that sender key; the key is stored by
/// (group, sender device). The direct ones are opened first so a new sender key is known
/// before its `skmsg`, whatever order the server keeps. A re-sent message (an answer to our
/// retry receipt) comes as a lone `pkmsg`/`msg` carrying the whole message.
pub(super) async fn open_message(st: &mut SignalStore, own_fbid: &str, n: &NodeRef<'_>) -> Option<Opened> {
    let id = attr(n, "id").unwrap_or_default();
    let from = jid_attr(n, "from")?;
    let is_group = from.server == Server::Group;
    let sender = if is_group { jid_attr(n, "participant").unwrap_or_else(|| from.clone()) } else { from.clone() };
    let from_me = sender.user.as_str() == own_fbid;
    let chat = if is_group {
        ChatId { jid: from.to_non_ad().to_string(), is_group: true }
    } else if from_me {
        let r = jid_attr(n, "recipient").map(|r| r.to_non_ad()).unwrap_or_else(|| from.to_non_ad());
        ChatId { jid: r.to_string(), is_group: false }
    } else {
        ChatId { jid: from.to_non_ad().to_string(), is_group: false }
    };
    let ts = attr(n, "t").and_then(|t| t.parse::<i64>().ok()).unwrap_or(0).saturating_mul(1000);
    let mut encs: Vec<&NodeRef<'_>> = children(n).iter().filter(|c| &*c.tag == "enc").collect();
    encs.sort_by_key(|e| attr(e, "type").as_deref() == Some("skmsg"));
    let has_skmsg = encs.last().is_some_and(|e| attr(e, "type").as_deref() == Some("skmsg"));
    let mut o = Opened { chat, sender, from_me, messages: vec![], got_content: false, failed: None };
    for enc in encs {
        let typ = attr(enc, "type").unwrap_or_default();
        let v: u32 = attr(enc, "v").and_then(|v| v.parse().ok()).unwrap_or(2);
        let Some(ct) = enc.content_bytes() else { continue };
        let plain = match decrypt(st, &typ, ct, &o.sender, &o.chat).await {
            Ok(p) => p,
            Err(e) if e.to_string().contains("duplicate message") => {
                // Already decrypted on an earlier delivery (the receipt did not reach the
                // server): nothing to show, the receipt settles it.
                log::info!("messenger e2ee: {typ} delivered again, already handled");
                // In a group the content is in the skmsg (or a lone re-sent msg).
                o.got_content |= !is_group || typ == "skmsg" || !has_skmsg;
                continue;
            }
            Err(e) => {
                log::warn!("messenger e2ee: cannot decrypt {typ} ({} bytes): {e}", ct.len());
                o.failed = Some(format!("{typ}: {e}"));
                continue;
            }
        };
        if v != proto::FB_MESSAGE_VERSION {
            log::info!("messenger e2ee: ignoring a v{v} plaintext ({} bytes)", plain.len());
            o.got_content = true;
            continue;
        }
        match proto::decode_armadillo(&plain) {
            Ok(d) => {
                if let Some(skdm) = &d.transport.skdm
                    && is_group
                {
                    process_skdm(st, &o.chat, &o.sender, &skdm.axolotl).await;
                }
                if d.transport.application.is_some() {
                    o.got_content = true;
                }
                if let Some(content) = d.consumer {
                    let quoted = d.application.and_then(|a| a.metadata.quoted);
                    o.messages.push(IncomingMessage {
                        id: id.clone(),
                        chat: o.chat.clone(),
                        sender_fbid: o.sender.user.to_string(),
                        sender_device: o.sender.device,
                        from_me,
                        timestamp_ms: ts,
                        content,
                        quoted,
                    });
                }
            }
            Err(e) => {
                log::warn!("messenger e2ee: undecodable plaintext ({} bytes): {e}", plain.len());
                o.got_content = true;
            }
        }
    }
    Some(o)
}

async fn decrypt(st: &mut SignalStore, typ: &str, ct: &[u8], sender: &Jid, chat: &ChatId) -> Result<Vec<u8>> {
    let mut rng = rand::make_rng::<rand::rngs::StdRng>();
    match typ {
        "pkmsg" | "msg" => {
            let msg = if typ == "pkmsg" {
                CiphertextMessage::PreKeySignalMessage(PreKeySignalMessage::try_from(ct)?)
            } else {
                CiphertextMessage::SignalMessage(SignalMessage::try_from(ct)?)
            };
            let addr = signal_addr(sender);
            // One write-through store in every role: separate views over the same Db.
            let (mut ids, mut pks, spk) = (st.clone(), st.clone(), st.clone());
            let out = message_decrypt(&msg, &addr, st, &mut ids, &mut pks, &spk, &mut rng, UsePQRatchet::No).await?;
            if let Some(pk) = out.consumed_prekey_id {
                let _ = st.remove_pre_key(pk).await;
            }
            Ok(out.plaintext)
        }
        "skmsg" if chat.is_group => {
            let name = SenderKeyName::new(chat.jid.clone(), signal_addr_string(sender));
            Ok(group_decrypt(ct, st, &name).await?)
        }
        other => bail!("unsupported enc type {other}"),
    }
}

async fn process_skdm(st: &mut SignalStore, chat: &ChatId, sender: &Jid, axolotl: &[u8]) {
    let Ok(msg) = SenderKeyDistributionMessage::try_from(axolotl) else {
        log::warn!("messenger e2ee: bad sender key distribution ({} bytes)", axolotl.len());
        return;
    };
    let name = SenderKeyName::new(chat.jid.clone(), signal_addr_string(sender));
    if let Err(e) = process_sender_key_distribution_message(&name, &msg, st).await {
        log::warn!("messenger e2ee: sender key not stored: {e}");
    }
}

/// A chat from a fbid or a full JID.
pub fn chat_for(to: &str) -> ChatId {
    if to.ends_with("@g.us") {
        ChatId { jid: to.to_string(), is_group: true }
    } else {
        let fbid = to.split('@').next().unwrap_or(to);
        ChatId { jid: format!("{fbid}@msgr"), is_group: false }
    }
}

pub fn kind_name(c: &Consumer) -> &'static str {
    match c {
        Consumer::Text(_) => "text",
        Consumer::ExtendedText { .. } => "text+link",
        Consumer::Media { kind, .. } => kind.stanza_type(),
        Consumer::Location { .. } => "location",
        Consumer::Contact { .. } => "contact",
        Consumer::Reaction { .. } => "reaction",
        Consumer::Edit { .. } => "edit",
        Consumer::Revoke { .. } => "unsend",
        Consumer::Poll { .. } => "poll",
        Consumer::Other(name) => name,
    }
}

// ---- Socket ----

type Ws = crate::chrome_net::Ws;

/// The socket, open and upgraded within 30 s in all (TCP, TLS and the HTTP upgrade): a server
/// that takes the connection and then says nothing must not hold `run` (and its lock) forever.
async fn connect_ws(user_agent: &str) -> Result<Ws> {
    tokio::time::timeout(Duration::from_secs(30), open_ws(user_agent))
        .await
        .map_err(|_| anyhow!("the chat server did not answer the WebSocket in time"))?
}

async fn open_ws(user_agent: &str) -> Result<Ws> {
    let b = crate::chrome_net::browser_for(user_agent);
    crate::chrome_net::websocket(b, &format!("wss://{CHAT_HOST}/ws/chat"), "https://www.messenger.com", None)
        .await
        .map_err(|e| anyhow!("the chat server refused the WebSocket ({e})"))
}

async fn next_frame(ws: &mut Ws, decoder: &mut wacore::framing::FrameDecoder) -> Result<Vec<u8>> {
    loop {
        if let Some(f) = decoder.decode_frame() {
            return Ok(f.to_vec());
        }
        match tokio::time::timeout(Duration::from_secs(20), ws.next()).await {
            Ok(Some(Ok(m))) if m.is_close() => bail!("the chat server closed the socket during the handshake"),
            Ok(Some(Ok(m))) => decoder.feed(&m.as_payload()[..]),
            Ok(Some(Err(e))) => bail!("socket error during the handshake: {e}"),
            Ok(None) => bail!("the chat server closed the socket during the handshake"),
            Err(_) => bail!("no handshake answer"),
        }
    }
}

/// Noise XX with the `WA 06 03` prologue; returns the transport ciphers.
async fn handshake(ws: &mut Ws, dev: &Device, payload: Vec<u8>) -> Result<(NoiseCipher, NoiseCipher, wacore::framing::FrameDecoder)> {
    // The lab switch exists in debug builds only: a release always checks the chain.
    let policy = if cfg!(debug_assertions) && std::env::var("MOSAIK_MSGR_NOISE_SKIP_CERT").is_ok() {
        NoiseCertPolicy::DangerSkipCertChainVerify
    } else {
        NoiseCertPolicy::Strict
    };
    let mut hs = XxHandshakeState::new_with_cert_policy(dev.noise(), payload, &WA_CONN_HEADER, policy)?;
    let hello = hs.build_client_hello()?;
    let mut first = WA_CONN_HEADER.to_vec();
    first.extend(wacore::framing::encode_frame(&hello, None)?);
    ws.send(WsMessage::binary(first)).await?;
    let mut decoder = wacore::framing::FrameDecoder::new();
    let server_hello = next_frame(ws, &mut decoder).await?;
    let finish = hs.read_server_hello_and_build_client_finish(&server_hello).map_err(|e| anyhow!("server hello: {e}"))?;
    ws.send(WsMessage::binary(wacore::framing::encode_frame(&finish, None)?)).await?;
    let out = hs.finish()?;
    Ok((out.write_cipher, out.read_cipher, decoder))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_parsing_finds_the_tokens() {
        let html = r#"x["DTSGInitialData",[],{"token":"AbC:12"},258] "USER_ID":"42" "cryptoAuthToken":{"encrypted_serialized_cat":"AQ-_x","expiration_time_in_seconds":1800000000,"logoutToken":"z"} "__spin_r":1056273360,"#;
        let p = parse_page(html, "c_user=61586465541023; xs=1").unwrap();
        assert_eq!(p.fbid, "61586465541023");
        assert_eq!(p.fb_dtsg, "AbC:12");
        assert_eq!(p.cat, "AQ-_x");
        assert_eq!(p.cat_expires, 1800000000);
        assert_eq!(p.app_version, "302.0.1056273360");
        assert_eq!(parse_page(html, "").unwrap().fbid, "42");
        assert!(parse_page("<html>", "").is_err());
    }

    #[test]
    fn chat_states_both_ways() {
        use super::super::wire::marshal_node;
        use whatsapp_rust::wacore_binary::marshal::unmarshal_packed_ref;
        let state = |attrs: Vec<(&'static str, String)>, kid: Node| {
            let b = marshal_node(&node("chatstate", attrs, kids(vec![kid])));
            chat_state(&unmarshal_packed_ref(&b).unwrap())
        };
        let dm = state(vec![("from", "100@msgr".into())], node("composing", vec![], None)).unwrap();
        assert_eq!(dm, (ChatId { jid: "100@msgr".into(), is_group: false }, "100".into(), true, false));
        let group = state(vec![("from", "555@g.us".into()), ("participant", "300.0:2@msgr".into())], node("composing", vec![("media", "audio".into())], None)).unwrap();
        assert_eq!(group, (ChatId { jid: "555@g.us".into(), is_group: true }, "300".into(), true, true));
        let paused = state(vec![("from", "100.0:3@msgr".into())], node("paused", vec![], None)).unwrap();
        assert_eq!((paused.0.jid.as_str(), paused.2), ("100@msgr", false));
        assert!(state(vec![("from", "100@msgr".into())], node("gone", vec![], None)).is_none());

        let sent = marshal_node(&chat_state_node(&ChatId { jid: "100@msgr".into(), is_group: false }, true, true));
        let r = unmarshal_packed_ref(&sent).unwrap();
        assert_eq!((r.tag(), attr(&r, "to").as_deref()), ("chatstate", Some("100@msgr")));
        let kid = &children(&r)[0];
        assert_eq!((kid.tag(), attr(kid, "media").as_deref()), ("composing", Some("audio")));
        let sent = marshal_node(&chat_state_node(&ChatId { jid: "555@g.us".into(), is_group: true }, false, false));
        assert_eq!(children(&unmarshal_packed_ref(&sent).unwrap())[0].tag(), "paused");
    }

    #[test]
    fn jazoest_is_two_plus_the_char_sum() {
        assert_eq!(jazoest("AB"), "2131");
    }

    #[test]
    fn register_form_has_the_captured_shape() {
        let mut dev = Device::generate("61586465541023");
        dev.wa_device_id = Some(7);
        let page = PageInfo { fbid: dev.fbid.clone(), fb_dtsg: "d".into(), cat: "c".repeat(2339), cat_expires: 0, app_version: "302.0.1".into() };
        let f = register_form(&dev, &page);
        let get = |k: &str| f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).unwrap();
        let names: Vec<_> = f.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["fbid", "fb_cat", "app_id", "device_id", "e_regid", "e_keytype", "e_ident", "e_skey_id", "e_skey_val", "e_skey_sig", "debug_info"]);
        // Lengths as captured from messenger.com: 8, 4, 44, 4, 44, 88 base64 chars.
        assert_eq!((get("e_regid").len(), get("e_keytype"), get("e_ident").len()), (8, "BQ==".to_string(), 44));
        assert_eq!((get("e_skey_id").len(), get("e_skey_val").len(), get("e_skey_sig").len()), (4, 44, 88));
        assert_eq!(get("device_id").len(), 36);
        let payload = client_payload(&dev, &page.cat, "UA", &page.app_version).unwrap();
        let mut fields = vec![];
        super::super::pb::each(&payload, |n, v| {
            fields.push(n);
            if n == 1 {
                assert_eq!(v.u64(), 61586465541023);
            }
            if n == 20 {
                assert_eq!(v.u64(), 1);
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(fields, [1, 3, 5, 12, 13, 18, 20, 21, 22, 31, 32, 33]);
    }

    #[test]
    fn chat_ids() {
        assert_eq!(chat_for("123").jid, "123@msgr");
        assert_eq!(chat_for("123@msgr").jid, "123@msgr");
        assert!(chat_for("99@g.us").is_group);
        assert_eq!(msgr_jid("123", 7).to_string().split('@').nth(1), Some("msgr"));
    }
}
