//! TikTok direct messages, as tiktok.com's web inbox reads and sends them, with the user's
//! tiktok.com session (cookies from the app's login page).
//!
//! Our own client, written from what tiktok.com does in a browser (lab/tt: the messages'
//! protobuf schema, rebuilt from the site's code, and captures). The inbox talks to
//! `im-api.tiktok.com` in protobuf over HTTPS: a `Request` envelope (command, sequence, the
//! web client's headers) whose body carries one command's message, answered by a `Response`.
//! Only the session cookies are needed (no signed URL).
//!
//! - `v2/message/get_by_user_init` (203): the chats and their latest messages, page by page;
//!   it also gives the user's message cursor;
//! - `v1/message/get_by_user` (200): the messages since that cursor, read every few seconds;
//! - `v1/message/send` (100), `v3/conversation/mark_read` (2002);
//! - names and pictures: `tiktok/v1/im/user/profile/` (JSON).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::engine::EngineError;
use crate::inbox::{Inbox, NewMessage};

pub const NET: &str = "tiktok";
/// The login page; the session is ready once tiktok.com leaves it.
pub const LOGIN_URL: &str = "https://www.tiktok.com/login";
const IM: &str = "https://im-api.tiktok.com/";
/// The page tiktok.com's messages are read in: its requests' Referer and fetch metadata.
const PAGE: &str = "https://www.tiktok.com/messages";
const SDK: &str = crate::client_id::TIKTOK_IM_SDK;
const BUILD: &str = crate::client_id::TIKTOK_IM_BUILD;
const POLL: Duration = Duration::from_secs(5);
/// Pages of chats read at the start (10 chats each).
const INIT_PAGES: usize = 30;

const ONE_TO_ONE: u64 = 1;

type R<T> = Result<T, EngineError>;

fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::msg(e.to_string())
}

// ---- Protobuf, the little the inbox needs ----

pub(crate) mod pb {
    pub fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }

    pub fn num(out: &mut Vec<u8>, field: u32, v: u64) {
        varint(u64::from(field) << 3, out);
        varint(v, out);
    }

    pub fn bytes(out: &mut Vec<u8>, field: u32, v: &[u8]) {
        varint((u64::from(field) << 3) | 2, out);
        varint(v.len() as u64, out);
        out.extend_from_slice(v);
    }

    pub fn map_entry(out: &mut Vec<u8>, field: u32, k: &str, v: &str) {
        let mut e = Vec::new();
        bytes(&mut e, 1, k.as_bytes());
        bytes(&mut e, 2, v.as_bytes());
        bytes(out, field, &e);
    }

    #[derive(Clone, Debug, PartialEq)]
    pub enum Val<'a> {
        Num(u64),
        Bytes(&'a [u8]),
    }

    fn read_varint(b: &[u8], i: &mut usize) -> Option<u64> {
        let (mut v, mut shift) = (0u64, 0u32);
        loop {
            let c = *b.get(*i)?;
            *i += 1;
            if shift < 64 {
                v |= u64::from(c & 0x7f) << shift;
            }
            if c < 0x80 {
                return Some(v);
            }
            shift += 7;
            if shift > 70 {
                return None;
            }
        }
    }

    /// A message's fields in order ((number, value)); None when it isn't protobuf.
    pub fn fields(b: &[u8]) -> Option<Vec<(u32, Val<'_>)>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            let key = read_varint(b, &mut i)?;
            let (f, w) = ((key >> 3) as u32, key & 7);
            if f == 0 {
                return None;
            }
            let v = match w {
                0 => Val::Num(read_varint(b, &mut i)?),
                1 => {
                    let s = b.get(i..i + 8)?;
                    i += 8;
                    Val::Num(u64::from_le_bytes(s.try_into().ok()?))
                }
                5 => {
                    let s = b.get(i..i + 4)?;
                    i += 4;
                    Val::Num(u64::from(u32::from_le_bytes(s.try_into().ok()?)))
                }
                2 => {
                    let n = read_varint(b, &mut i)? as usize;
                    let s = b.get(i..i.checked_add(n)?)?;
                    i += n;
                    Val::Bytes(s)
                }
                _ => return None,
            };
            out.push((f, v));
        }
        Some(out)
    }

    /// One decoded message, read by field number.
    pub struct Msg<'a>(pub Vec<(u32, Val<'a>)>);

    impl<'a> Msg<'a> {
        pub fn parse(b: &'a [u8]) -> Msg<'a> {
            Msg(fields(b).unwrap_or_default())
        }
        pub fn num(&self, f: u32) -> u64 {
            self.0.iter().find_map(|(n, v)| if *n == f { if let Val::Num(x) = v { Some(*x) } else { None } } else { None }).unwrap_or(0)
        }
        pub fn bytes(&self, f: u32) -> &'a [u8] {
            self.0.iter().find_map(|(n, v)| if *n == f { if let Val::Bytes(x) = v { Some(*x) } else { None } } else { None }).unwrap_or(&[])
        }
        pub fn str(&self, f: u32) -> String {
            String::from_utf8_lossy(self.bytes(f)).into_owned()
        }
        pub fn msg(&self, f: u32) -> Msg<'a> {
            Msg::parse(self.bytes(f))
        }
        pub fn all(&self, f: u32) -> Vec<&'a [u8]> {
            self.0.iter().filter_map(|(n, v)| if *n == f { if let Val::Bytes(x) = v { Some(*x) } else { None } } else { None }).collect()
        }
        pub fn nums(&self, f: u32) -> Vec<u64> {
            self.0.iter().filter_map(|(n, v)| if *n == f { if let Val::Num(x) = v { Some(*x) } else { None } } else { None }).collect()
        }
        /// A map<string, string> field.
        pub fn map(&self, f: u32) -> Vec<(String, String)> {
            self.all(f).into_iter().map(|e| { let m = Msg::parse(e); (m.str(1), m.str(2)) }).collect()
        }
    }
}

use pb::Msg;

/// A chat as the inbox lists it (`ConversationInfoV2`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Conv {
    pub id: String,
    pub short: u64,
    pub kind: u64,
    pub ticket: String,
    pub people: Vec<String>,
    pub name: String,
    pub icon: String,
    pub read_index: u64,
    pub muted: bool,
    /// Pinned to the top of the inbox ("stick on top").
    pub pinned: bool,
    /// TikTok's unread count is `badge - read_badge` (its badges count messages received and read).
    pub badge: u64,
    pub read_badge: u64,
}

pub(crate) fn parse_conv(b: &[u8]) -> Conv {
    let m = Msg::parse(b);
    let people = m.msg(6).all(1).into_iter().map(|p| Msg::parse(p).num(1).to_string()).collect();
    let core = m.msg(50);
    let setting = m.msg(51);
    Conv {
        id: m.str(1),
        short: m.num(2),
        kind: m.num(3),
        ticket: m.str(4),
        people,
        name: core.str(5),
        icon: core.str(7),
        read_index: setting.num(5),
        muted: setting.num(6) != 0,
        pinned: setting.num(7) != 0,
        badge: m.num(11),
        read_badge: setting.num(17),
    }
}

/// A chat's sound and pin as TikTok's inbox lists them.
pub(crate) fn chat_state(c: &Conv) -> crate::inbox::NetChatState {
    crate::inbox::NetChatState { pinned: Some(c.pinned), muted_until: Some(if c.muted { -1 } else { 0 }), ..Default::default() }
}

/// cmd 921's body (`SetConversationSettingInfoRequestBody`, as tiktok.com's "Mute" and "Pin to
/// top" send it): the chat, then only what changes.
pub(crate) fn setting_body(conv: &str, short: u64, kind: u64, pin: Option<bool>, mute: Option<bool>) -> Vec<u8> {
    let mut body = Vec::new();
    pb::bytes(&mut body, 1, conv.as_bytes());
    pb::num(&mut body, 2, short);
    pb::num(&mut body, 3, kind);
    if let Some(on) = pin {
        pb::num(&mut body, 4, on as u64);
    }
    if let Some(on) = mute {
        pb::num(&mut body, 5, on as u64);
    }
    body
}

/// cmd 2038's answer: each chat (field 1: its ID at 1, its people at 3) with each person's
/// read index (user at 1, index at 3), as (chat, user, index).
pub(crate) fn parse_read_indexes(raw: &[u8]) -> Vec<(String, String, u64)> {
    let mut out = vec![];
    for c in Msg::parse(raw).all(1) {
        let c = Msg::parse(c);
        let conv = c.str(1);
        for p in c.all(3) {
            let p = Msg::parse(p);
            out.push((conv.clone(), p.num(1).to_string(), p.num(3)));
        }
    }
    out
}

/// A message (`MessageBody`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Message {
    pub conv: String,
    pub conv_kind: u64,
    pub id: u64,
    pub index: u64,
    pub short: u64,
    pub kind: u64,
    pub sender: String,
    pub content: String,
    pub ext: HashMap<String, String>,
    pub ts: i64,
    /// The message's properties (field 15): reactions are "e:<emoji>" keys ("e:love" is a
    /// heart), each with who set it and when.
    pub props: Vec<(String, Vec<(String, i64)>)>,
    /// The content of TikTok's newer cards (field 20, `MessageContent`): a sticker (1805)
    /// carries its picture here, not in `content`.
    pub content_pb: Vec<u8>,
}

/// A reaction key of TikTok's ("e:love", "e:😂") as the emoji shown.
fn reaction_emoji(key: &str) -> Option<String> {
    let e = key.strip_prefix("e:")?;
    Some(if e == "love" { "❤️".to_string() } else { e.to_string() })
}

/// The emoji shown as TikTok's key ("❤️" is its "love").
fn reaction_key(emoji: &str) -> String {
    if matches!(emoji, "❤️" | "❤") { "e:love".to_string() } else { format!("e:{emoji}") }
}

pub(crate) fn parse_message(b: &[u8]) -> Message {
    let m = Msg::parse(b);
    Message {
        conv: m.str(1),
        conv_kind: m.num(2),
        id: m.num(3),
        index: m.num(4),
        short: m.num(5),
        kind: m.num(6),
        sender: m.num(7).to_string(),
        content: m.str(8),
        ext: m.map(9).into_iter().collect(),
        ts: m.num(10) as i64,
        props: m
            .all(15)
            .into_iter()
            .map(|e| {
                let entry = Msg::parse(e);
                let items = entry.msg(2).all(1).into_iter().map(|it| { let it = Msg::parse(it); (it.num(1).to_string(), it.num(3) as i64) }).collect();
                (entry.str(1), items)
            })
            .collect(),
        content_pb: m.bytes(20).to_vec(),
    }
}

/// A sticker as TikTok's card carries it (`MessageContent.sticker_card`, field 7): its
/// picture (`sticker`, a `BaseImage`: url_list 2, resolution 5 {width 1, height 2}), else its
/// placeholder (`fallback` 3 → `placeholder` 1): (url, width, height). Its kind (`req_base`
/// 200 → `query_data` 1 → `extra` "a:sticker_type": still, moving, video sticker, AI emoji)
/// only sizes it on tiktok.com; the app tells a moving one from its file.
fn sticker_card(content_pb: &[u8]) -> Option<(String, i64, i64)> {
    let card = Msg::parse(content_pb).msg(7);
    let image = |im: &Msg| -> Option<(String, i64, i64)> {
        let url = im.all(2).into_iter().map(|u| String::from_utf8_lossy(u).into_owned()).find(|u| u.starts_with("https://"))?;
        let res = im.msg(5);
        Some((url, res.num(1) as i64, res.num(2) as i64))
    };
    image(&card.msg(1)).or_else(|| image(&card.msg(3).msg(1)))
}

/// A sticker message as the app shows it (a picture without a bubble; moving when its file moves).
fn sticker(url: String, w: i64, h: i64) -> Value {
    let mut info = json!({ "mimetype": "image/webp" });
    if w > 0 && h > 0 {
        info["w"] = json!(w);
        info["h"] = json!(h);
    }
    json!({ "type": "m.sticker", "msgtype": "m.image", "body": "Sticker", "url": url, "info": info })
}

fn first_url(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if s.starts_with("https://") => Some(s.clone()),
        Value::Object(o) => o.get("url_list").and_then(Value::as_array).and_then(|l| l.iter().find_map(|u| u.as_str().filter(|u| u.starts_with("https://")).map(str::to_string))),
        _ => None,
    }
}

/// What the app shows of a message, or None to leave it out.
pub(crate) fn content_of(m: &Message) -> Option<Value> {
    let c: Value = serde_json::from_str(&m.content).unwrap_or(Value::Null);
    let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    match m.kind {
        // Text.
        7 => {
            let text = s("text");
            if text.is_empty() { None } else { Some(json!({ "msgtype": "m.text", "body": text })) }
        }
        // A shared video or photo post: its link, with the cover in a preview card.
        8 => {
            let item = s("itemId");
            if item.is_empty() {
                return Some(json!({ "msgtype": "m.notice", "body": "Shared a video" }));
            }
            let url = format!("https://www.tiktok.com/@/video/{item}");
            let mut preview = json!({ "matched_url": url, "og:url": url, "og:site_name": "TikTok" });
            let title = s("content_title");
            if !title.is_empty() {
                preview["og:title"] = json!(title);
            }
            let name = s("content_name");
            if !name.is_empty() {
                preview["og:description"] = json!(format!("@{name}"));
            }
            if let Some(img) = c.get("cover_url").and_then(first_url).or_else(|| c.get("content_thumb").and_then(first_url)) {
                preview["og:image"] = json!(img);
                if let (Some(w), Some(h)) = (c.get("cover_width").and_then(Value::as_i64), c.get("cover_height").and_then(Value::as_i64)) {
                    preview["og:image:width"] = json!(w);
                    preview["og:image:height"] = json!(h);
                }
            }
            Some(json!({ "msgtype": "m.text", "body": url, "com.beeper.linkpreviews": [preview] }))
        }
        // A sticker (TikTok's "emoji" type; a nudge from the chat's action bar too, `a:src`
        // "action_bar:nudge"): `url.url_list`, width, height. tiktok.com shows every one as a
        // sticker.
        5 => {
            let url = c.get("url").and_then(first_url)?;
            let (w, h) = (c.get("width").and_then(Value::as_i64).unwrap_or(0), c.get("height").and_then(Value::as_i64).unwrap_or(0));
            Some(sticker(url, w, h))
        }
        // TikTok's own notices ("X liked a {{1}} you shared", "You can now chat"): the {{n}}
        // are filled from the template ("post").
        1 => {
            let mut tips = s("tips");
            for t in c.get("template").and_then(Value::as_array).into_iter().flatten() {
                if let (Some(k), Some(name)) = (t.get("key").and_then(Value::as_i64), t.get("name").and_then(Value::as_str)) {
                    tips = tips.replace(&format!("{{{{{k}}}}}"), name);
                }
            }
            if tips.is_empty() { None } else { Some(json!({ "msgtype": "m.notice", "body": tips })) }
        }
        // A comment shared from a video: the comment, with the video's link.
        40 => {
            let comment = s("comment");
            let author = s("author_name");
            let video = s("aweme_id");
            let mut body = if author.is_empty() { comment } else { format!("{author}: {comment}") };
            if !video.is_empty() {
                body = format!("{body}\nhttps://www.tiktok.com/@/video/{video}");
            }
            Some(json!({ "msgtype": "m.text", "body": body.trim() }))
        }
        // A "hello" sticker (sent to start a chat): its moving picture when it has one.
        15 => {
            let st = c.get("stickers").and_then(Value::as_array).and_then(|l| l.first());
            let url = st.and_then(|st| ["animate_url", "static_url", "url"].iter().find_map(|k| st.get(*k).and_then(first_url)));
            match url {
                Some(url) => Some(sticker(url, 0, 0)),
                None => Some(json!({ "msgtype": "m.notice", "body": "Sticker" })),
            }
        }
        // A sticker of TikTok's sticker tray (a card): its picture is in `content_pb`.
        1805 => match sticker_card(&m.content_pb) {
            Some((url, w, h)) => Some(sticker(url, w, h)),
            None => Some(json!({ "msgtype": "m.notice", "body": "Sticker" })),
        },
        // TikTok's internal signals and the cards not shown here yet (the other 1800s).
        k if k >= 1000 => None,
        // A LIVE shared (its room): said, with the host's LIVE page.
        _ if c.as_object().is_some_and(|o| o.keys().any(|k| k.contains("live") || k == "room_id" || k == "roomId")) => {
            let host = ["owner_display_id", "unique_id", "uniqueId", "anchor_name", "nickname", "owner_name"].iter().map(|k| s(k)).find(|v| !v.is_empty()).unwrap_or_default();
            let mut c = json!({ "msgtype": "m.text" });
            let link = if host.is_empty() { String::new() } else { format!("\nhttps://www.tiktok.com/@{host}/live") };
            crate::said::mark_then(&mut c, "Shared a LIVE", &[], &link);
            Some(c)
        }
        // The rest (voice, private videos, comments shared, new stickers): said, not shown.
        k => {
            let keys: Vec<&String> = c.as_object().map(|o| o.keys().collect()).unwrap_or_default();
            log::info!("tiktok: message type {k} not shown here (keys {keys:?})");
            Some(json!({ "msgtype": "m.notice", "body": "Message not supported here yet: open TikTok to see it.", "com.omnichat.unsupported": true }))
        }
    }
}

/// A message the sender took back (TikTok keeps it in the list, marked).
fn recalled(m: &Message) -> bool {
    m.ext.get("s:is_recalled").is_some_and(|v| v == "true")
}

/// TikTok hides some messages from one side (`s:invisible` / `s:visible`).
fn hidden_for(m: &Message, me: &str) -> bool {
    if let Some(v) = m.ext.get("s:visible") {
        let list: Vec<String> = serde_json::from_str::<Vec<Value>>(v).unwrap_or_default().iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect();
        if !list.is_empty() && !list.iter().any(|u| u == me) {
            return true;
        }
    }
    if let Some(v) = m.ext.get("s:invisible") {
        let list: Vec<String> = serde_json::from_str::<Vec<Value>>(v).unwrap_or_default().iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect();
        if list.iter().any(|u| u == me) {
            return true;
        }
    }
    false
}

#[derive(Clone, Default)]
struct Session {
    cookies: String,
    device: String,
}

#[derive(Default)]
struct Inner {
    session: Option<Session>,
    running: bool,
    error: String,
    seq: u64,
}

#[derive(Clone)]
pub struct Tt {
    inbox: Arc<Inbox>,
    /// The account's slot (several TikTok accounts: see accounts.rs).
    slot: u32,
    inner: Arc<Mutex<Inner>>,
    /// Connects as the account's Chrome (chrome_net.rs: its TLS, HTTP/2 and header order).
    http: wreq::Client,
    /// Bumped when the phone changes networks: the inbox is read again at once.
    net: Arc<tokio::sync::watch::Sender<u64>>,
}

/// Where a chat's page of older messages starts next: "" once TikTok says there is nothing
/// more (or leads nowhere), None to stay. An empty page whose cursor moves isn't the last.
fn older_cursor(anchor: u64, next: u64, more: bool, empty: bool) -> Option<String> {
    let moves = next > 0 && (anchor == 0 || next < anchor);
    match (more, moves) {
        (false, _) => Some(String::new()),
        (true, true) => Some(next.to_string()),
        (true, false) => empty.then(String::new),
    }
}

impl Tt {
    pub fn new(inbox: Arc<Inbox>, slot: u32) -> Self {
        let browser = crate::client_id::peek_browser(&inbox, &crate::accounts::slot_key("tt", slot, "browser"), crate::client_id::network_platform(NET));
        let http = crate::chrome_net::client(browser).timeout(Duration::from_secs(40)).build().expect("http client");
        Self { inbox, slot, inner: Arc::new(Mutex::new(Inner { seq: 10_000, ..Default::default() })), http, net: Arc::new(tokio::sync::watch::channel(0).0) }
    }

    /// The phone changed networks: the wait after failed reads (grown during the gap, up to
    /// 5 min) ends and the inbox is read now.
    pub fn network_changed(&self) {
        self.net.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A setting of this account: "tt.cookies" for the first one (as before several
    /// accounts), "tt#2.cookies" for slot 2. A chat's state (read index, badge, ticket) is the
    /// account's too: two accounts may share a conversation (writing to each other).
    pub(crate) fn key(&self, name: &str) -> String {
        crate::accounts::slot_key("tt", self.slot, name)
    }

    /// The browser tiktok.com is used in, kept with the account (client_id.rs): the login page,
    /// every request and the IM envelope name it.
    pub fn browser(&self) -> crate::client_id::Browser {
        crate::client_id::account_browser(&self.inbox, &self.key("browser"), crate::client_id::network_platform(NET))
    }

    pub fn paired(&self) -> bool {
        self.inbox.setting(&self.key("cookies")).is_some_and(|c| c.contains("sessionid="))
    }

    /// The account's TikTok user ID.
    pub fn me(&self) -> Option<String> {
        self.inbox.setting(&self.key("user_id")).filter(|s| !s.is_empty())
    }

    pub fn my_name(&self) -> String {
        self.inbox.setting(&self.key("username")).filter(|s| !s.is_empty()).unwrap_or_else(|| "TikTok".into())
    }

    pub fn bridge_state(&self) -> &'static str {
        let i = self.lock();
        if i.session.is_some() {
            "CONNECTED"
        } else if !i.error.is_empty() {
            if self.paired() { "TRANSIENT_DISCONNECT" } else { "BAD_CREDENTIALS" }
        } else if self.paired() {
            "CONNECTING"
        } else {
            "LOGGED_OUT"
        }
    }

    fn changed(&self) {
        self.inbox.emit("bridge_state", "", "", NET, None);
        self.inbox.emit("accounts", "", "", NET, None);
    }

    fn session(&self) -> R<Session> {
        self.lock().session.clone().ok_or_else(|| err("TikTok is not connected"))
    }

    /// Connects with the cookies of a tiktok.com login ("name=value; …"), or the saved ones.
    /// Rows kept from versions before 26 Nov 2026 that TikTok won't send again (only a chat's
    /// last messages come at sync): notices still showing "{{1}}" get their word, and the
    /// "not supported" rows (TikTok's own signals, almost all) are hidden. Once.
    fn repair_stored(&self) {
        let done = "tt.repaired_v1";
        if self.inbox.setting(done).is_some() {
            return;
        }
        let rows: Vec<(String, String, String)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT e.event_id, e.content, e.room_id FROM event e JOIN room r ON r.room_id = e.room_id
                 WHERE r.network = ?1 AND e.state_key IS NULL AND (e.content LIKE '%{{%' OR e.content LIKE '%com.omnichat.unsupported%')",
            ) else {
                return;
            };
            st.query_map([NET], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        let mut fixed = 0;
        let mut rooms = std::collections::BTreeSet::new();
        for (ev, content, room) in rows {
            rooms.insert(room);
            let Ok(mut c) = serde_json::from_str::<Value>(&content) else { continue };
            if c.get("com.omnichat.unsupported").is_some() {
                let _ = self.inbox.db().execute("INSERT OR IGNORE INTO hidden (event_id) VALUES (?)", [&ev]);
                fixed += 1;
                continue;
            }
            let body = c["body"].as_str().unwrap_or_default().to_string();
            let mut out = String::new();
            let mut rest = body.as_str();
            while let Some(i) = rest.find("{{") {
                out.push_str(&rest[..i]);
                match rest[i..].find("}}") {
                    Some(j) => { out.push_str("post"); rest = &rest[i + j + 2..]; }
                    None => { out.push_str(&rest[i..]); rest = ""; }
                }
            }
            out.push_str(rest);
            if out != body {
                c["body"] = json!(out);
                let _ = self.inbox.db().execute("UPDATE event SET content=? WHERE event_id=?", rusqlite::params![c.to_string(), ev]);
                fixed += 1;
            }
        }
        log::info!("tiktok: {fixed} stored messages repaired");
        self.inbox.set_setting(done, "1");
        if fixed > 0 {
            for room in rooms {
                self.inbox.emit("room", &room, "", NET, None);
            }
        }
    }

    pub async fn connect(&self, cookies: Option<String>) -> R<()> {
        self.repair_stored();
        let cookies = cookies.filter(|c| c.contains("sessionid=")).or_else(|| self.inbox.setting(&self.key("cookies"))).unwrap_or_default();
        if !cookies.contains("sessionid=") {
            return Err(err("not logged in to TikTok"));
        }
        // Who this session is (the passport's account page, as tiktok.com reads it).
        let url = format!(
            "https://www.tiktok.com/passport/web/account/info/?aid=1459&app_language={}&device_platform=web_pc",
            crate::client_id::locale().split('-').next().unwrap_or("en")
        );
        let resp = crate::chrome_net::fetch(self.http.get(&url).headers(self.browser().headers()), &wreq::Method::GET, &url, PAGE, None)
            .header("cookie", &cookies)
            .send()
            .await;
        let v: Value = match resp {
            Ok(r) => r.json().await.unwrap_or(Value::Null),
            Err(e) => {
                self.lock().error = e.to_string();
                self.changed();
                return Err(err(format!("TikTok can't be reached: {e}")));
            }
        };
        let me = v.pointer("/data/user_id_str").and_then(Value::as_str).map(str::to_string)
            .or_else(|| v.pointer("/data/user_id").and_then(Value::as_u64).map(|u| u.to_string()))
            .unwrap_or_default();
        if me.is_empty() || me == "0" {
            self.lock().error = "TikTok asked to log in again".into();
            self.inbox.set_setting(&self.key("cookies"), "");
            self.changed();
            return Err(err("TikTok asked to log in again"));
        }
        let username = v.pointer("/data/username").and_then(Value::as_str).unwrap_or("");
        let screen = v.pointer("/data/screen_name").and_then(Value::as_str).unwrap_or("");
        let shown = if !username.is_empty() { format!("@{username}") } else { screen.to_string() };
        self.inbox.set_setting(&self.key("username"), &shown);
        if let Some(pic) = v.pointer("/data/avatar_url").and_then(Value::as_str) {
            self.inbox.set_setting(&self.key("mypic"), pic);
        }
        let device = self.inbox.setting(&self.key("device")).filter(|d| d.len() >= 18).unwrap_or_else(|| {
            let mut b = [0u8; 8];
            let _ = getrandom::getrandom(&mut b);
            // Like the web client's: 19 digits starting with 7.
            let d = (7_000_000_000_000_000_000u64 + u64::from_le_bytes(b) % 600_000_000_000_000_000).to_string();
            self.inbox.set_setting(&self.key("device"), &d);
            d
        });
        self.inbox.set_setting(&self.key("cookies"), &cookies);
        self.inbox.set_setting(&self.key("user_id"), &me);
        {
            let mut i = self.lock();
            i.session = Some(Session { cookies, device });
            i.error.clear();
        }
        self.changed();
        let start = {
            let mut i = self.lock();
            let start = !i.running;
            i.running = true;
            start
        };
        if start {
            let me = self.clone();
            tokio::spawn(async move {
                let mut net = me.net.subscribe();
                if let Err(e) = me.init_sync().await {
                    log::warn!("tiktok first sync: {e}");
                }
                let mut quiet = 0u32;
                let mut tick = 0u32;
                // Failed reads wait longer each time (up to 5 min), never a burst of retries.
                let mut backoff = crate::client_id::Backoff::new(POLL, Duration::from_secs(300));
                me.peer_reads().await;
                loop {
                    if crate::client_id::wait_or_network(&mut net, crate::client_id::jitter(POLL, 0.2)).await {
                        (backoff, quiet) = (crate::client_id::Backoff::new(POLL, Duration::from_secs(300)), 0);
                    }
                    if me.lock().session.is_none() {
                        break;
                    }
                    match me.poll().await {
                        Ok(n) => {
                            backoff.ok();
                            quiet = if n == 0 { quiet.saturating_add(1) } else { 0 }
                        }
                        Err(e) => {
                            log::warn!("tiktok poll: {e}");
                            let wait = backoff.fail_for(&e.to_string());
                            if crate::client_id::wait_or_network(&mut net, wait).await {
                                backoff.ok();
                            }
                            continue;
                        }
                    }
                    // Whether the others read our last messages ("Seen"): no message tells it.
                    tick = tick.wrapping_add(1);
                    if tick % 6 == 0 {
                        me.peer_reads().await;
                    }
                    // A chat muted or pinned in TikTok's app: no message tells it either; the
                    // first page of the inbox, every five minutes or so.
                    if tick % 60 == 0
                        && let Err(e) = me.list_pages(1).await {
                            log::info!("tiktok list: {e}");
                        }
                    // A quiet inbox is read less often (every 15 s after ten minutes).
                    if quiet > 120 {
                        tokio::time::sleep(crate::client_id::jitter(Duration::from_secs(10), 0.2)).await;
                    }
                }
                me.lock().running = false;
            });
        }
        Ok(())
    }

    pub fn disconnect(&self) {
        self.lock().session = None;
        self.changed();
    }

    pub fn logout(&self) {
        self.lock().session = None;
        // Its session and its chats' marks (read, badges, places), only its own.
        crate::accounts::forget_settings(
            &self.inbox,
            "tt",
            self.slot,
            &["cookies", "user_id", "username", "mypic", "cursor", "device", "browser"],
            &["badge", "conv", "index", "read"],
        );
        self.changed();
    }

    fn expired(&self) {
        log::warn!("tiktok: the session ended");
        {
            let mut i = self.lock();
            i.session = None;
            i.error = "TikTok asked to log in again".into();
        }
        self.inbox.set_setting(&self.key("cookies"), "");
        self.changed();
    }

    // ---- The inbox's protobuf calls ----

    fn envelope(&self, s: &Session, cmd: u64, body_field: u32, body: &[u8]) -> Vec<u8> {
        let seq = {
            let mut i = self.lock();
            i.seq += 1;
            i.seq
        };
        let mut b = Vec::with_capacity(body.len() + 400);
        pb::num(&mut b, 1, cmd);
        pb::num(&mut b, 2, seq);
        pb::bytes(&mut b, 3, SDK.as_bytes());
        pb::bytes(&mut b, 4, b"");
        pb::num(&mut b, 5, 3);
        pb::num(&mut b, 6, 0);
        pb::bytes(&mut b, 7, BUILD.as_bytes());
        let mut wrapped = Vec::with_capacity(body.len() + 8);
        pb::bytes(&mut wrapped, body_field, body);
        pb::bytes(&mut b, 8, &wrapped);
        pb::bytes(&mut b, 9, s.device.as_bytes());
        pb::bytes(&mut b, 11, b"web");
        // What tiktok.com's IM SDK says of itself and its browser (the same browser as the
        // request's User-Agent and client hints).
        let browser = self.browser();
        let ua = browser.user_agent();
        let (language, platform) = (crate::client_id::locale(), browser.platform.navigator_platform());
        let version = ua.strip_prefix("Mozilla/").unwrap_or(&ua);
        for (k, v) in [
            ("aid", "1988"),
            ("app_name", "tiktok_web"),
            ("channel", "web"),
            ("device_platform", "web_pc"),
            ("device_id", s.device.as_str()),
            ("os", browser.platform.name()),
            ("browser_language", language.as_str()),
            ("browser_platform", platform),
            ("browser_name", "Mozilla"),
            ("browser_version", version),
        ] {
            pb::map_entry(&mut b, 15, k, v);
        }
        pb::num(&mut b, 18, 1);
        b
    }

    /// One command; its answer's body (the `ResponseBody` field of that command).
    async fn im(&self, cmd: u64, path: &str, body_field: u32, body: &[u8]) -> R<Vec<u8>> {
        let s = self.session()?;
        let req = self.envelope(&s, cmd, body_field, body);
        let url = format!("{IM}{path}");
        // tiktok.com's IM SDK posts from the messages page to im-api (same site, with cookies).
        let rb = crate::chrome_net::in_order(self.http.post(&url).headers(self.browser().headers()), crate::chrome_net::Order::TikTokIm);
        let resp = crate::chrome_net::fetch(rb, &wreq::Method::POST, &url, PAGE, Some("application/x-protobuf"))
            .header("content-type", "application/x-protobuf")
            .header("cookie", &s.cookies)
            .body(req)
            .send()
            .await
            .map_err(err)?;
        let status = resp.status();
        let raw = resp.bytes().await.map_err(err)?;
        if status.as_u16() == 401 || status.as_u16() == 403 {
            self.expired();
            return Err(err("TikTok asked to log in again"));
        }
        if !status.is_success() {
            return Err(err(format!("TikTok answered {status}")));
        }
        let top = Msg::parse(&raw);
        let code = top.num(3);
        if code != 0 {
            let desc = top.str(4);
            // The session ended (TikTok's "not logged in" codes).
            if matches!(code, 5 | 7 | 8 | 10 | 11) && desc.to_lowercase().contains("login") {
                self.expired();
            }
            return Err(err(format!("TikTok: {} ({code})", if desc.is_empty() { "refused" } else { desc.as_str() })));
        }
        Ok(top.msg(6).bytes(body_field).to_vec())
    }

    /// The chats and their latest messages, as the web inbox opens (history: no notification).
    async fn init_sync(&self) -> R<()> {
        self.list_pages(INIT_PAGES).await
    }

    async fn list_pages(&self, pages: usize) -> R<()> {
        let mut cursor = 0u64;
        let mut first = true;
        for _ in 0..pages {
            let mut body = Vec::new();
            pb::num(&mut body, 1, cursor);
            let raw = self.im(203, "v2/message/get_by_user_init", 203, &body).await?;
            let m = Msg::parse(&raw);
            if first {
                let per_user = m.num(3);
                // A saved cursor (from the last run) is kept: get_by_user gives what came since.
                if per_user > 0 && self.inbox.setting(&self.key("cursor")).filter(|c| !c.is_empty()).is_none() {
                    self.inbox.set_setting(&self.key("cursor"), &per_user.to_string());
                }
                first = false;
            }
            let convs: Vec<Conv> = m.all(2).into_iter().map(parse_conv).collect();
            let msgs: Vec<Message> = m.all(1).into_iter().map(parse_message).collect();
            log::info!("tiktok init: {} chats, {} messages", convs.len(), msgs.len());
            self.apply(&convs, &msgs, false).await;
            let next = m.num(4);
            let more = m.nums(5).first().copied().unwrap_or(0) != 0;
            // A page without chats isn't the last one while the cursor moves.
            if !more || next == cursor {
                break;
            }
            cursor = next;
        }
        Ok(())
    }

    /// The messages since the cursor; how many came.
    async fn poll(&self) -> R<usize> {
        let mut cursor: u64 = self.inbox.setting(&self.key("cursor")).and_then(|c| c.parse().ok()).unwrap_or(0);
        let mut total = 0;
        for _ in 0..10 {
            let mut body = Vec::new();
            pb::num(&mut body, 1, cursor);
            pb::num(&mut body, 2, 50);
            let raw = self.im(200, "v1/message/get_by_user", 200, &body).await?;
            let m = Msg::parse(&raw);
            let msgs: Vec<Message> = m.all(1).into_iter().map(parse_message).collect();
            total += msgs.len();
            if !msgs.is_empty() {
                // Chats not known here yet (a new chat): read from the inbox first.
                let unknown: HashSet<String> = msgs.iter().filter(|x| self.room_of(&x.conv).is_none()).map(|x| x.conv.clone()).collect();
                let read = if unknown.is_empty() { Ok(()) } else { self.init_sync().await };
                self.apply(&[], &msgs, true).await;
                // A new chat that couldn't be read: its messages aren't here yet. The cursor
                // stays, so the next poll gets them again (the ones stored are skipped).
                read?;
            }
            let next = m.num(2);
            if next > 0 && next != cursor {
                cursor = next;
                self.inbox.set_setting(&self.key("cursor"), &cursor.to_string());
            }
            if m.num(3) == 0 {
                break;
            }
        }
        Ok(total)
    }

    /// Scrolled up to the oldest message here: the pages before it, in the background (once at
    /// a time per chat).
    pub fn want_older(&self, room: &str, conv: &str) {
        static BUSY: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
        let busy = BUSY.get_or_init(Default::default);
        if self.inbox.setting(&format!("tt.older.{room}")).is_some_and(|c| c.is_empty()) || !busy.lock().unwrap().insert(room.to_string()) {
            return;
        }
        let (me, room, conv) = (self.clone(), room.to_string(), conv.to_string());
        tokio::spawn(async move {
            // Pages with nothing to show are gone through, a few at a time.
            for _ in 0..5 {
                match me.load_older(&room, &conv).await {
                    Ok(0) if me.inbox.setting(&format!("tt.older.{room}")).is_some_and(|c| !c.is_empty()) => {}
                    Ok(_) => break,
                    Err(e) => {
                        log::warn!("tiktok older messages: {e}");
                        break;
                    }
                }
            }
            busy.lock().unwrap().remove(&room);
        });
    }

    /// One page (20) of the messages before the oldest one here, as tiktok.com loads them when
    /// a chat is scrolled up (`v1/message/get_by_conversation`, direction "older"); how many came.
    async fn load_older(&self, room: &str, conv: &str) -> R<usize> {
        let (short, kind, _) = self.conv_meta(conv).ok_or_else(|| err("this TikTok chat isn't loaded yet"))?;
        let key = format!("tt.older.{room}");
        let anchor: u64 = self.inbox.setting(&key).and_then(|c| c.parse().ok()).unwrap_or(0);
        let mut body = Vec::new();
        pb::bytes(&mut body, 1, conv.as_bytes());
        pb::num(&mut body, 2, kind);
        pb::num(&mut body, 3, short);
        pb::num(&mut body, 4, 1);
        pb::num(&mut body, 5, anchor);
        pb::num(&mut body, 6, 20);
        let raw = self.im(301, "v1/message/get_by_conversation", 301, &body).await?;
        let m = Msg::parse(&raw);
        let msgs: Vec<Message> = m.all(1).into_iter().map(parse_message).collect();
        log::info!("tiktok older: {} messages", msgs.len());
        self.apply(&[], &msgs, false).await;
        let next = m.num(2);
        let more = m.nums(3).first().copied().unwrap_or(0) != 0;
        if let Some(c) = older_cursor(anchor, next, more, msgs.is_empty()) {
            self.inbox.set_setting(&key, &c);
        }
        self.inbox.emit("room", room, "", NET, None);
        Ok(msgs.len())
    }

    fn room_of(&self, conv: &str) -> Option<String> {
        let login = self.me().unwrap_or_default();
        self.inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, login, conv], |r| r.get(0))
            .ok()
    }

    /// What a chat needs to send and to be read (short ID, kind, ticket).
    fn conv_meta(&self, conv: &str) -> Option<(u64, u64, String)> {
        let v: Value = serde_json::from_str(&self.inbox.setting(&self.key(&format!("conv.{conv}")))?).ok()?;
        Some((v["short"].as_u64()?, v["kind"].as_u64().unwrap_or(ONE_TO_ONE), v["ticket"].as_str().unwrap_or("").to_string()))
    }

    /// Writes chats and messages to the inbox.
    async fn apply(&self, convs: &[Conv], msgs: &[Message], live: bool) {
        let me = self.me().unwrap_or_default();
        // Names and pictures of the people (only those not known yet).
        let mut people: Vec<String> = convs.iter().flat_map(|c| c.people.iter().cloned()).chain(msgs.iter().map(|m| m.sender.clone())).collect();
        people.sort();
        people.dedup();
        people.retain(|u| *u != me && u != "0" && !self.known_person(u));
        if !people.is_empty() {
            self.fetch_people(&people).await;
        }
        let mut unread: BTreeMap<String, i64> = BTreeMap::new();
        for c in convs {
            if c.id.is_empty() {
                continue;
            }
            let meta = json!({ "short": c.short, "kind": c.kind, "ticket": c.ticket });
            let k = self.key(&format!("conv.{}", c.id));
            if self.inbox.setting(&k).as_deref() != Some(meta.to_string().as_str()) {
                self.inbox.set_setting(&k, &meta.to_string());
            }
            let dm = c.kind == ONE_TO_ONE;
            let other = c.people.iter().find(|u| **u != me).cloned().unwrap_or_default();
            let (pname, ppic) = self.person(&other);
            let name = if !c.name.is_empty() { c.name.clone() } else if dm { pname.clone() } else { String::new() };
            let login = me.clone();
            let (room, _) = self.inbox.room_for(NET, &login, &c.id, dm, &name);
            if !name.is_empty() {
                self.inbox.set_room_field(&room, "name", &name);
            }
            let pic = if !c.icon.is_empty() { c.icon.clone() } else if dm { ppic } else { String::new() };
            if !pic.is_empty() {
                self.inbox.set_room_field(&room, "avatar", &pic);
            }
            for u in &c.people {
                if *u == me {
                    continue;
                }
                let (n, p) = self.person(u);
                self.inbox.set_member(&room, &Inbox::user_id(NET, u), &n, &p);
            }
            // Muted and pinned there (TikTok's mute has no end): here too, where it changed.
            self.inbox.chat_state_from_network(&room, &chat_state(c), false);
            self.inbox.set_setting(&self.key(&format!("read.{}", c.id)), &c.read_index.to_string());
            self.inbox.set_setting(&self.key(&format!("badge.{}", c.id)), &c.badge.to_string());
            let n = c.badge.saturating_sub(c.read_badge);
            if n > 0 && !live {
                unread.insert(room.clone(), n as i64);
            }
        }
        // Oldest first, so the chats' order and previews follow.
        let mut msgs: Vec<&Message> = msgs.iter().collect();
        msgs.sort_by_key(|m| (m.ts, m.index));
        let mut read_ts: BTreeMap<String, i64> = BTreeMap::new();
        let mut first_unread: BTreeMap<String, i64> = BTreeMap::new();
        for m in msgs {
            let Some(room) = self.room_of(&m.conv) else { continue };
            let id = m.id.to_string();
            let mine = m.sender == me;
            if hidden_for(m, &me) {
                continue;
            }
            if recalled(m) {
                // As every network's: the text goes (or is kept, as the chat is set), the chat's
                // preview follows. Taken back before: nothing more to do.
                let shown = "SELECT 1 FROM event e JOIN rs_message m ON m.event_id=e.event_id WHERE m.room_id=? AND m.remote_id=? AND e.redacted=0";
                let shown = self.inbox.db().query_row(shown, [&room, &id], |_| Ok(())).is_ok();
                if shown {
                    self.inbox.redact(&room, &id);
                }
                continue;
            }
            // The lowest one here: where the page of older messages starts ("" once TikTok said
            // there is nothing older).
            if m.index > 0 {
                let ok = format!("tt.older.{room}");
                match self.inbox.setting(&ok) {
                    None => self.inbox.set_setting(&ok, &m.index.to_string()),
                    Some(cur) if !cur.is_empty() && cur.parse::<u64>().is_ok_and(|c| m.index < c) => self.inbox.set_setting(&ok, &m.index.to_string()),
                    _ => {}
                }
            }
            // The highest message index in the chat (marking it read names it).
            let ik = self.key(&format!("index.{}", m.conv));
            let had: u64 = self.inbox.setting(&ik).and_then(|s| s.parse().ok()).unwrap_or(0);
            if m.index > had {
                self.inbox.set_setting(&ik, &m.index.to_string());
            }
            if let Some(ev) = self.inbox.event_of(&room, &id) {
                // Kept from an older version: a notice still showing "{{1}}", or a message
                // shown as "not supported" that is now shown (or hidden, for TikTok's signals).
                let stored: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap_or_default();
                if stored.contains("{{") || stored.contains("com.omnichat.unsupported") {
                    match content_of(m) {
                        Some(mut c) if !c.get("com.omnichat.unsupported").is_some_and(|u| u == true) => {
                            c["com.omnichat.tiktok"] = json!({ "index": m.index });
                            let _ = self.inbox.db().execute("UPDATE event SET content=? WHERE event_id=?", rusqlite::params![c.to_string(), ev]);
                        }
                        None => {
                            let _ = self.inbox.db().execute("INSERT OR IGNORE INTO hidden (event_id) VALUES (?)", [&ev]);
                        }
                        _ => {}
                    }
                    self.inbox.emit("room", &room, "", NET, None);
                }
                continue;
            }
            // A change of a message's reactions (type 70002): its properties, for the message
            // with that client ID.
            if m.kind == 70002 {
                if let Some(cid) = m.ext.get("s:client_message_id")
                    && let Some(target) = self.remote_of_client(&room, cid) {
                        self.apply_reactions(&room, &target, &m.props, &me, m.ts);
                    }
                continue;
            }
            let Some(mut content) = content_of(m) else { continue };
            // Its place in the chat: the others' read index is compared to it ("Seen"); its
            // client ID names it in reaction changes.
            content["com.omnichat.tiktok"] = json!({ "index": m.index, "client": m.ext.get("s:client_message_id").cloned().unwrap_or_default() });
            // Sent from here and answered without its ID: the message shown takes it now.
            if mine
                && let Some(ev) = m.ext.get("s:client_message_id").and_then(|cid| self.inbox.event_of(&room, &format!("pending-{cid}"))) {
                    self.inbox.sent(&ev, Some(&id), None);
                    let _ = self.inbox.db().execute(
                        "UPDATE event SET content=json_set(content, '$.\"com.omnichat.tiktok\"', json(?2)) WHERE event_id=?1",
                        rusqlite::params![ev, json!({ "index": m.index }).to_string()],
                    );
                    continue;
                }
            if live && !mine {
                // One more message received: TikTok's badge counts it.
                let bk = self.key(&format!("badge.{}", m.conv));
                let b: u64 = self.inbox.setting(&bk).and_then(|s| s.parse().ok()).unwrap_or(0);
                if b > 0 {
                    self.inbox.set_setting(&bk, &(b + 1).to_string());
                }
            }
            self.inbox.add_message(NET, NewMessage { room: &room, remote_id: &id, remote_sender: if mine { "" } else { &m.sender }, mine, ts: m.ts, content, status: "sent", live });
            if m.props.iter().any(|(k, _)| k.starts_with("e:")) {
                self.apply_reactions(&room, &id, &m.props, &me, m.ts);
            }
            // Read on TikTok up to this one (another device): no longer unread here.
            let read: u64 = self.inbox.setting(&self.key(&format!("read.{}", m.conv))).and_then(|s| s.parse().ok()).unwrap_or(0);
            if !mine && m.index > 0 && m.index <= read {
                let e = read_ts.entry(room.clone()).or_insert(0);
                *e = (*e).max(m.ts);
            } else if !mine && m.index > read {
                first_unread.entry(room.clone()).or_insert(m.ts);
            }
        }
        for (room, ts) in read_ts {
            self.inbox.read_elsewhere_upto(&room, ts);
        }
        // Not read on TikTok yet: unread here too (history doesn't count by itself).
        for (room, n) in unread {
            let first = first_unread.get(&room).copied().unwrap_or(i64::MAX);
            let _ = self.inbox.db().execute(
                "UPDATE room SET unread=MAX(unread, ?2) WHERE room_id=?1 AND read_upto_ts < ?3",
                rusqlite::params![room, n, first],
            );
            self.inbox.emit("room", &room, "", NET, None);
        }
    }

    /// The server ID of a chat's message with this client ID.
    fn remote_of_client(&self, room: &str, client: &str) -> Option<String> {
        self.inbox
            .db()
            .query_row(
                "SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id=m.event_id WHERE m.room_id=? AND json_extract(e.content, '$.\"com.omnichat.tiktok\".client')=?",
                rusqlite::params![room, client],
                |r| r.get(0),
            )
            .ok()
    }

    /// A message's reactions as its properties say (each person's latest emoji; who has none
    /// any more loses theirs).
    fn apply_reactions(&self, room: &str, target: &str, props: &[(String, Vec<(String, i64)>)], me: &str, ts: i64) {
        let mut latest: BTreeMap<String, (String, i64)> = BTreeMap::new();
        for (key, items) in props {
            let Some(emoji) = reaction_emoji(key) else { continue };
            for (uid, at) in items {
                if latest.get(uid).is_none_or(|(_, t)| at > t) {
                    latest.insert(uid.clone(), (emoji.clone(), *at));
                }
            }
        }
        // Who reacted before (here) and no longer does.
        let before: Vec<String> = self
            .inbox
            .event_of(room, target)
            .map(|ev| {
                let db = self.inbox.db();
                let Ok(mut st) = db.prepare("SELECT sender FROM reaction WHERE target=?") else { return vec![] };
                st.query_map([&ev], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
            })
            .unwrap_or_default();
        for sender in before {
            let uid = if sender == crate::inbox::ME { me.to_string() } else { sender.rsplit('_').next().unwrap_or_default().split(':').next().unwrap_or_default().to_string() };
            if !latest.contains_key(&uid) {
                self.inbox.react(NET, room, target, &uid, uid == me, "", ts);
            }
        }
        for (uid, (emoji, at)) in latest {
            self.inbox.react(NET, room, target, &uid, uid == me, &emoji, if at > 0 { at * 1000 } else { ts });
        }
    }

    /// Adds or removes our reaction on a message (`emoji` empty: removed).
    pub async fn react(&self, conv: &str, server_id: &str, client_id: &str, emoji: &str, old: &str) -> R<()> {
        let (short, kind, ticket) = self.conv_meta(conv).ok_or_else(|| err("this TikTok chat isn't loaded yet"))?;
        let me = self.me().unwrap_or_default();
        let mut prop = Vec::new();
        pb::bytes(&mut prop, 1, conv.as_bytes());
        pb::num(&mut prop, 2, kind);
        pb::num(&mut prop, 3, short);
        pb::num(&mut prop, 4, server_id.parse().unwrap_or(0));
        pb::bytes(&mut prop, 5, client_id.as_bytes());
        // One reaction each on TikTok: the old one goes, the new one comes.
        let mut change = |op: u64, key: &str| {
            let mut c = Vec::new();
            pb::num(&mut c, 1, op);
            pb::bytes(&mut c, 2, key.as_bytes());
            pb::bytes(&mut c, 3, b"");
            pb::bytes(&mut c, 4, me.as_bytes());
            pb::bytes(&mut prop, 6, &c);
        };
        if !old.is_empty() {
            change(1, &reaction_key(old));
        }
        if !emoji.is_empty() {
            change(0, &reaction_key(emoji));
        }
        let mut body = Vec::new();
        pb::bytes(&mut body, 1, &prop);
        pb::bytes(&mut body, 2, if ticket.is_empty() { b"deprecated" } else { ticket.as_bytes() });
        // The request's own status was checked by `im`; the body's (field 1) says if the
        // property changed.
        let raw = self.im(705, "v1/message/set_property", 705, &body).await?;
        let status = Msg::parse(&raw).num(1);
        if status != 0 {
            return Err(err(format!("TikTok refused the reaction ({status})")));
        }
        Ok(())
    }

    /// Takes back a message of ours for everyone.
    pub async fn recall(&self, conv: &str, server_id: &str) -> R<()> {
        let (short, kind, _) = self.conv_meta(conv).ok_or_else(|| err("this TikTok chat isn't loaded yet"))?;
        let mut body = Vec::new();
        pb::bytes(&mut body, 1, conv.as_bytes());
        pb::num(&mut body, 2, short);
        pb::num(&mut body, 3, kind);
        pb::num(&mut body, 4, server_id.parse().unwrap_or(0));
        self.im(702, "v1/message/recall", 702, &body).await?;
        Ok(())
    }

    /// Muted or pinned here: on TikTok too (a mute with an end is a mute there: TikTok has
    /// none). TikTok has no archive and no "unread" mark.
    pub async fn push_state(&self, conv: &str, s: crate::inbox::NetChatState) -> R<()> {
        let (short, kind, _) = self.conv_meta(conv).ok_or_else(|| err("this TikTok chat isn't loaded yet"))?;
        let pin = s.pinned;
        let mute = s.muted_until.map(|until| until != 0);
        if pin.is_none() && mute.is_none() {
            return Ok(());
        }
        let raw = self.im(921, "v1/conversation/set_setting_info", 921, &setting_body(conv, short, kind, pin, mute)).await?;
        let r = Msg::parse(&raw);
        let status = r.num(2);
        if status != 0 {
            return Err(err(format!("TikTok refused the change ({status})")));
        }
        // What TikTok now has: the next list sees no change to bring back.
        let set = r.msg(1);
        if let Some(room) = self.room_of(conv) {
            let mut seen = crate::inbox::NetChatState::default();
            if pin.is_some() {
                seen.pinned = Some(set.num(7) != 0);
            }
            if mute.is_some() {
                seen.muted_until = Some(if set.num(6) != 0 { -1 } else { 0 });
            }
            self.inbox.note_network_state(&room, &seen);
        }
        Ok(())
    }

    fn known_person(&self, uid: &str) -> bool {
        self.inbox
            .db()
            .query_row("SELECT COALESCE(displayname, '') <> '' FROM profile WHERE user_id=?", [Inbox::user_id(NET, uid)], |r| r.get::<_, bool>(0))
            .unwrap_or(false)
    }

    fn person(&self, uid: &str) -> (String, String) {
        if uid.is_empty() {
            return (String::new(), String::new());
        }
        self.inbox
            .db()
            .query_row("SELECT COALESCE(displayname, ''), COALESCE(avatar, '') FROM profile WHERE user_id=?", [Inbox::user_id(NET, uid)], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap_or_default()
    }

    /// Names, usernames and pictures, 20 people per call.
    async fn fetch_people(&self, uids: &[String]) {
        let Ok(s) = self.session() else { return };
        // Twenty at a time, a moment apart, and at most 10 batches per call (the others come
        // with the next read): a long contact list doesn't become a burst of requests.
        for (n, chunk) in uids.chunks(20).take(10).enumerate() {
            if n > 0 {
                tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(600), 0.3)).await;
            }
            let ids = serde_json::to_string(chunk).unwrap_or_default();
            let url = "https://www.tiktok.com/tiktok/v1/im/user/profile/";
            let rb = self
                .http
                .get(url)
                .query(&[("aid", "1988"), ("app_name", "tiktok_web"), ("device_platform", "web_pc"), ("source", "im_chat"), ("from_page", "message"), ("device_id", s.device.as_str()), ("user_ids", ids.as_str())])
                .headers(self.browser().headers());
            let resp = crate::chrome_net::fetch(rb, &wreq::Method::GET, url, PAGE, None).header("cookie", &s.cookies).send().await;
            let Ok(r) = resp else { continue };
            let v: Value = r.json().await.unwrap_or(Value::Null);
            for u in v.get("users").and_then(Value::as_array).into_iter().flatten() {
                let p = &u["im_user_profile"];
                let uid = p.get("user_id_str").and_then(Value::as_str).map(str::to_string).or_else(|| p.get("user_id").and_then(Value::as_u64).map(|x| x.to_string())).unwrap_or_default();
                if uid.is_empty() {
                    continue;
                }
                let nick = p.get("nick_name").and_then(Value::as_str).unwrap_or("");
                let handle = p.get("unique_id").and_then(Value::as_str).unwrap_or("");
                let name = if !nick.is_empty() { nick } else { handle };
                let pic = p.pointer("/avatars/avatar_medium").and_then(first_url).or_else(|| p.pointer("/avatars/avatar_small").and_then(first_url)).unwrap_or_default();
                let user = Inbox::user_id(NET, &uid);
                self.inbox.set_profile(&user, name, &pic);
                let _ = self.inbox.db().execute(
                    "UPDATE profile SET extra=json_set(COALESCE(extra, '{}'), '$.username', ?) WHERE user_id=?",
                    rusqlite::params![handle, user],
                );
            }
        }
    }

    // ---- Sending and reading ----

    /// Sends a text; the message's ID on TikTok.
    pub async fn send_text(&self, conv: &str, text: &str) -> R<String> {
        let (short, kind, ticket) = self.conv_meta(conv).ok_or_else(|| err("this TikTok chat isn't loaded yet"))?;
        let client_id = crate::instagram::uuid4();
        let content = json!({ "aweType": 0, "text": text }).to_string();
        let mut body = Vec::new();
        pb::bytes(&mut body, 1, conv.as_bytes());
        pb::num(&mut body, 2, kind);
        pb::num(&mut body, 3, short);
        pb::bytes(&mut body, 4, content.as_bytes());
        pb::map_entry(&mut body, 5, "s:mentioned_users", "");
        pb::map_entry(&mut body, 5, "s:client_message_id", &client_id);
        pb::num(&mut body, 6, 7);
        pb::bytes(&mut body, 7, if ticket.is_empty() { b"deprecated" } else { ticket.as_bytes() });
        pb::bytes(&mut body, 8, client_id.as_bytes());
        let raw = self.im(100, "v1/message/send", 100, &body).await?;
        let r = Msg::parse(&raw);
        let status = r.num(3);
        let check = r.num(5);
        if status != 0 || check != 0 {
            let why = r.str(6);
            return Err(err(if why.is_empty() { format!("TikTok didn't send it ({status}/{check})") } else { why }));
        }
        let id = r.num(1);
        if id == 0 {
            // Sent asynchronously: the inbox brings it, with this ID of ours.
            return Ok(format!("pending-{client_id}"));
        }
        Ok(id.to_string())
    }

    /// How far the others read the chats whose last message is ours (cmd 2038), as receipts;
    /// and how far the user read the chats unread here, on another device (the same answer
    /// holds the user's own read index): read here up to there.
    async fn peer_reads(&self) {
        let me = self.me().unwrap_or_default();
        let chats: Vec<(String, String)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT r.room_id, r.portal_id FROM room r LEFT JOIN event e ON e.event_id = r.last_event
                 WHERE r.network=?1 AND r.login_id=?2 AND (e.sender=?3 OR r.unread>0) ORDER BY r.last_ts DESC LIMIT 20",
            ) else {
                return;
            };
            st.query_map(rusqlite::params![NET, me, crate::inbox::ME], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        };
        if chats.is_empty() {
            return;
        }
        let mut body = Vec::new();
        for (_, conv) in &chats {
            pb::bytes(&mut body, 1, conv.as_bytes());
        }
        for (_, conv) in &chats {
            if let Some((short, _, _)) = self.conv_meta(conv) {
                pb::num(&mut body, 2, short);
            }
        }
        let raw = match self.im(2038, "v1/conversation/batch_get_conversation_participants_readindex", 2038, &body).await {
            Ok(raw) => raw,
            Err(e) => {
                log::info!("tiktok read indexes: {e}");
                return;
            }
        };
        for (conv, user, index) in parse_read_indexes(&raw) {
            let Some((room, _)) = chats.iter().find(|(_, p)| *p == conv) else { continue };
            if index == 0 {
                continue;
            }
            let ts: Option<i64> = self
                .inbox
                .db()
                .query_row(
                    "SELECT MAX(ts) FROM event WHERE room_id=?1 AND state_key IS NULL
                       AND CAST(json_extract(content, '$.\"com.omnichat.tiktok\".index') AS INTEGER) BETWEEN 1 AND ?2",
                    rusqlite::params![room, index as i64],
                    |r| r.get(0),
                )
                .ok()
                .flatten();
            let Some(ts) = ts else { continue };
            if user == me {
                // Read on the phone: that far, and TikTok's read mark here moves with it.
                let rk = self.key(&format!("read.{conv}"));
                if self.inbox.setting(&rk).and_then(|s| s.parse::<u64>().ok()).is_none_or(|r| r < index) {
                    self.inbox.set_setting(&rk, &index.to_string());
                }
                self.inbox.read_elsewhere_upto(room, ts);
            } else {
                self.inbox.receipt_upto(NET, room, &user, ts);
            }
        }
    }

    /// Marks the chat read on TikTok, up to its last message.
    pub async fn mark_read(&self, conv: &str) {
        let Some((short, kind, _)) = self.conv_meta(conv) else { return };
        let index: u64 = self.inbox.setting(&self.key(&format!("index.{conv}"))).and_then(|s| s.parse().ok()).unwrap_or(0);
        if index == 0 {
            return;
        }
        let mut body = Vec::new();
        pb::bytes(&mut body, 1, conv.as_bytes());
        pb::num(&mut body, 2, short);
        pb::num(&mut body, 3, kind);
        pb::num(&mut body, 4, index);
        pb::num(&mut body, 5, 0);
        pb::num(&mut body, 6, 0);
        // The badge read up to (TikTok's count of messages received), so its badge goes too.
        if let Some(badge) = self.inbox.setting(&self.key(&format!("badge.{conv}"))).and_then(|b| b.parse::<u64>().ok()).filter(|b| *b > 0) {
            pb::num(&mut body, 11, badge);
        }
        if let Err(e) = self.im(2002, "v3/conversation/mark_read", 604, &body).await {
            log::info!("tiktok mark read: {e}");
        } else {
            self.inbox.set_setting(&self.key(&format!("read.{conv}")), &index.to_string());
        }
    }

    /// A TikTok video as its public page has it (no login needed; with the session when there
    /// is one, so what only logged-in users see opens too): a playable MP4 link (the first of
    /// its links the video servers serve), the cookie that link wants, its cover, text, author
    /// and counts.
    ///
    /// TikTok's embed player API (player/api/v1/items) read here before answers 40302 "embed
    /// request rejected" since Dec. 2026 without its page's signature. The page's video links
    /// are tied to the `tt_chain_token` cookie the page sets (`tk=tt_chain_token`): the video
    /// servers answer 403 without it, so it goes with the link to the app's player.
    pub async fn video_info(&self, item_id: &str) -> R<Value> {
        use crate::engine_tt_social::{chain_token, page_item, video_links, video_out};
        if item_id.is_empty() || !item_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(err("not a TikTok video"));
        }
        let sent = self.session().map(|s| s.cookies).unwrap_or_default();
        // The video's page opened from tiktok.com, as a tab does.
        let mut rq = crate::chrome_net::navigate(self.http.get(format!("https://www.tiktok.com/@/video/{item_id}")).headers(self.browser().headers()), "same-origin")
            .header("referer", "https://www.tiktok.com/");
        if !sent.is_empty() {
            rq = rq.header("cookie", &sent);
        }
        let r = rq.send().await.map_err(err)?;
        if !r.status().is_success() {
            return Err(err(format!("TikTok answered {}", r.status())));
        }
        let set: Vec<String> = r.headers().get_all(http::header::SET_COOKIE).iter().filter_map(|v| v.to_str().ok().map(str::to_string)).collect();
        let cookie = chain_token(&set, &sent);
        let it = page_item(&r.text().await.map_err(err)?)?;
        let mut url = String::new();
        // The video servers answer 403 without TikTok's page as referrer and the page's cookie
        // (the app's player sends both too).
        for l in video_links(&it) {
            // The start of the video as the page's <video> asks for it; only the answer's
            // headers are read (the rest is dropped, as a player that stops does).
            let mut probe = crate::chrome_net::subresource(self.http.get(&l).headers(self.browser().headers()), &l, "https://www.tiktok.com/", crate::chrome_net::Media::Video);
            if !cookie.is_empty() {
                probe = probe.header("cookie", &cookie);
            }
            let ok = probe.send().await.ok().is_some_and(|r| {
                r.status().is_success() && r.headers().get("content-type").and_then(|c| c.to_str().ok()).is_some_and(|c| c.starts_with("video/"))
            });
            if ok {
                url = l;
                break;
            }
        }
        if url.is_empty() {
            return Err(err("TikTok doesn't let this video play outside its app"));
        }
        Ok(video_out(&it, &url, &cookie))
    }

    /// A page of tiktok.com's web API read with the session: what it answers without its
    /// page's signature (the For You feed, a video's comments and their replies).
    pub async fn web_get(&self, path: &str) -> R<Value> {
        let s = self.session()?;
        let url = format!("https://www.tiktok.com/{path}");
        let r = crate::chrome_net::fetch(self.http.get(&url).headers(self.browser().headers()), &wreq::Method::GET, &url, "https://www.tiktok.com/", None)
            .header("cookie", &s.cookies)
            .send()
            .await
            .map_err(err)?;
        if !r.status().is_success() {
            return Err(err(format!("TikTok answered {}", r.status())));
        }
        let text = r.text().await.map_err(err)?;
        if text.trim().is_empty() {
            return Err(err("TikTok sent nothing back"));
        }
        let v: Value = serde_json::from_str(&text).map_err(|_| err("TikTok's answer can't be read"))?;
        let code = v.get("status_code").or_else(|| v.get("statusCode")).and_then(Value::as_i64).unwrap_or(0);
        if code != 0 {
            let msg = v.get("status_msg").and_then(Value::as_str).filter(|m| !m.is_empty()).unwrap_or("refused");
            return Err(err(format!("TikTok: {msg} ({code})")));
        }
        Ok(v)
    }

    // --- Profiles (engine_tt_social.rs) ---

    /// A tiktok.com page (its HTML, which carries the page's data as JSON), as a browser opens
    /// it: with the session when there is one (a profile then says how it relates to the user).
    pub async fn web_page(&self, path: &str) -> R<String> {
        let mut rq = crate::chrome_net::navigate(self.http.get(format!("https://www.tiktok.com/{path}")).headers(self.browser().headers()), "same-origin")
            .header("referer", "https://www.tiktok.com/");
        if let Ok(s) = self.session() {
            rq = rq.header("cookie", s.cookies);
        }
        let r = rq.send().await.map_err(err)?;
        if !r.status().is_success() {
            return Err(err(format!("TikTok answered {}", r.status())));
        }
        r.text().await.map_err(err)
    }

    /// The account's own username (without "@"), as its login gave it; None when only its
    /// display name is known.
    pub fn my_username(&self) -> Option<String> {
        self.inbox.setting(&self.key("username")).and_then(|u| u.strip_prefix('@').map(str::to_string)).filter(|u| !u.is_empty())
    }

    /// The cookie TikTok's video servers want besides its referrer (tt_chain_token): videos of
    /// the feed answer 403 without it.
    pub fn video_cookie(&self) -> String {
        let Ok(s) = self.session() else { return String::new() };
        s.cookies.split(';').map(str::trim).filter(|c| c.starts_with("tt_chain_token=")).collect::<Vec<_>>().join("; ")
    }

    /// A picture of TikTok's CDN (avatars, covers, stickers).
    pub async fn fetch_cdn(&self, url: &str) -> R<Vec<u8>> {
        // As tiktok.com's <img> loads it (Chrome's Accept, fetch metadata, order).
        let rb = self.http.get(url).headers(self.browser().headers());
        let r = crate::chrome_net::subresource(rb, url, "https://www.tiktok.com/", crate::chrome_net::Media::of(url)).send().await.map_err(err)?;
        if !r.status().is_success() {
            return Err(err(format!("TikTok's server answered {}", r.status())));
        }
        crate::chrome_net::body_capped(r, crate::chrome_net::MAX_MEDIA).await.map_err(err)
    }
}

impl crate::accounts::Account for Tt {
    fn slot(&self) -> u32 {
        self.slot
    }
    fn login_id(&self) -> Option<String> {
        self.me()
    }
    fn is_paired(&self) -> bool {
        self.paired()
    }
}

/// Links of TikTok's picture servers.
pub fn is_cdn(url: &str) -> bool {
    crate::cdn::on(url, &["tiktokcdn.com", "tiktokcdn-eu.com", "tiktokcdn-us.com", "ibyteimg.com", "byteimg.com"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_page_is_not_the_end_while_the_cursor_moves() {
        assert_eq!(older_cursor(90, 40, true, true).as_deref(), Some("40"));
        assert_eq!(older_cursor(90, 40, false, false).as_deref(), Some(""));
        assert_eq!(older_cursor(90, 90, true, true).as_deref(), Some(""), "leads nowhere");
        assert_eq!(older_cursor(90, 90, true, false), None);
    }

    #[test]
    fn read_indexes_hold_our_own() {
        let person = |user: u64, index: u64| {
            let mut p = Vec::new();
            pb::num(&mut p, 1, user);
            pb::num(&mut p, 3, index);
            p
        };
        let mut conv = Vec::new();
        pb::bytes(&mut conv, 1, b"0:1:111:222");
        pb::bytes(&mut conv, 3, &person(111, 7));
        pb::bytes(&mut conv, 3, &person(222, 5));
        let mut raw = Vec::new();
        pb::bytes(&mut raw, 1, &conv);
        assert_eq!(parse_read_indexes(&raw), vec![("0:1:111:222".into(), "111".into(), 7), ("0:1:111:222".into(), "222".into(), 5)]);
        assert!(parse_read_indexes(&[]).is_empty());
    }

    #[test]
    fn a_chats_sound_and_pin_both_ways() {
        // ConversationInfoV2: the ID at 1, the setting at 51 with mute at 6 and stick on top at 7.
        let mut setting = Vec::new();
        pb::num(&mut setting, 6, 1);
        pb::num(&mut setting, 7, 1);
        let mut conv = Vec::new();
        pb::bytes(&mut conv, 1, b"0:1:a:b");
        pb::bytes(&mut conv, 51, &setting);
        let c = parse_conv(&conv);
        assert!(c.muted && c.pinned);
        let st = chat_state(&c);
        assert_eq!((st.pinned, st.muted_until), (Some(true), Some(-1)));
        // Only what changes is sent: pinned, nothing of the sound.
        let b = setting_body("0:1:a:b", 7, 1, Some(false), None);
        let m = Msg::parse(&b);
        assert_eq!((m.str(1).as_str(), m.num(2), m.num(3)), ("0:1:a:b", 7, 1));
        assert!(m.0.iter().any(|(f, _)| *f == 4));
        assert!(!m.0.iter().any(|(f, _)| *f == 5));
    }

    #[test]
    fn protobuf_round_trip() {
        let mut b = Vec::new();
        pb::num(&mut b, 1, 7140299133920166918);
        pb::bytes(&mut b, 8, br#"{"aweType":0,"text":"Salut"}"#);
        pb::map_entry(&mut b, 9, "s:client_message_id", "abc");
        pb::num(&mut b, 6, 7);
        pb::num(&mut b, 10, 1_795_642_259_663);
        let m = parse_message(&b);
        assert_eq!(m.kind, 7);
        assert_eq!(m.ts, 1_795_642_259_663);
        assert_eq!(m.ext.get("s:client_message_id").map(String::as_str), Some("abc"));
        assert_eq!(content_of(&m).unwrap()["body"], "Salut");
    }

    #[test]
    fn a_shared_video_is_a_link_with_its_cover() {
        let m = Message {
            kind: 8,
            content: r#"{"aweType":8,"itemId":"7500000000000000001","content_title":"Un chat","content_name":"lea","cover_url":{"uri":"x","url_list":["https://p16.tiktokcdn-eu.com/c.jpg"]}}"#.into(),
            ..Default::default()
        };
        let c = content_of(&m).unwrap();
        assert_eq!(c["body"], "https://www.tiktok.com/@/video/7500000000000000001");
        assert_eq!(c["com.beeper.linkpreviews"][0]["og:image"], "https://p16.tiktokcdn-eu.com/c.jpg");
        assert_eq!(c["com.beeper.linkpreviews"][0]["og:title"], "Un chat");
    }

    fn image(urls: &[&str], w: u64, h: u64) -> Vec<u8> {
        let mut res = Vec::new();
        pb::num(&mut res, 1, w);
        pb::num(&mut res, 2, h);
        let mut im = Vec::new();
        pb::bytes(&mut im, 1, b"tos-alisg-i-0000/abc");
        for u in urls {
            pb::bytes(&mut im, 2, u.as_bytes());
        }
        pb::bytes(&mut im, 5, &res);
        im
    }

    #[test]
    fn a_sticker_of_the_tray_is_read_from_its_card() {
        // MessageBody { message_type 1805, content "", content_pb { sticker_card { sticker,
        // req_base { query_data { extra {"a:sticker_type": "2"} } } } } }.
        let mut extra = Vec::new();
        pb::map_entry(&mut extra, 2, "a:sticker_type", "2");
        let mut req = Vec::new();
        pb::bytes(&mut req, 1, &extra);
        let mut card = Vec::new();
        pb::bytes(&mut card, 1, &image(&["http://x", "https://p16-sticker.tiktokcdn.com/s.webp"], 240, 240));
        pb::bytes(&mut card, 11, b"sticker");
        pb::bytes(&mut card, 200, &req);
        let mut content = Vec::new();
        pb::bytes(&mut content, 7, &card);
        let mut b = Vec::new();
        pb::num(&mut b, 6, 1805);
        pb::bytes(&mut b, 8, b"");
        pb::bytes(&mut b, 20, &content);
        let c = content_of(&parse_message(&b)).unwrap();
        assert_eq!(c["type"], "m.sticker");
        assert_eq!(c["msgtype"], "m.image");
        assert_eq!(c["url"], "https://p16-sticker.tiktokcdn.com/s.webp");
        assert_eq!((c["info"]["w"].as_i64(), c["info"]["h"].as_i64()), (Some(240), Some(240)));
    }

    #[test]
    fn a_sticker_card_without_its_picture_shows_its_placeholder_or_says_so() {
        let mut fallback = Vec::new();
        pb::bytes(&mut fallback, 1, &image(&["https://p16-sticker.tiktokcdn.com/placeholder.png"], 0, 0));
        let mut card = Vec::new();
        pb::bytes(&mut card, 1, &image(&[], 0, 0));
        pb::bytes(&mut card, 3, &fallback);
        let mut content = Vec::new();
        pb::bytes(&mut content, 7, &card);
        let m = Message { kind: 1805, content_pb: content, ..Default::default() };
        let c = content_of(&m).unwrap();
        assert_eq!(c["url"], "https://p16-sticker.tiktokcdn.com/placeholder.png");
        assert!(c["info"].get("w").is_none());
        let bare = Message { kind: 1805, ..Default::default() };
        assert_eq!(content_of(&bare).unwrap()["msgtype"], "m.notice");
    }

    #[test]
    fn an_emoji_sticker_and_a_nudge_are_stickers() {
        let m = Message {
            kind: 5,
            content: r#"{"aweType":0,"url":{"uri":"x","url_list":["https://p16-im.tiktokcdn.com/e.gif"]},"width":180,"height":160,"display_name":"[happy]"}"#.into(),
            ..Default::default()
        };
        let c = content_of(&m).unwrap();
        assert_eq!(c["type"], "m.sticker");
        assert_eq!(c["url"], "https://p16-im.tiktokcdn.com/e.gif");
        assert_eq!(c["info"]["w"], 180);
        // A nudge (the chat's action bar) has no sticker_id: still a sticker, not a photo.
        let mut nudge = Message { kind: 5, content: r#"{"url":{"url_list":["https://p16-im.tiktokcdn.com/wave.webp"]},"width":112,"height":112}"#.into(), ..Default::default() };
        nudge.ext.insert("a:src".into(), "action_bar:nudge".into());
        assert_eq!(content_of(&nudge).unwrap()["type"], "m.sticker");
        // Without a picture it is left out.
        assert!(content_of(&Message { kind: 5, content: "{}".into(), ..Default::default() }).is_none());
    }

    #[test]
    fn a_hello_sticker_moves_when_it_can() {
        let m = Message {
            kind: 15,
            content: r#"{"stickers":[{"static_url":{"url_list":["https://p16.tiktokcdn.com/still.png"]},"animate_url":{"url_list":["https://p16.tiktokcdn.com/moving.webp"]}}]}"#.into(),
            ..Default::default()
        };
        assert_eq!(content_of(&m).unwrap()["url"], "https://p16.tiktokcdn.com/moving.webp");
        let still = Message { kind: 15, content: r#"{"stickers":[{"static_url":"https://p16.tiktokcdn.com/still.png"}]}"#.into(), ..Default::default() };
        assert_eq!(content_of(&still).unwrap()["url"], "https://p16.tiktokcdn.com/still.png");
    }

    #[test]
    fn a_chat_reads_its_people_and_read_mark() {
        let mut part = Vec::new();
        pb::num(&mut part, 1, 42);
        let mut people = Vec::new();
        pb::bytes(&mut people, 1, &part);
        let mut setting = Vec::new();
        pb::num(&mut setting, 5, 99);
        let mut b = Vec::new();
        pb::bytes(&mut b, 1, b"0:1:1:42");
        pb::num(&mut b, 2, 123);
        pb::num(&mut b, 3, 1);
        pb::bytes(&mut b, 6, &people);
        pb::bytes(&mut b, 51, &setting);
        let c = parse_conv(&b);
        assert_eq!((c.short, c.kind, c.read_index), (123, 1, 99));
        assert_eq!(c.people, vec!["42".to_string()]);
    }

    #[test]
    fn recalled_and_hidden_messages() {
        let mut m = Message::default();
        m.ext.insert("s:is_recalled".into(), "true".into());
        assert!(recalled(&m));
        let mut h = Message::default();
        h.ext.insert("s:invisible".into(), "[\"5\"]".into());
        assert!(hidden_for(&h, "5"));
        assert!(!hidden_for(&h, "6"));
    }

    #[test]
    fn tiktok_pictures_are_its_cdn() {
        assert!(is_cdn("https://p16-sign-va.tiktokcdn.com/a.jpeg?x=1"));
        assert!(is_cdn("https://p16-common-sign.tiktokcdn-eu.com/a.webp"));
        assert!(!is_cdn("https://example.com/a.jpg"));
    }
}

#[cfg(test)]
mod repair_tests {
    use super::*;

    #[test]
    fn stored_rows_from_older_versions_are_repaired() {
        struct Sink;
        impl crate::ChangeListener for Sink {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("omni-tt-repair-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Sink)).unwrap());
        let tt = Tt::new(inbox.clone(), 0);
        let (room, _) = inbox.room_for(NET, "1", "0:1:1:2", true, "x");
        inbox.add_message(NET, crate::inbox::NewMessage { room: &room, remote_id: "1", remote_sender: "2", mine: false, ts: 1, content: json!({ "msgtype": "m.notice", "body": "Ana liked a {{1}} you shared" }), status: "", live: false });
        inbox.add_message(NET, crate::inbox::NewMessage { room: &room, remote_id: "2", remote_sender: "", mine: true, ts: 2, content: json!({ "msgtype": "m.notice", "body": "Message not supported here yet: open TikTok to see it.", "com.omnichat.unsupported": true }), status: "", live: false });
        tt.repair_stored();
        // The IDs first: `event_of` takes the database lock that `db()` holds.
        let (first, second) = (inbox.event_of(&room, "1").unwrap(), inbox.event_of(&room, "2").unwrap());
        let body: String = inbox.db().query_row("SELECT json_extract(content, '$.body') FROM event WHERE event_id=?", [first], |r| r.get(0)).unwrap();
        assert_eq!(body, "Ana liked a post you shared");
        let hidden: i64 = inbox.db().query_row("SELECT COUNT(*) FROM hidden WHERE event_id=?", [second], |r| r.get(0)).unwrap();
        assert_eq!(hidden, 1);
    }

    /// The IM envelope names the browser the request's User-Agent names (a Linux Chrome, not
    /// an Android phone), and that browser stays the account's.
    #[test]
    fn the_envelope_names_the_accounts_browser() {
        struct Sink;
        impl crate::ChangeListener for Sink {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("omni-tt-envelope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Sink)).unwrap());
        let tt = Tt::new(inbox.clone(), 0);
        let s = Session { cookies: String::new(), device: "7000000000000000001".into() };
        let env = tt.envelope(&s, 2006, 2006, b"");
        let map: std::collections::HashMap<String, String> = Msg::parse(&env).map(15).into_iter().collect();
        let b = tt.browser();
        let ua = b.user_agent();
        assert_eq!(map["os"], "linux");
        assert_eq!(map["browser_platform"], "Linux x86_64");
        assert_eq!(format!("{}/{}", map["browser_name"], map["browser_version"]), ua);
        assert_eq!(map["browser_language"], crate::client_id::locale());
        assert_eq!(map["device_id"], s.device);
        assert_eq!(b.headers().get("user-agent").unwrap(), ua.as_str());
        assert_eq!(inbox.setting("tt.browser"), Some(b.encode()));
        assert_eq!(Msg::parse(&env).str(3), crate::client_id::TIKTOK_IM_SDK);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
