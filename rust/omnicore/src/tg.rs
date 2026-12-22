//! Telegram for the engine, as a regular client (MTProto) on grammers (MIT or Apache-2.0):
//! login with the phone number, chats, messages and files, into the inbox.
//!
//! The app's API ID and hash come from the build environment (TELEGRAM_API_ID,
//! TELEGRAM_API_HASH) or from the user's own (settings); they are never in the source.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use grammers_client::client::{LoginToken, PasswordToken};
use grammers_client::media::{Attribute, Media};
use grammers_client::message::{InputMessage, Message as TgMessage};
use grammers_client::peer::Peer;
use grammers_client::session::Session;
use grammers_client::session::types::{PeerId, PeerKind, PeerRef};
use grammers_client::tl;
use grammers_client::update::Update;
use grammers_client::{Client, SenderPool, SignInError};
use grammers_mtsender::UpdatesConfiguration;
use serde_json::{Value, json};

use crate::engine::EngineError;
use crate::inbox::{Inbox, ME, NewMessage, now_ms};
use crate::tg_format::{self, Ent, Kind};
use crate::tg_session::FileSession;

/// Waits between failed connections to a data centre.
pub(crate) mod backoff;
mod call;
/// Groups, topics, polls, blocking, deleting chats, timers.
pub(crate) mod groups;
mod read_sync;
/// Muted, pinned and archived, both ways (chat_state.rs).
mod chat_state;
/// Connections the server no longer knows as initialised (CONNECTION_NOT_INITED).
mod reinit;
/// A sticker's whole pack, for the sticker picker.
mod stickers;
/// Stickers, voice waveforms and photos sent as Telegram's apps send them.
mod send_media;
/// Why Telegram refused a message, in plain words.
mod send_error;
/// Service messages as the chat's system lines.
mod service;
/// Finding people: phone numbers, IDs, usernames, contacts, search.
mod people;
use send_error::send_err;
/// Stories posted on the user's own profile.
pub(crate) mod story;
/// The sound of calls (tgcalls InstanceV2Impl: signalling, ICE, DTLS-SRTP, Opus).
mod voip;
pub(crate) use call::{call_account, call_audio, is_call};

pub const NET: &str = "telegram";

/// View once, as Telegram's apps mark it: the largest time to live a media can have.
const VIEW_ONCE_TTL: i32 = 0x7FFF_FFFF;

/// The chat of a forum topic: "<group>/<topic>". The General topic (1) is the group's own chat.
pub(crate) fn topic_portal(chat: &str, topic: i32) -> String {
    if topic <= 1 { chat.to_string() } else { format!("{chat}/{topic}") }
}

/// A chat's Telegram ID and, for a forum topic, the topic.
pub(crate) fn split_portal(portal: &str) -> (&str, Option<i32>) {
    match portal.split_once('/') {
        Some((chat, topic)) => (chat, topic.parse().ok().filter(|t| *t > 1)),
        None => (portal, None),
    }
}

/// Where a message sits in a forum (its topic) and what it answers, from its reply header: in a
/// topic, a message that answers nothing still names the topic's first message.
fn topic_and_reply(m: &TgMessage) -> (Option<i32>, Option<i32>) {
    if let tl::enums::Message::Service(x) = &m.raw
        && matches!(x.action, tl::enums::MessageAction::TopicCreate(_)) {
            return (Some(x.id), None);
        }
    let header = match &m.raw {
        tl::enums::Message::Message(x) => x.reply_to.as_ref(),
        tl::enums::Message::Service(x) => x.reply_to.as_ref(),
        _ => None,
    };
    match header {
        Some(tl::enums::MessageReplyHeader::Header(h)) if h.forum_topic => match h.reply_to_top_id {
            Some(top) => (Some(top), h.reply_to_msg_id),
            None => (Some(h.reply_to_msg_id.unwrap_or(1)), None),
        },
        Some(tl::enums::MessageReplyHeader::Header(h)) => (None, h.reply_to_msg_id),
        _ => (None, None),
    }
}

/// Telegram's entities as the app's formatting (the ones it shows; mentions, hashtags and
/// plain links found by Telegram stay text).
fn ents_of(list: &[tl::enums::MessageEntity]) -> Vec<Ent> {
    use tl::enums::MessageEntity as E;
    list.iter()
        .filter_map(|e| {
            let (kind, o, l) = match e {
                E::Bold(x) => (Kind::Bold, x.offset, x.length),
                E::Italic(x) => (Kind::Italic, x.offset, x.length),
                E::Underline(x) => (Kind::Underline, x.offset, x.length),
                E::Strike(x) => (Kind::Strike, x.offset, x.length),
                E::Code(x) => (Kind::Code, x.offset, x.length),
                E::Pre(x) => (Kind::Pre, x.offset, x.length),
                E::Spoiler(x) => (Kind::Spoiler, x.offset, x.length),
                E::Blockquote(x) => (Kind::Blockquote, x.offset, x.length),
                E::TextUrl(x) => (Kind::Link(x.url.clone()), x.offset, x.length),
                _ => return None,
            };
            (o >= 0 && l > 0).then_some(Ent { kind, offset: o as usize, length: l as usize })
        })
        .collect()
}

/// The app's formatting as Telegram's entities.
fn tl_ents(list: &[Ent]) -> Vec<tl::enums::MessageEntity> {
    list.iter()
        .map(|e| {
            let (offset, length) = (e.offset as i32, e.length as i32);
            match &e.kind {
                Kind::Bold => tl::types::MessageEntityBold { offset, length }.into(),
                Kind::Italic => tl::types::MessageEntityItalic { offset, length }.into(),
                Kind::Underline => tl::types::MessageEntityUnderline { offset, length }.into(),
                Kind::Strike => tl::types::MessageEntityStrike { offset, length }.into(),
                Kind::Code => tl::types::MessageEntityCode { offset, length }.into(),
                Kind::Pre => tl::types::MessageEntityPre { offset, length, language: String::new() }.into(),
                Kind::Spoiler => tl::types::MessageEntitySpoiler { offset, length }.into(),
                Kind::Blockquote => tl::types::MessageEntityBlockquote { collapsed: false, offset, length }.into(),
                Kind::Link(url) => tl::types::MessageEntityTextUrl { offset, length, url: url.clone() }.into(),
            }
        })
        .collect()
}

/// Adds the formatted body to a content whose text has formatting.
fn add_format(c: &mut Value, text: &str, entities: Option<&Vec<tl::enums::MessageEntity>>) {
    let Some(list) = entities else { return };
    if let Some(html) = tg_format::to_html(text, &ents_of(list)) {
        c["format"] = json!("org.matrix.custom.html");
        c["formatted_body"] = json!(html);
    }
}

/// A random ID for a request Telegram must see once.
pub(crate) fn random_id() -> i64 {
    let mut b = [0u8; 8];
    if getrandom::getrandom(&mut b).is_err() {
        return fallback_random() as i64;
    }
    i64::from_le_bytes(b)
}

/// Different on each call even if the system's randomness fails (never seen on Android):
/// the time in nanoseconds, a counter, mixed. For IDs only, never for keys.
pub(crate) fn fallback_random() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut x = t ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^ (x >> 33)
}

/// What a message answers (`msg`) and, inside a forum topic other than General, the topic.
pub(crate) fn reply_to(msg: i32, top: Option<i32>) -> tl::enums::InputReplyTo {
    tl::types::InputReplyToMessage {
        reply_to_msg_id: msg, top_msg_id: top, reply_to_peer_id: None, quote_text: None, quote_entities: None, quote_offset: None,
        monoforum_peer_id: None, todo_item_id: None, poll_option: None, quote_rich: None,
    }
    .into()
}

/// The ID of the message just sent, from Telegram's answer.
pub(crate) fn sent_id(updates: &tl::enums::Updates, random_id: i64) -> Option<i32> {
    use tl::enums::{Update as U, Updates as Us};
    let list = match updates {
        Us::UpdateShortSentMessage(s) => return Some(s.id),
        Us::Updates(u) => &u.updates,
        Us::Combined(u) => &u.updates,
        Us::UpdateShort(u) => std::slice::from_ref(&u.update),
        _ => return None,
    };
    list.iter().find_map(|u| match u {
        U::MessageId(m) if m.random_id == random_id => Some(m.id),
        _ => None,
    })
    .or_else(|| list.iter().find_map(|u| match u {
        U::NewMessage(m) => Some(m.message.id()),
        U::NewChannelMessage(m) => Some(m.message.id()),
        _ => None,
    }))
}

/// The chats an answer of Telegram names (a group just created…), as Bot API IDs.
pub(crate) fn chats_of(updates: &tl::enums::Updates) -> Vec<String> {
    let chats = match updates {
        tl::enums::Updates::Updates(u) => &u.chats,
        tl::enums::Updates::Combined(u) => &u.chats,
        _ => return vec![],
    };
    chats
        .iter()
        .filter_map(|c| match c {
            tl::enums::Chat::Chat(c) => Some(format!("-{}", c.id)),
            tl::enums::Chat::Channel(c) => Some(groups::channel_remote(c.id)),
            _ => None,
        })
        .collect()
}

fn text_of(t: &tl::enums::TextWithEntities) -> String {
    let tl::enums::TextWithEntities::Entities(t) = t;
    t.text.clone()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A poll as the app reads it (Matrix's poll format, answers numbered from 0), with Telegram's
/// own part: its ID, the answers' option bytes and the tally Telegram keeps.
pub(crate) fn poll_content(poll: &tl::types::Poll, results: &tl::types::PollResults) -> Value {
    let question = text_of(&poll.question);
    let mut answers = vec![];
    let mut options = vec![];
    for a in &poll.answers {
        if let tl::enums::PollAnswer::Answer(a) = a {
            answers.push(text_of(&a.text));
            options.push(hex(&a.option));
        }
    }
    let max = if poll.multiple_choice { answers.len().max(1) as u32 } else { 1 };
    let mut c = crate::wa::poll_content(&question, &answers, max);
    c["com.omnichat.tg_poll"] = json!({
        "id": poll.id.to_string(), "options": options, "closed": poll.closed, "quiz": poll.quiz, "public": poll.public_voters,
    });
    merge_results(&mut c, results);
    c
}

/// Telegram's tally into a poll's content. A "min" tally says nothing of the user's own answer:
/// the one known stays.
fn merge_results(c: &mut Value, r: &tl::types::PollResults) {
    let options: Vec<String> = c["com.omnichat.tg_poll"]["options"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    let p = &mut c["com.omnichat.tg_poll"];
    if let Some(n) = r.total_voters {
        p["voters"] = json!(n);
    }
    let Some(list) = &r.results else { return };
    let mut counts = serde_json::Map::new();
    let mut mine = vec![];
    let mut correct = vec![];
    // The latest voters of each answer (public polls): who they are, by the app's IDs.
    let mut recent = serde_json::Map::new();
    for v in list {
        let tl::enums::PollAnswerVoters::Voters(v) = v;
        let Some(i) = options.iter().position(|o| *o == hex(&v.option)) else { continue };
        if let Some(peers) = v.recent_voters.as_ref().filter(|p| !p.is_empty()) {
            let ids: Vec<String> = peers.iter().map(|p| Inbox::user_id(NET, &remote_id(PeerId::from(p.clone())))).collect();
            recent.insert(i.to_string(), json!(ids));
        }
        counts.insert(i.to_string(), json!(v.voters.unwrap_or(0)));
        if v.chosen {
            mine.push(i.to_string());
        }
        if v.correct {
            correct.push(i.to_string());
        }
    }
    p["counts"] = Value::Object(counts);
    if !recent.is_empty() {
        p["recent"] = Value::Object(recent);
    }
    if !r.min {
        p["mine"] = json!(mine);
    }
    if !correct.is_empty() {
        p["correct"] = json!(correct);
    }
}

fn geo_uri(g: &tl::enums::GeoPoint) -> Option<String> {
    match g {
        tl::enums::GeoPoint::Point(p) => Some(format!("geo:{},{}", p.lat, p.long)),
        tl::enums::GeoPoint::Empty => None,
    }
}

/// A short card the app can read: the body says it all; `com.omnichat.card` holds its parts.
fn card(kind: &str, title: &str, subtitle: &str) -> Value {
    let body = if subtitle.is_empty() { title.to_string() } else { format!("{title}\n{subtitle}") };
    json!({ "msgtype": "m.text", "body": body, "com.omnichat.card": { "kind": kind, "title": title, "subtitle": subtitle } })
}

/// The media the app shows as a card (or a poll) rather than as a file; None for the others.
fn media_card(media: &tl::enums::MessageMedia, text: &str) -> Option<Value> {
    use tl::enums::MessageMedia as M;
    Some(match media {
        M::Contact(c) => {
            let name = format!("{} {}", c.first_name, c.last_name).trim().to_string();
            let mut v = card("contact", &format!("👤 {}", if name.is_empty() { "Contact" } else { &name }), &c.phone_number);
            if c.user_id != 0 {
                v["com.omnichat.card"]["user_id"] = json!(Inbox::user_id(NET, &c.user_id.to_string()));
            }
            v
        }
        M::Venue(v) => {
            let body = [v.title.as_str(), v.address.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ");
            let mut c = json!({ "msgtype": "m.location", "body": if body.is_empty() { "Location".to_string() } else { body } });
            c["geo_uri"] = json!(geo_uri(&v.geo)?);
            c["com.omnichat.card"] = json!({ "kind": "venue", "title": v.title, "subtitle": v.address });
            c
        }
        M::GeoLive(g) => {
            let mut c = json!({ "msgtype": "m.location", "body": "Live location" });
            c["geo_uri"] = json!(geo_uri(&g.geo)?);
            c["com.omnichat.card"] = json!({ "kind": "live_location", "period_s": g.period });
            c
        }
        M::Dice(d) => card("dice", &format!("{} {}", d.emoticon, d.value), ""),
        M::Game(g) => {
            let tl::enums::Game::Game(g) = &g.game;
            card("game", &format!("🎮 {}", g.title), &g.description)
        }
        M::Story(_) => {
            let mut c = card("story", "📖 Story", "");
            crate::said::mark_then(&mut c, "📖 Story", &[], &if text.is_empty() { String::new() } else { format!("\n{text}") });
            c
        }
        M::Poll(p) => {
            let (tl::enums::Poll::Poll(poll), tl::enums::PollResults::Results(results)) = (&p.poll, &p.results);
            poll_content(poll, results)
        }
        M::ToDo(t) => {
            let tl::enums::TodoList::List(list) = &t.todo;
            let items: Vec<String> = list.list.iter().map(|i| {
                let tl::enums::TodoItem::Item(i) = i;
                format!("☐ {}", text_of(&i.title))
            }).collect();
            card("todo", &format!("☑️ {}", text_of(&list.title)), &items.join("\n"))
        }
        M::Giveaway(g) => {
            let prize = g.prize_description.as_deref().unwrap_or("");
            let mut c = card("giveaway", "🎁 Giveaway", prize);
            crate::said::mark_then(&mut c, "🎁 Giveaway", &[], &if prize.is_empty() { String::new() } else { format!("\n{prize}") });
            c
        }
        M::GiveawayResults(_) => {
            let mut c = card("giveaway", "🎁 Giveaway results", "");
            crate::said::mark(&mut c, "🎁 Giveaway results", &[]);
            c
        }
        M::Invoice(i) => card("invoice", &format!("🧾 {}", i.title), &i.description),
        _ => return None,
    })
}

/// A reaction as the app shows it (custom emoji have no character: left out).
fn reaction_key(r: &tl::enums::Reaction) -> Option<String> {
    match r {
        tl::enums::Reaction::Emoji(e) => Some(e.emoticon.clone()),
        tl::enums::Reaction::Paid => Some("⭐".into()),
        _ => None,
    }
}

type R<T> = Result<T, EngineError>;

/// Errors that say the session is already over on Telegram's side.
fn signed_out_already(e: &grammers_client::InvocationError) -> bool {
    matches!(e, grammers_client::InvocationError::Rpc(r) if r.code == 401)
}

fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::msg(e.to_string())
}

/// A login error as a sentence, not Telegram's RPC code.
fn login_err(e: impl std::fmt::Display) -> EngineError {
    let s = e.to_string();
    let says = |code: &str| s.contains(code);
    if says("PHONE_NUMBER_INVALID") {
        err("Enter the full number, with its country code.")
    } else if says("PHONE_NUMBER_BANNED") {
        err("Telegram has banned this number.")
    } else if says("FLOOD") {
        err("Too many tries. Wait a while, then try again.")
    } else if says("PHONE_CODE_EXPIRED") {
        err("This code has expired. Start again to get a new one.")
    } else if says("PHONE_CODE_INVALID") {
        err("wrong code")
    } else if says("PASSWORD_HASH_INVALID") {
        err("wrong password")
    } else {
        err(s)
    }
}

/// What the login waits for next.
pub enum Step {
    Code,
    Password(String),
    Done,
}

#[derive(Default)]
struct Inner {
    client: Option<Client>,
    session: Option<Arc<FileSession>>,
    login: Option<Arc<LoginToken>>,
    password: Option<PasswordToken>,
    connected: bool,
    error: String,
    /// The connection's retry policy (to mark login steps, see reinit.rs).
    policy: Option<Arc<reinit::Slot>>,
}

#[derive(Clone)]
pub struct Tg {
    inbox: Arc<Inbox>,
    dir: PathBuf,
    /// The account's slot (several Telegram accounts: see accounts.rs).
    slot: u32,
    inner: Arc<Mutex<Inner>>,
    /// Held while a connection starts: two callers at once must not each start one on the
    /// same session file.
    starting: Arc<Mutex<()>>,
    /// DCs that failed to connect lately, left alone for a while (backoff.rs).
    dials: Arc<backoff::DialBackoff>,
}

impl Tg {
    pub fn new(inbox: Arc<Inbox>, dir: PathBuf, slot: u32) -> Self {
        Self { inbox, dir, slot, inner: Arc::new(Mutex::new(Inner::default())), starting: Arc::default(), dials: Arc::default() }
    }

    /// This account's setting key ("tg.me", "tg#2.me").
    pub(crate) fn skey(&self, name: &str) -> String {
        crate::accounts::slot_key("tg", self.slot, name)
    }

    fn session_path(&self) -> PathBuf {
        self.dir.join(crate::accounts::slot_file("telegram.session", "json", self.slot))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The API ID and hash: the user's own, else the build's.
    fn api(&self) -> Option<(i32, String)> {
        let id = self.inbox.setting("tg.api_id").filter(|s| !s.is_empty());
        let hash = self.inbox.setting("tg.api_hash").filter(|s| !s.is_empty());
        if let (Some(id), Some(hash)) = (id, hash) {
            return Some((id.parse().ok()?, hash));
        }
        Some((option_env!("TELEGRAM_API_ID")?.parse().ok()?, option_env!("TELEGRAM_API_HASH")?.to_string()))
    }

    pub fn available(&self) -> bool {
        self.api().is_some()
    }

    pub fn paired(&self) -> bool {
        self.inbox.setting(&self.skey("me")).is_some_and(|m| !m.is_empty()) || self.session_path().exists() && self.inbox.setting(&self.skey("me")).is_none()
    }

    pub fn me(&self) -> Option<String> {
        self.inbox.setting(&self.skey("me")).filter(|m| !m.is_empty())
    }

    pub fn my_name(&self) -> String {
        self.inbox.setting(&self.skey("name")).unwrap_or_default()
    }

    pub fn bridge_state(&self) -> &'static str {
        let i = self.lock();
        if i.connected {
            "CONNECTED"
        } else if !i.error.is_empty() {
            "TRANSIENT_DISCONNECT"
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

    fn client(&self) -> R<Client> {
        self.lock().client.clone().ok_or_else(|| err("Telegram is not connected"))
    }

    /// Starts the connection (once); returns the client.
    fn start(&self) -> R<Client> {
        let _one = self.starting.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(c) = self.client() {
            return Ok(c);
        }
        // Turned off in Mosaik: nothing (a picture, a media file) opens the connection again
        // behind the user's back. A new login still can.
        let paused = self.inbox.setting("paused").is_some_and(|s| s.contains("\"telegram\""));
        if paused && self.me().is_some() {
            return Err(err("Telegram is turned off in Mosaik"));
        }
        let (api_id, _) = self.api().ok_or_else(|| err("this build has no Telegram API ID: add yours in Settings → Accounts"))?;
        let session = Arc::new(FileSession::open(self.session_path()));
        let mut params = crate::client_id::telegram_params();
        let reinit = reinit::wrap(&mut params);
        let SenderPool { runner, updates, handle } = SenderPool::with_configuration(Arc::clone(&session), api_id, params);
        // Held by the update loop, which lives as long as the connection.
        let pool = Arc::new(handle.clone());
        reinit.attach(&pool);
        let client = Client::new(handle);
        tokio::spawn(runner.run());
        let saver = Arc::clone(&session);
        let owner = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                // Logged out (or started again): this session is no longer the account's, and
                // saving it would write the cleared session back to its file.
                let current = owner.lock().session.as_ref().is_some_and(|s| Arc::ptr_eq(s, &saver));
                if !current {
                    break;
                }
                saver.save();
            }
        });
        {
            let mut i = self.lock();
            i.client = Some(client.clone());
            i.session = Some(Arc::clone(&session));
            i.policy = Some(reinit);
        }
        let me = self.clone();
        let c = client.clone();
        tokio::spawn(async move {
            let _pool = pool;
            me.receive(c, updates, session).await
        });
        Ok(client)
    }

    /// Connects the saved session and loads the chats.
    pub async fn connect(&self) -> R<()> {
        let client = self.start()?;
        let ok = client.is_authorized().await.map_err(err)?;
        if !ok {
            self.lock().error = "logged out".into();
            self.inbox.set_setting(&self.skey("me"), "");
            self.changed();
            return Err(err("Telegram logged this phone out"));
        }
        {
            let mut i = self.lock();
            i.connected = true;
            i.error.clear();
        }
        if self.me().is_none()
            && let Ok(me) = client.get_me().await {
                self.inbox.set_setting(&self.skey("me"), &remote_id(me.id()));
                self.inbox.set_setting(&self.skey("name"), me.full_name().as_str());
            }
        self.changed();
        self.load_dialogs(&client).await;
        Ok(())
    }

    /// The phone changed networks. grammers only notices a dead connection at its next
    /// request, so updates could stop for up to 15 min while it still says connected: the old
    /// client is closed and a new one opened from the saved session (updates missed meanwhile
    /// are caught up). Tried again with growing waits while the new network isn't usable yet.
    pub async fn restart(&self) {
        let old = {
            let mut i = self.lock();
            let Some(s) = i.session.take() else { return };
            s.save();
            i.client.take()
        };
        if let Some(c) = old {
            c.disconnect();
        }
        for wait in [0u64, 2, 5, 10, 30, 60, 120, 300] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let client = match self.start() {
                Ok(c) => c,
                Err(e) => {
                    log::warn!("telegram restart: {e}");
                    return;
                }
            };
            match client.is_authorized().await {
                Ok(true) => {
                    {
                        let mut i = self.lock();
                        i.connected = true;
                        i.error.clear();
                    }
                    self.changed();
                    return;
                }
                Ok(false) => {
                    self.lock().error = "logged out".into();
                    self.inbox.set_setting(&self.skey("me"), "");
                    self.changed();
                    return;
                }
                Err(e) => {
                    log::warn!("telegram restart: {e}");
                    {
                        let mut i = self.lock();
                        i.connected = false;
                        i.error = e.to_string();
                    }
                    self.changed();
                }
            }
        }
    }

    /// Whether a connection was started (it may be down right now).
    pub fn has_client(&self) -> bool {
        self.lock().client.is_some()
    }

    pub fn is_connected(&self) -> bool {
        self.lock().connected
    }

    /// Closes the connection (the account turned off, the app stopping): its client and its
    /// updates stop, so nothing more arrives or is notified. The session stays saved; the next
    /// `connect` opens it again.
    pub fn disconnect(&self) {
        let (session, client) = {
            let mut i = self.lock();
            i.connected = false;
            (i.session.take(), i.client.take())
        };
        if let Some(s) = session {
            s.save();
        }
        if let Some(c) = client {
            c.disconnect();
        }
        self.changed();
    }

    /// Held during a login step: a FLOOD_WAIT then fails at once ("too many tries").
    fn login_step(&self) -> Option<reinit::LoginGuard> {
        self.lock().policy.as_ref().map(|p| p.login())
    }

    pub async fn login_phone(&self, phone: &str) -> R<Step> {
        let client = self.start()?;
        let _login = self.login_step();
        let (_, hash) = self.api().ok_or_else(|| err("no Telegram API ID"))?;
        let token = client.request_login_code(phone, &hash).await.map_err(login_err)?;
        self.lock().login = Some(Arc::new(token));
        Ok(Step::Code)
    }

    pub async fn login_code(&self, code: &str) -> R<Step> {
        let client = self.client()?;
        let token = self.lock().login.clone().ok_or_else(|| err("no code was asked for"))?;
        let signed = {
            let _login = self.login_step();
            client.sign_in(&token, code.trim()).await
        };
        match signed {
            Ok(_) => self.logged_in(&client).await,
            Err(SignInError::PasswordRequired(p)) => {
                let hint = p.hint().unwrap_or("").to_string();
                self.lock().password = Some(p);
                Ok(Step::Password(hint))
            }
            Err(SignInError::InvalidCode) => Err(err("wrong code")),
            Err(SignInError::SignUpRequired) => Err(err("this number has no Telegram account")),
            Err(e) => Err(login_err(e)),
        }
    }

    pub async fn login_password(&self, password: &str) -> R<Step> {
        let client = self.client()?;
        let token = self.lock().password.take().ok_or_else(|| err("no password was asked for"))?;
        let checked = {
            let _login = self.login_step();
            client.check_password(token, password.as_bytes()).await
        };
        match checked {
            Ok(_) => self.logged_in(&client).await,
            Err(SignInError::InvalidPassword(p)) => {
                self.lock().password = Some(p);
                Err(err("wrong password"))
            }
            Err(e) => Err(login_err(e)),
        }
    }

    /// Whether a login here waits for the account's password (kept in memory only).
    pub(crate) fn asks_password(&self) -> bool {
        self.lock().password.is_some()
    }

    // ---- QR login with the paired phone (link/) ----
    //
    // Telegram's own "log in by QR code": this device asks for a login token
    // (`auth.exportLoginToken`), the phone, already logged in, accepts it
    // (`auth.acceptLoginToken`), and this device asks again to get its own authorization. The
    // session key is never copied: one key used from two places gets AUTH_KEY_DUPLICATED.

    /// This device's side: a login token for the phone to accept (valid about 30 s).
    pub async fn qr_token(&self) -> R<Vec<u8>> {
        let client = self.start()?;
        let (api_id, api_hash) = self.api().ok_or_else(|| err("this build has no Telegram API ID"))?;
        match client.invoke(&tl::functions::auth::ExportLoginToken { api_id, api_hash, except_ids: vec![] }).await.map_err(err)? {
            tl::enums::auth::LoginToken::Token(t) => Ok(t.token),
            _ => Err(err("Telegram answered the QR login unexpectedly")),
        }
    }

    /// Once the phone accepted the token: this device's own login (or its 2FA password).
    pub async fn qr_finish(&self) -> R<Step> {
        let client = self.client()?;
        let (api_id, api_hash) = self.api().ok_or_else(|| err("this build has no Telegram API ID"))?;
        for _ in 0..15 {
            let r = client.invoke(&tl::functions::auth::ExportLoginToken { api_id, api_hash: api_hash.clone(), except_ids: vec![] }).await;
            let r = match r {
                // The account is on another data centre: log in there with the token it gave.
                Ok(tl::enums::auth::LoginToken::MigrateTo(m)) => {
                    let session = self.lock().session.clone().ok_or_else(|| err("Telegram is not started"))?;
                    session.set_home_dc_id(m.dc_id).await.map_err(err)?;
                    client.invoke(&tl::functions::auth::ImportLoginToken { token: m.token }).await
                }
                r => r,
            };
            match r {
                Ok(tl::enums::auth::LoginToken::Success(_)) => return self.qr_logged_in(&client).await,
                Ok(_) => tokio::time::sleep(Duration::from_secs(1)).await,
                Err(grammers_client::InvocationError::Rpc(e)) if e.name == "SESSION_PASSWORD_NEEDED" => {
                    let tl::enums::account::Password::Password(pw) = client.invoke(&tl::functions::account::GetPassword {}).await.map_err(err)?;
                    let token = PasswordToken::new(pw);
                    let hint = token.hint().unwrap_or("").to_string();
                    self.lock().password = Some(token);
                    return Ok(Step::Password(hint));
                }
                Err(e) => return Err(err(e)),
            }
        }
        Err(err("the phone did not accept the Telegram login in time"))
    }

    /// The QR login is done: starts again from the saved session, as after a restart, so the
    /// client knows its account and update state the usual way.
    async fn qr_logged_in(&self, client: &Client) -> R<Step> {
        {
            let mut i = self.lock();
            i.login = None;
            i.password = None;
            if let Some(s) = i.session.take() {
                s.save();
            }
            i.client = None;
            i.connected = false;
        }
        client.disconnect();
        self.connect().await?;
        Ok(Step::Done)
    }

    /// The phone's side: lets a new device in with its login token. Returns the new
    /// authorization's hash (to end it later, when the device is removed).
    pub async fn accept_login_token(&self, token: &[u8]) -> R<i64> {
        let client = self.client()?;
        match client.invoke(&tl::functions::auth::AcceptLoginToken { token: token.to_vec() }).await.map_err(err)? {
            tl::enums::Authorization::Authorization(a) => Ok(a.hash),
        }
    }

    /// Ends another device's authorization (its hash from `accept_login_token`).
    pub async fn end_authorization(&self, hash: i64) -> R<()> {
        let client = self.client()?;
        client.invoke(&tl::functions::account::ResetAuthorization { hash }).await.map_err(err)?;
        Ok(())
    }

    async fn logged_in(&self, client: &Client) -> R<Step> {
        {
            let mut i = self.lock();
            i.login = None;
            i.password = None;
            if let Some(s) = &i.session {
                s.save();
            }
            i.connected = true;
            i.error.clear();
        }
        if let Ok(me) = client.get_me().await {
            let id = remote_id(me.id());
            self.inbox.set_setting(&self.skey("me"), &id);
            self.inbox.set_setting(&self.skey("name"), me.full_name().as_str());
        }
        self.changed();
        let me = self.clone();
        let c = client.clone();
        tokio::spawn(async move { me.load_dialogs(&c).await });
        Ok(Step::Done)
    }

    /// Logs out: Telegram ends this session first, then its key is forgotten here. When
    /// Telegram can't be told (offline…), the key stays and the error says so, so the session
    /// never stays open on Telegram's side with no way left to end it from here.
    pub async fn logout(&self) -> R<()> {
        // Without an API ID (none in this build, the user's own removed) Telegram can't be
        // reached at all: the key is only forgotten here.
        let reachable = self.available() && (self.session_path().exists() || self.client().is_ok());
        let signed_out = if reachable { self.sign_out().await } else { Ok(()) };
        if let Err(e) = signed_out {
            log::warn!("telegram logout: {e}");
            return Err(err("Couldn't log out of Telegram. Check the connection and try again."));
        }
        let (session, client) = {
            let mut i = self.lock();
            i.connected = false;
            (i.session.take(), i.client.take())
        };
        match session {
            Some(s) => s.clear(),
            None => {
                let _ = std::fs::remove_file(self.session_path());
            }
        }
        if let Some(c) = client {
            c.disconnect();
        }
        self.inbox.set_setting(&self.skey("me"), "");
        self.changed();
        Ok(())
    }

    /// Ends this session on Telegram's side (connecting first if needed), with a few tries.
    /// A session Telegram no longer knows counts as ended.
    async fn sign_out(&self) -> Result<(), String> {
        let mut last = String::new();
        for wait in [0u64, 2] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let client = match self.start() {
                Ok(c) => c,
                Err(e) => {
                    last = e.to_string();
                    continue;
                }
            };
            let r = tokio::time::timeout(Duration::from_secs(10), async {
                if !client.is_authorized().await? {
                    return Ok(());
                }
                client.sign_out().await.map(drop)
            })
            .await;
            match r {
                Ok(Ok(())) => return Ok(()),
                Ok(Err(e)) if signed_out_already(&e) => return Ok(()),
                Ok(Err(e)) => last = e.to_string(),
                Err(_) => last = "timed out".into(),
            }
        }
        Err(last)
    }

    // ---- Receiving ----

    async fn load_dialogs(&self, client: &Client) {
        let mut dialogs = client.iter_dialogs();
        let mut n = 0;
        let mut peers = vec![];
        let mut forums = vec![];
        while let Ok(Some(d)) = dialogs.next().await {
            let room = self.room(d.peer());
            if let Some(m) = d.last_message.as_ref() {
                self.store(&room, m, false);
            }
            // Telegram's own unread and mention counts, after the last message is in (storing
            // it touches the count, and a count of 0 clears the mentions). Only when something
            // came after what was read here: read here without telling Telegram (ghost mode),
            // a chat stays read.
            if let grammers_client::tl::enums::Dialog::Dialog(ref raw) = d.raw {
                let mentions = raw.unread_mentions_count.max(0) as i64;
                let unread = (raw.unread_count.max(0) as i64).max(mentions);
                // "Marked as unread" on a device, or no longer; pinned, muted, in the main list
                // (not archived), as Telegram has them.
                self.inbox.marked_unread_elsewhere(&room, raw.unread_mark);
                self.inbox.chat_state_from_network(&room, &chat_state::NetChatState { unread_mark: None, ..chat_state::dialog_state(raw) }, false);
                let changed = if unread == 0 {
                    // Read there: read here too, up to the last message.
                    self.inbox.unread_from_network(&room, 0, Some(0));
                    Ok(0)
                } else {
                    self.inbox.db().execute(
                        "UPDATE room SET unread=?1, mentions=?2 WHERE room_id=?3 AND marked_unread=0 AND last_ts > read_upto_ts AND (unread<>?1 OR mentions<>?2)",
                        rusqlite::params![unread, mentions, room],
                    )
                }
                .unwrap_or(0);
                if changed > 0 {
                    self.inbox.emit("room", &room, "", NET, None);
                }
            }
            if let Peer::Group(g) = d.peer()
                && matches!(&g.raw, tl::enums::Chat::Channel(c) if c.forum) {
                    forums.push(remote_id(g.id()));
                }
            peers.push((room, d.peer().clone()));
            n += 1;
            if n >= 300 {
                break;
            }
        }
        // The archive (folder 1), listed on its own.
        self.load_archive(client).await;
        // Forums: their topics, each a chat under the group.
        for chat in forums {
            self.load_topics(&chat, None).await;
        }
        // Then the chats' pictures, newest chats first.
        for (room, peer) in peers {
            if self.client().is_err() {
                return;
            }
            self.picture(client, &room, &peer).await;
        }
    }

    /// A forum's topics (`only`: these ones; else the latest 100), each a chat under the group,
    /// with their last message and Telegram's unread count.
    pub(crate) async fn load_topics(&self, chat: &str, only: Option<Vec<i32>>) {
        let (Ok(client), Ok(peer)) = (self.client(), self.peer(chat).await) else { return };
        let Some(group_room) = self.room_of_remote(chat) else { return };
        let res = match only {
            Some(topics) => client.invoke(&tl::functions::messages::GetForumTopicsById { peer: (&peer).into(), topics }).await,
            None => {
                client
                    .invoke(&tl::functions::messages::GetForumTopics { peer: (&peer).into(), q: None, icon_emoji_id: None, closed: None, offset_date: 0, offset_id: 0, offset_topic: 0, limit: 100 })
                    .await
            }
        };
        let tl::enums::messages::ForumTopics::Topics(list) = match res {
            Ok(r) => r,
            Err(e) => {
                log::debug!("telegram topics of {chat}: {e}");
                return;
            }
        };
        let mut tops = vec![];
        for t in &list.topics {
            let tl::enums::ForumTopic::Topic(t) = t else { continue };
            if t.id <= 1 {
                continue;
            }
            let room = self.topic_room(&group_room, t.id, Some(&t.title));
            tops.push(t.top_message);
            let unread = t.unread_count.max(0) as i64;
            let mentions = t.unread_mentions_count.max(0) as i64;
            if self.inbox.db().execute("UPDATE room SET unread=?1, mentions=?2 WHERE room_id=?3 AND marked_unread=0 AND (unread<>?1 OR mentions<>?2)", rusqlite::params![unread, mentions, room]).unwrap_or(0) > 0 {
                self.inbox.emit("room", &room, "", NET, None);
            }
        }
        if tops.is_empty() {
            return;
        }
        if let Ok(found) = client.get_messages_by_id(peer, &tops).await {
            for m in found.into_iter().flatten() {
                self.store(&group_room, &m, false);
            }
        }
    }

    /// Resolve the current photo with this account before reusing a cached large image.
    /// A different account can see a different picture of the same user.
    pub(crate) async fn large_picture(&self, remote: &str) -> R<String> {
        let me = self.me().ok_or_else(|| err("Telegram is not connected"))?;
        let client = self.client()?;
        let peer = client.resolve_peer(self.peer(remote).await?).await.map_err(err)?;
        if self.me().as_deref() != Some(me.as_str()) {
            return Ok(String::new());
        }
        let Some(id) = Self::picture_id(&peer) else { return Ok(String::new()) };
        let key = format!("tg.large.{me}.{}.{id}", remote_id(peer.id()));
        if let Some(uri) = self.inbox.setting(&key)
            && self.inbox.media_file(&uri).is_some() {
            return Ok(uri);
        }
        let Some(photo) = peer.photo(true).await.map_err(err)? else { return Ok(String::new()) };
        let mut it = client.iter_download(&photo);
        let mut data = Vec::new();
        while let Some(chunk) = it.next().await.map_err(err)? {
            if data.len() + chunk.len() > 8 * 1024 * 1024 {
                return Ok(String::new());
            }
            data.extend(chunk);
        }
        if data.is_empty() || self.me().as_deref() != Some(me.as_str()) {
            return Ok(String::new());
        }
        let (uri, _) = self.inbox.save_media("", &data, "image/jpeg", "avatar.jpg").map_err(err)?;
        self.inbox.set_setting(&key, &uri);
        Ok(uri)
    }

    fn picture_id(peer: &Peer) -> Option<i64> {
        match peer {
            Peer::User(u) => u.photo().map(|p| p.photo_id),
            Peer::Group(g) => g.photo().map(|p| p.photo_id),
            Peer::Channel(c) => c.photo().map(|p| p.photo_id),
            _ => None,
        }
    }

    /// A chat's picture (a person's profile photo or a group's), downloaded when it changed.
    async fn picture(&self, client: &Client, room: &str, peer: &Peer) {
        let (photo_id, dc) = match peer {
            Peer::User(u) => u.photo().map(|p| (p.photo_id, p.dc_id)),
            Peer::Group(g) => g.photo().map(|p| (p.photo_id, p.dc_id)),
            Peer::Channel(c) => c.photo().map(|p| (p.photo_id, p.dc_id)),
            _ => None,
        }
        .map(|(id, dc)| (id.to_string(), dc))
        .unwrap_or_default();
        let key = format!("tg.pic.{room}");
        if self.inbox.setting(&key).as_deref() == Some(photo_id.as_str()) {
            return;
        }
        let uid = matches!(peer, Peer::User(_)).then(|| Inbox::user_id(NET, &remote_id(peer.id())));
        let mut uri = String::new();
        if !photo_id.is_empty() {
            // Its DC failed lately: the picture is fetched at a later sync, not dialed again now.
            if !self.dials.delay(dc, std::time::Instant::now()).is_zero() {
                return;
            }
            let Ok(Some(photo)) = peer.photo(false).await else { return };
            let mut it = client.iter_download(&photo);
            let mut data = vec![];
            loop {
                let next = it.next().await;
                self.dials.outcome(dc, &next);
                match next {
                    Ok(Some(chunk)) => data.extend(chunk),
                    Ok(None) => break,
                    Err(e) => {
                        log::debug!("telegram: picture of {room}: {e}");
                        return;
                    }
                }
            }
            if data.is_empty() {
                return;
            }
            match self.inbox.save_media("", &data, "image/jpeg", "avatar.jpg") {
                Ok((u, _)) => uri = u,
                Err(_) => return,
            }
        }
        self.inbox.set_room_field(room, "avatar", &uri);
        if let Some(uid) = uid {
            let _ = self.inbox.db().execute(
                "INSERT INTO profile (user_id, displayname, avatar) VALUES (?, '', ?) ON CONFLICT (user_id) DO UPDATE SET avatar=excluded.avatar",
                rusqlite::params![uid, uri],
            );
        }
        self.inbox.set_setting(&key, &photo_id);
    }

    /// The room of a chat, created on first sight.
    fn room(&self, peer: &Peer) -> String {
        let id = peer.id();
        let dm = matches!(id.kind(), PeerKind::User);
        let name = peer.name().unwrap_or("");
        let login = self.me().unwrap_or_default();
        let (room, _) = self.inbox.room_for(NET, &login, &remote_id(id), dm, name);
        if !name.is_empty() {
            self.inbox.set_room_field(&room, "name", name);
        }
        // A broadcast channel (grammers' `Peer::Channel`; supergroups are `Peer::Group`, even
        // with their "-100" IDs): kept out of "All" unless it mentions the user. The engine's
        // chat list reads this setting ("1": a broadcast channel).
        let key = format!("tg.broadcast.{room}");
        let broadcast = if matches!(peer, Peer::Channel(_)) { "1" } else { "0" };
        if self.inbox.setting(&key).as_deref() != Some(broadcast) {
            self.inbox.set_setting(&key, broadcast);
            self.inbox.emit("room", &room, "", NET, None);
        }
        room
    }

    fn room_of_remote(&self, remote: &str) -> Option<String> {
        let me = self.me().unwrap_or_default(); // before the database is locked
        self.inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, me, remote], |r| r.get(0))
            .ok()
    }

    async fn receive(&self, client: Client, updates: tokio::sync::mpsc::Receiver<grammers_client::session::updates::UpdatesLike>, session: Arc<FileSession>) {
        let Ok(mut stream) = client.stream_updates(updates, UpdatesConfiguration { catch_up: true }).await else { return };
        let mut failing = false;
        // Errors in a row: the waits between tries grow (backoff.rs).
        let mut fails = 0u32;
        loop {
            let next = stream.next().await;
            // Logged out (or connected again with a new session): this loop ends with its own.
            let current = self.lock().session.as_ref().is_some_and(|s| Arc::ptr_eq(s, &session));
            if !current {
                break;
            }
            if next.is_ok() && failing {
                // Updates flow again after an error: connected again.
                failing = false;
                fails = 0;
                {
                    let mut i = self.lock();
                    i.connected = true;
                    i.error.clear();
                }
                self.changed();
            }
            match next {
                Ok(Update::NewMessage(m)) => {
                    let room = match m.peer() {
                        Some(p) => self.room(p),
                        None => match self.room_of_remote(&remote_id(m.peer_id())) {
                            Some(r) => r,
                            None => continue,
                        },
                    };
                    self.store(&room, &m, true);
                }
                Ok(Update::MessageEdited(m)) => {
                    let remote = remote_id(m.peer_id());
                    if let Some(room) = self.room_with_message(&remote, m.id()).or_else(|| self.room_of_remote(&remote))
                        && let Some(c) = self.content(&room, &m) {
                            let inner: &TgMessage = &m;
                            // A poll's edit (closed…) or a reaction is not a change of its text
                            // (Telegram marks such edits hidden).
                            let silent = match &inner.raw {
                                tl::enums::Message::Message(x) => x.edit_hide || x.edit_date.is_none(),
                                _ => true,
                            };
                            if silent || c.get("com.omnichat.tg_poll").is_some() {
                                self.inbox.update_content(&room, &m.id().to_string(), |old| {
                                    let mut c = c;
                                    if let Some(rel) = old.get("m.relates_to") {
                                        c["m.relates_to"] = rel.clone();
                                    }
                                    if *old == c {
                                        return false;
                                    }
                                    *old = c;
                                    true
                                });
                            } else {
                                self.inbox.edit(&room, &m.id().to_string(), c, now_ms());
                            }
                            if let tl::enums::Message::Message(x) = &inner.raw
                                && let Some(r) = &x.reactions {
                                    self.apply_reactions(&room, m.id(), r);
                                }
                        }
                }
                Ok(Update::MessageDeleted(d)) => {
                    // Channels and supergroups number their messages on their own: a deletion
                    // there names its channel. Other deletions are of private chats and small
                    // groups, which share one numbering (never a channel's message).
                    let channel = d.channel_id().map(groups::channel_remote);
                    let me = self.me().unwrap_or_default();
                    for id in d.messages() {
                        let rooms: Vec<String> = {
                            let db = self.inbox.db();
                            let Ok(mut st) = db.prepare(
                                "SELECT m.room_id FROM rs_message m JOIN room r ON r.room_id=m.room_id WHERE r.network=?1 AND m.remote_id=?2
                                   AND (CASE WHEN ?3 = '' THEN CAST(r.portal_id AS INTEGER) >= -1000000000000 ELSE (r.portal_id = ?3 OR r.portal_id LIKE ?3 || '/%') END) AND r.login_id=?4",
                            ) else { continue };
                            st.query_map(rusqlite::params![NET, id.to_string(), channel.clone().unwrap_or_default(), me], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
                        };
                        for room in rooms {
                            self.inbox.redact(&room, &id.to_string());
                        }
                    }
                }
                Ok(Update::Raw(r)) => self.on_raw(&r.raw),
                Ok(_) => {}
                // The session was ended from another device (or the account deleted): every
                // call fails the same way from now on, so the loop stops rather than asking
                // again forever, and the account shows as logged out.
                Err(e) if signed_out_already(&e) => {
                    log::warn!("telegram: logged out by Telegram ({e})");
                    {
                        let mut i = self.lock();
                        i.connected = false;
                        i.error = "logged out".into();
                    }
                    self.inbox.set_setting(&self.skey("me"), "");
                    self.changed();
                    break;
                }
                Err(e) => {
                    failing = true;
                    fails = fails.saturating_add(1);
                    {
                        let mut i = self.lock();
                        i.connected = false;
                        i.error = e.to_string();
                    }
                    self.changed();
                    tokio::time::sleep(backoff::updates_wait(fails)).await;
                }
            }
        }
    }

    /// What grammers hands over raw: reads ("Seen", read on another device), typing and
    /// online status of the people of private chats.
    fn on_raw(&self, u: &grammers_client::tl::enums::Update) {
        use grammers_client::tl::enums::{SendMessageAction as A, Update as U, UserStatus as S};
        // Read (or marked unread) on another device: see read_sync.rs.
        if let Some(read) = read_sync::own_read(u) {
            self.apply_own_read(read);
            return;
        }
        // Muted, pinned or archived on another device: see chat_state.rs.
        if let Some(changes) = chat_state::state_change(u) {
            self.apply_state(changes);
            return;
        }
        match u {
            U::ReadHistoryOutbox(r) => {
                let remote = remote_id(PeerId::from(r.peer.clone()));
                if let Some(room) = self.room_of_remote(&remote) {
                    self.inbox.receipt(NET, &room, &remote, &r.max_id.to_string(), now_ms());
                }
            }
            // Supergroups and channels: read up to there by someone (Telegram doesn't say who).
            // The message may be in one of the forum's topics.
            U::ReadChannelOutbox(r) => {
                let remote = groups::channel_remote(r.channel_id);
                if let Some(room) = self.room_with_message(&remote, r.max_id).or_else(|| self.room_of_remote(&remote)) {
                    self.inbox.receipt(NET, &room, &remote, &r.max_id.to_string(), now_ms());
                }
            }
            U::UserTyping(t) => {
                let user = t.user_id.to_string();
                let Some(room) = self.room_of_remote(&user) else { return };
                let (timeout, kind) = match &t.action {
                    A::SendMessageCancelAction => (0, "text"),
                    A::SendMessageRecordAudioAction | A::SendMessageUploadAudioAction(_) => (6000, "recording_media"),
                    _ => (6000, "text"),
                };
                self.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": Inbox::user_id(NET, &user), "timeout_ms": timeout, "type": kind })));
            }
            // Someone typing in a group (small groups, supergroups and their topics).
            U::ChatUserTyping(_) | U::ChannelUserTyping(_) => {
                let (chat, topic, from, action) = match u {
                    U::ChatUserTyping(t) => (format!("-{}", t.chat_id), None, &t.from_id, &t.action),
                    U::ChannelUserTyping(t) => (groups::channel_remote(t.channel_id), t.top_msg_id, &t.from_id, &t.action),
                    _ => return,
                };
                let Some(room) = self.room_of_remote(&topic_portal(&chat, topic.unwrap_or(1))) else { return };
                let user = remote_id(PeerId::from(from.clone()));
                let (timeout, kind) = match action {
                    A::SendMessageCancelAction => (0, "text"),
                    A::SendMessageRecordAudioAction | A::SendMessageUploadAudioAction(_) => (6000, "recording_media"),
                    _ => (6000, "text"),
                };
                self.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": Inbox::user_id(NET, &user), "timeout_ms": timeout, "type": kind })));
            }
            // Reactions changed on a message (someone's added or taken back).
            U::MessageReactions(r) => {
                let remote = remote_id(PeerId::from(r.peer.clone()));
                if let Some(room) = self.room_with_message(&remote, r.msg_id) {
                    self.apply_reactions(&room, r.msg_id, &r.reactions);
                }
            }
            // A poll's tally (someone voted), or the poll itself (closed).
            U::MessagePoll(p) => self.on_poll(p),
            // The chat's timer of disappearing messages.
            U::PeerHistoryTtl(t) => {
                if let Some(room) = self.room_of_remote(&remote_id(PeerId::from(t.peer.clone()))) {
                    let ms = t.ttl_period.unwrap_or(0) as i64 * 1000;
                    self.inbox.set_setting(&format!("disappear:{room}"), &ms.to_string());
                    self.inbox.emit("room", &room, "", NET, None);
                }
            }
            U::PhoneCall(p) => self.on_phone_call(&p.phone_call),
            U::PhoneCallSignalingData(d) => self.on_call_signaling(d.phone_call_id, d.data.clone()),
            U::UserStatus(s) => {
                let Some(room) = self.room_of_remote(&s.user_id.to_string()) else { return };
                match &s.status {
                    S::Online(_) => self.inbox.set_presence(&room, true, 0),
                    S::Offline(o) => self.inbox.set_presence(&room, false, o.was_online as i64 * 1000),
                    _ => self.inbox.set_presence(&room, false, 0),
                }
            }
            _ => {}
        }
    }

    /// A poll's new tally into its message here (found by the poll's ID: the update may not
    /// name the chat).
    fn on_poll(&self, p: &tl::types::UpdateMessagePoll) {
        let found: Option<(String, String)> = self
            .inbox
            .db()
            .query_row(
                "SELECT m.room_id, m.remote_id FROM event e JOIN rs_message m ON m.event_id=e.event_id
                  WHERE e.type='org.matrix.msc3381.poll.start' AND json_extract(e.content, '$.\"com.omnichat.tg_poll\".id')=? LIMIT 1",
                [p.poll_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        let Some((room, remote)) = found else { return };
        let tl::enums::PollResults::Results(results) = &p.results;
        let poll = p.poll.clone();
        self.inbox.update_content(&room, &remote, |c| {
            if let Some(tl::enums::Poll::Poll(poll)) = &poll {
                let mine = c["com.omnichat.tg_poll"]["mine"].clone();
                *c = poll_content(poll, results);
                if results.min && !mine.is_null() {
                    c["com.omnichat.tg_poll"]["mine"] = mine;
                }
            } else {
                merge_results(c, results);
            }
            true
        });
    }

    /// A message as the app's content (None for what isn't shown yet).
    fn content(&self, room: &str, m: &TgMessage) -> Option<Value> {
        let text = m.text().to_string();
        let remote = remote_id(m.peer_id());
        let later = |mime: &str, name: &str| self.inbox.media_later(room, &json!({ "type": "tg", "peer": remote, "msg": m.id(), "mime": mime, "name": name }));
        // A service message: the chat's system line (who joined, a new name, a pin…).
        if let tl::enums::Message::Service(x) = &m.raw {
            return service::notice(&x.action, &m.sender_id().map(remote_id).unwrap_or_default(), &self.me().unwrap_or_default());
        }
        let raw_media = match &m.raw {
            tl::enums::Message::Message(x) => x.media.as_ref(),
            _ => None,
        };
        // What grammers doesn't read (polls, stories, games…): a card of its own.
        if let Some(card) = raw_media.and_then(|r| media_card(r, &text)) {
            return Some(card);
        }
        let ttl = match raw_media {
            Some(tl::enums::MessageMedia::Photo(p)) => p.ttl_seconds,
            Some(tl::enums::MessageMedia::Document(d)) => d.ttl_seconds,
            _ => None,
        };
        let mut c = match m.media() {
            None if text.is_empty() => return None,
            None => {
                let mut c = json!({ "msgtype": "m.text", "body": text });
                add_format(&mut c, &text, m.fmt_entities());
                c
            }
            // A link's preview: the text with its card (title, description) under it.
            Some(Media::WebPage(w)) => {
                let mut c = json!({ "msgtype": "m.text", "body": text });
                add_format(&mut c, &text, m.fmt_entities());
                if let tl::enums::WebPage::Page(p) = &w.raw.webpage {
                    c["com.beeper.linkpreviews"] = json!([{
                        "matched_url": p.url, "og:url": p.url,
                        "og:title": p.title.clone().or_else(|| p.site_name.clone()).unwrap_or_default(),
                        "og:description": p.description.clone().unwrap_or_default(),
                    }]);
                }
                if text.is_empty() {
                    return None;
                }
                c
            }
            Some(Media::Photo(_)) => json!({ "msgtype": "m.image", "body": if text.is_empty() { "Photo".into() } else { text.clone() }, "url": later("image/jpeg", ""), "info": { "mimetype": "image/jpeg" } }),
            // Still (WebP), drawn (TGS, gzipped Lottie) or filmed (WebM).
            Some(Media::Sticker(s)) => {
                let mime = s.document.mime_type().unwrap_or("image/webp").to_string();
                let name = match mime.as_str() {
                    "application/x-tgsticker" => "sticker.tgs",
                    "video/webm" => "sticker.webm",
                    _ => "sticker.webp",
                };
                json!({ "msgtype": "m.image", "type": "m.sticker", "body": "Sticker", "url": later(&mime, name), "info": { "mimetype": mime } })
            }
            Some(Media::Geo(g)) => json!({ "msgtype": "m.location", "body": "Location", "geo_uri": format!("geo:{},{}", g.latitue(), g.longitude()) }),
            Some(Media::Document(d)) => {
                let mime = d.mime_type().unwrap_or("application/octet-stream").to_string();
                let name = d.name().unwrap_or("").to_string();
                let ms = (d.duration().unwrap_or(0.0) * 1000.0) as i64;
                let size = d.size().unwrap_or(0);
                let url = later(&mime, &name);
                if mime.starts_with("image/") {
                    json!({ "msgtype": "m.image", "body": if text.is_empty() { name.clone() } else { text.clone() }, "url": url, "info": { "mimetype": mime, "size": size } })
                } else if mime.starts_with("video/") {
                    let mut c = json!({ "msgtype": "m.video", "body": if text.is_empty() { "Video".into() } else { text.clone() }, "url": url, "info": { "mimetype": mime, "size": size, "duration": ms } });
                    if let Some((w, h)) = d.resolution() {
                        c["info"]["w"] = json!(w);
                        c["info"]["h"] = json!(h);
                    }
                    if d.is_animated() {
                        c["info"]["fi.mau.gif"] = json!(true);
                    }
                    c
                } else if mime == "audio/ogg" && name.is_empty() {
                    json!({ "msgtype": "m.audio", "body": "Voice message", "url": url, "info": { "mimetype": mime, "size": size, "duration": ms },
                            "org.matrix.msc3245.voice": {}, "org.matrix.msc1767.audio": { "duration": ms, "waveform": voice_waveform(&d) } })
                } else if mime.starts_with("audio/") {
                    json!({ "msgtype": "m.audio", "body": if name.is_empty() { "Audio".into() } else { name.clone() }, "url": url, "info": { "mimetype": mime, "size": size, "duration": ms } })
                } else {
                    json!({ "msgtype": "m.file", "body": if name.is_empty() { "File".into() } else { name.clone() }, "filename": name, "url": url, "info": { "mimetype": mime, "size": size } })
                }
            }
            Some(_) if !text.is_empty() => {
                let mut c = json!({ "msgtype": "m.text", "body": text });
                add_format(&mut c, &text, m.fmt_entities());
                c
            }
            Some(_) => json!({ "msgtype": "m.notice", "body": "Unsupported message" }),
        };
        if c["msgtype"] != "m.text" && !text.is_empty() && c["msgtype"] != "m.notice" {
            c["caption"] = json!(text);
        }
        // Forwarded: a text gets the heading the other networks' forwards have ("Forwarded
        // from Ana:"), a file the mark (its caption stays the person's own words).
        if let tl::enums::Message::Message(x) = &m.raw
            && let Some(tl::enums::MessageFwdHeader::Header(f)) = &x.fwd_from {
                if c["msgtype"] == "m.text" {
                    let from = self.forwarded_from(f);
                    let rest = format!("\n{text}");
                    match from {
                        Some(name) => crate::said::mark_then(&mut c, "Forwarded from %1$s:", &[&name], &rest),
                        None => crate::said::mark_then(&mut c, "Forwarded:", &[], &rest),
                    }
                    // The heading is the engine's: the formatting was for the text alone.
                    if let Some(o) = c.as_object_mut() {
                        o.remove("format");
                        o.remove("formatted_body");
                    }
                }
                c["com.omnichat.forwarded"] = json!(true);
            }
        // A photo or video that destroys itself once seen (or after its time): view once here.
        if ttl.is_some() && matches!(c["msgtype"].as_str(), Some("m.image" | "m.video")) {
            c["com.omnichat.view_once"] = json!(if m.outgoing() { "sent" } else { "viewed" });
        }
        Some(c)
    }

    /// Who a forwarded message came from, when it is known here: the name it was forwarded
    /// under (people who hide their account), else the person's or the channel's name.
    fn forwarded_from(&self, f: &tl::types::MessageFwdHeader) -> Option<String> {
        if let Some(n) = f.from_name.as_ref().filter(|n| !n.is_empty()) {
            return Some(n.clone());
        }
        let remote = remote_id(PeerId::from(f.from_id.clone()?));
        let name: Option<String> = if remote.starts_with('-') {
            self.room_of_remote(&remote).and_then(|room| self.inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [room], |r| r.get(0)).ok())
        } else {
            self.inbox.db().query_row("SELECT displayname FROM profile WHERE user_id=?", [Inbox::user_id(NET, &remote)], |r| r.get(0)).ok()
        };
        name.filter(|n| !n.is_empty())
    }

    fn store(&self, room: &str, m: &TgMessage, live: bool) {
        let (topic, reply) = topic_and_reply(m);
        // A forum topic's message goes to the topic's own chat.
        // (Fetched for a topic's chat, a message of General goes to the group's.)
        let group_room = match self.inbox.portal(room) {
            Some((_, _, p)) if p.contains('/') => self.room_of_remote(split_portal(&p).0).unwrap_or_else(|| room.to_string()),
            _ => room.to_string(),
        };
        let topic_room = topic.filter(|t| *t > 1).map(|t| self.topic_room(&group_room, t, None));
        let room = topic_room.as_deref().unwrap_or(&group_room);
        self.on_action(room, m);
        let Some(mut content) = self.content(room, m) else { return };
        if let Some(reply) = reply
            && let Some(ev) = self.inbox.event_of(room, &reply.to_string()) {
                content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
            }
        let sender = m.sender_id().map(remote_id).unwrap_or_default();
        if !m.outgoing()
            && let Some(name) = m.sender().and_then(|s| s.name()) {
                let uid = Inbox::user_id(NET, &sender);
                self.inbox.set_profile(&uid, name, "");
                self.inbox.set_member(room, &uid, name, "");
            }
        let added = self.inbox.add_message(NET, NewMessage {
            room,
            remote_id: &m.id().to_string(),
            remote_sender: if m.outgoing() { "" } else { &sender },
            mine: m.outgoing(),
            ts: m.date().as_millisecond(),
            // A system line notifies no one (the call module rings for calls).
            live: live && content["msgtype"] != "m.notice",
            content,
            status: "sent",
        });
        // A mention of the user, counted once (a message seen again, as after a catch-up, isn't
        // new): a community with one shows in "All" until it is read.
        if added.is_some() && live && !m.outgoing() && m.mentioned() {
            let _ = self.inbox.db().execute("UPDATE room SET mentions=mentions+1 WHERE room_id=?", [room]);
            self.inbox.emit("room", room, "", NET, None);
        }
        if let tl::enums::Message::Message(x) = &m.raw
            && let Some(r) = &x.reactions {
                self.apply_reactions(room, m.id(), r);
            }
    }

    /// What a service message changes here: the timer of disappearing messages, the group's
    /// name, a new forum topic.
    fn on_action(&self, room: &str, m: &TgMessage) {
        use tl::enums::MessageAction as A;
        let tl::enums::Message::Service(s) = &m.raw else { return };
        match &s.action {
            A::SetMessagesTtl(t) => {
                self.inbox.set_setting(&format!("disappear:{room}"), &(t.period as i64 * 1000).to_string());
                self.inbox.emit("room", room, "", NET, None);
            }
            A::ChatEditTitle(t) => self.inbox.set_room_field(room, "name", &t.title),
            A::TopicEdit(t) => {
                if let Some(title) = &t.title {
                    self.inbox.set_room_field(room, "name", title);
                }
            }
            A::TopicCreate(t) => self.inbox.set_room_field(room, "name", &t.title),
            _ => {}
        }
    }

    /// The reactions on a message as Telegram counts them. With the list of who reacted (small
    /// chats), each person's own; else the counts (`reaction_counts`).
    pub(crate) fn apply_reactions(&self, room: &str, msg: i32, r: &tl::enums::MessageReactions) {
        let tl::enums::MessageReactions::Reactions(r) = r;
        let Some(target) = self.inbox.event_of(room, &msg.to_string()) else { return };
        let mut counts: Vec<(String, i64, bool)> = vec![];
        for c in &r.results {
            let tl::enums::ReactionCount::Count(c) = c;
            let Some(key) = reaction_key(&c.reaction) else { continue };
            // A "min" list doesn't say which are the user's: what is known here stays.
            let me = if r.min {
                self.inbox.db().query_row("SELECT EXISTS (SELECT 1 FROM reaction WHERE target=? AND sender=? AND key=?)", rusqlite::params![target, ME, key], |x| x.get(0)).unwrap_or(false)
            } else {
                c.chosen_order.is_some()
            };
            counts.push((key, c.count as i64, me));
        }
        let total: i64 = counts.iter().map(|c| c.1).sum();
        let people: Vec<(String, String)> = r
            .recent_reactions
            .iter()
            .flatten()
            .filter_map(|p| {
                let tl::enums::MessagePeerReaction::Reaction(p) = p;
                let key = reaction_key(&p.reaction)?;
                let sender = if p.my { ME.to_string() } else { Inbox::user_id(NET, &remote_id(PeerId::from(p.peer_id.clone()))) };
                Some((sender, key))
            })
            .collect();
        if r.min || people.len() as i64 != total {
            self.inbox.reaction_counts(NET, room, &msg.to_string(), &counts, now_ms());
            return;
        }
        // Everyone who reacted is known: the reactions here are exactly theirs.
        let changed = {
            let db = self.inbox.db();
            let had: Vec<(String, String)> = db
                .prepare("SELECT sender, key FROM reaction WHERE target=?")
                .and_then(|mut st| st.query_map([&target], |x| Ok((x.get(0)?, x.get(1)?))).map(|rows| rows.flatten().collect()))
                .unwrap_or_default();
            let mut changed = false;
            for (sender, key) in &had {
                if !people.contains(&(sender.clone(), key.clone())) {
                    changed |= db.execute("DELETE FROM reaction WHERE target=? AND sender=? AND key=?", rusqlite::params![target, sender, key]).unwrap_or(0) > 0;
                }
            }
            for (sender, key) in &people {
                if !had.contains(&(sender.clone(), key.clone())) {
                    let id = format!("$tgr.{target}.{sender}.{key}");
                    changed |= db
                        .execute("INSERT OR IGNORE INTO reaction (event_id, room_id, target, sender, key, ts) VALUES (?,?,?,?,?,?)", rusqlite::params![id, room, target, sender, key, now_ms()])
                        .unwrap_or(0) > 0;
                }
            }
            changed
        };
        if changed {
            self.inbox.emit("reaction", room, &target, NET, None);
        }
    }

    /// The chat holding a message of a Telegram chat: the chat itself or one of its forum topics.
    fn room_with_message(&self, remote: &str, msg: i32) -> Option<String> {
        let me = self.me().unwrap_or_default();
        self.inbox
            .db()
            .query_row(
                "SELECT m.room_id FROM rs_message m JOIN room r ON r.room_id=m.room_id
                  WHERE r.network=?1 AND r.login_id=?2 AND (r.portal_id=?3 OR r.portal_id LIKE ?3 || '/%') AND m.remote_id=?4 LIMIT 1",
                rusqlite::params![NET, me, remote, msg.to_string()],
                |r| r.get(0),
            )
            .ok()
    }

    /// The chat of a forum topic, under its group's (created on first sight, its title asked
    /// for when not known).
    pub(crate) fn topic_room(&self, any_room: &str, topic: i32, title: Option<&str>) -> String {
        let Some((_, _, group)) = self.inbox.portal(any_room) else { return any_room.to_string() };
        let (group, _) = split_portal(&group);
        let group_room = self.room_of_remote(group).unwrap_or_else(|| any_room.to_string());
        let group_room = group_room.as_str();
        let portal = topic_portal(group, topic);
        let login = self.me().unwrap_or_default();
        let known = self.room_of_remote(&portal);
        let (room, _) = self.inbox.room_for(NET, &login, &portal, false, title.unwrap_or("Topic"));
        if let Some(t) = title.filter(|t| !t.is_empty()) {
            self.inbox.set_room_field(&room, "name", t);
        }
        let _ = self.inbox.db().execute("UPDATE room SET parent=?2 WHERE room_id=?1 AND parent<>?2", rusqlite::params![room, group_room]);
        if self.inbox.setting(&format!("tg.broadcast.{room}")).as_deref() != Some("0") {
            self.inbox.set_setting(&format!("tg.broadcast.{room}"), "0");
        }
        if self.inbox.setting(&format!("tg.forum.{group_room}")).as_deref() != Some("1") {
            self.inbox.set_setting(&format!("tg.forum.{group_room}"), "1");
            self.inbox.emit("room", group_room, "", NET, None);
        }
        if known.is_none() && title.is_none() {
            let (me, g) = (self.clone(), group.to_string());
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move { me.load_topics(&g, Some(vec![topic])).await });
            }
        }
        room
    }

    /// The chat was scrolled up past its oldest message here: the pages before it are fetched.
    pub(crate) fn want_older(&self, room: &str) {
        static GATE: std::sync::LazyLock<crate::older::Gate> = std::sync::LazyLock::new(|| crate::older::Gate::new(Duration::from_secs(3)));
        if self.inbox.setting(&format!("tg.older.{room}")).is_some_and(|c| c.is_empty()) {
            return;
        }
        let (me, room2) = (self.clone(), room.to_string());
        GATE.run(room, async move {
            // A page of messages not shown (joins, service messages) adds nothing: the next one.
            for i in 0..5 {
                if i > 0 {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                match me.load_older(&room2).await {
                    Ok(0) if me.inbox.setting(&format!("tg.older.{room2}")).is_some_and(|c| !c.is_empty()) => continue,
                    Ok(_) => break,
                    Err(e) => {
                        log::warn!("telegram older messages: {e}");
                        break;
                    }
                }
            }
        });
    }

    /// The page of messages before the oldest one here; returns how many were new.
    async fn load_older(&self, room: &str) -> R<usize> {
        let key = format!("tg.older.{room}");
        let here = crate::older::oldest_here(&self.inbox, room).and_then(|(id, _, _)| id.parse::<i64>().ok());
        let Some(offset) = crate::older::anchor_id(self.inbox.setting(&key).as_deref(), here) else { return Ok(0) };
        let (_, _, remote) = self.inbox.portal(room).ok_or_else(|| err("unknown chat"))?;
        let client = self.client()?;
        let peer = self.peer(&remote).await?;
        let mut page = vec![];
        if let (_, Some(topic)) = split_portal(&remote) {
            // A forum topic: its own messages (Telegram lists them as the replies to its first).
            let res = client
                .invoke(&tl::functions::messages::GetReplies {
                    peer: (&peer).into(), msg_id: topic, offset_id: offset as i32, offset_date: 0, add_offset: 0, limit: 50, max_id: 0, min_id: 0, hash: 0,
                })
                .await
                .map_err(err)?;
            let raw = match res {
                tl::enums::messages::Messages::Messages(m) => m.messages,
                tl::enums::messages::Messages::Slice(m) => m.messages,
                tl::enums::messages::Messages::ChannelMessages(m) => m.messages,
                tl::enums::messages::Messages::NotModified(_) => vec![],
            };
            let mut ids: Vec<i32> = raw.iter().map(|m| m.id()).collect();
            // The topic's first message (its creation) closes its history.
            if ids.is_empty() && offset > topic as i64 {
                ids.push(topic);
            }
            if !ids.is_empty() {
                page = client.get_messages_by_id(peer, &ids).await.map_err(err)?.into_iter().flatten().collect();
            }
        } else {
            let mut it = client.iter_messages(peer).offset_id(offset as i32).limit(50);
            while let Some(m) = it.next().await.map_err(err)? {
                page.push(m);
            }
        }
        let before = crate::older::count(&self.inbox, room);
        // Oldest first, so replies find the message they answer.
        for m in page.iter().rev() {
            self.store(room, m, false);
        }
        let oldest = page.iter().map(|m| m.id()).min();
        self.inbox.set_setting(&key, &oldest.map(|id| id.to_string()).unwrap_or_default());
        Ok((crate::older::count(&self.inbox, room) - before).max(0) as usize)
    }

    // ---- Sending ----

    /// The chat (a forum topic's group) to send to.
    pub(crate) async fn peer(&self, remote: &str) -> R<PeerRef> {
        let (chat, _) = split_portal(remote);
        let id = chat.parse::<i64>().ok().and_then(PeerId::from_bot_api_dialog_id).ok_or_else(|| err("unknown chat"))?;
        let session = self.lock().session.clone().ok_or_else(|| err("Telegram is not connected"))?;
        session.peer_ref(id).await.ok().flatten().ok_or_else(|| err("unknown chat"))
    }

    /// Sends a text; its markers (*bold*, _italic_…) go as Telegram's formatting. In a forum
    /// topic, the message goes to the topic (a reply there names the topic too).
    pub async fn send_text(&self, remote: &str, text: &str, reply: Option<i32>) -> R<String> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let (plain, ents) = tg_format::from_markers(text);
        let (_, topic) = split_portal(remote);
        if let Some(topic) = topic {
            let random_id = random_id();
            let updates = client
                .invoke(&tl::functions::messages::SendMessage {
                    no_webpage: !crate::inbox::link_previews_on(&self.inbox), silent: false, background: false, clear_draft: false, noforwards: false, update_stickersets_order: false,
                    invert_media: false, allow_paid_floodskip: false,
                    peer: (&peer).into(),
                    reply_to: Some(reply_to(reply.unwrap_or(topic), (reply.is_some_and(|r| r != topic)).then_some(topic))),
                    message: plain,
                    random_id,
                    reply_markup: None,
                    entities: (!ents.is_empty()).then(|| tl_ents(&ents)),
                    schedule_date: None, schedule_repeat_period: None, send_as: None, quick_reply_shortcut: None, effect: None,
                    allow_paid_stars: None, suggested_post: None, rich_message: None,
                })
                .await
                .map_err(send_err)?;
            return sent_id(&updates, random_id).map(|id| id.to_string()).ok_or_else(|| err("sent, but Telegram gave no message ID"));
        }
        // Link previews off (privacy): Telegram is asked not to add one either.
        let msg = InputMessage::new().text(plain).reply_to(reply).link_preview(crate::inbox::link_previews_on(&self.inbox));
        let msg = if ents.is_empty() { msg } else { msg.fmt_entities(tl_ents(&ents)) };
        let m = client.send_message(peer, msg).await.map_err(send_err)?;
        Ok(m.id().to_string())
    }

    /// Shares a place as Telegram's own location (a venue when it has a name), not a link.
    pub async fn send_location(&self, remote: &str, lat: f64, lon: f64, name: &str) -> R<String> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let point = tl::enums::InputGeoPoint::Point(tl::types::InputGeoPoint { lat, long: lon, accuracy_radius: None });
        let media: tl::enums::InputMedia = if name.trim().is_empty() {
            tl::types::InputMediaGeoPoint { geo_point: point }.into()
        } else {
            tl::types::InputMediaVenue {
                geo_point: point,
                title: name.trim().to_string(),
                address: String::new(),
                provider: String::new(),
                venue_id: String::new(),
                venue_type: String::new(),
            }
            .into()
        };
        let msg = InputMessage::new().text("").media(media).reply_to(split_portal(remote).1);
        let m = client.send_message(peer, msg).await.map_err(send_err)?;
        Ok(m.id().to_string())
    }

    /// Shares a live location for `period_s` seconds (Telegram takes 60 s to a day); its
    /// message then moves with [Tg::move_live_location].
    pub async fn send_live_location(&self, remote: &str, lat: f64, lon: f64, period_s: i32) -> R<String> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let media = tl::types::InputMediaGeoLive {
            stopped: false,
            geo_point: tl::enums::InputGeoPoint::Point(tl::types::InputGeoPoint { lat, long: lon, accuracy_radius: None }),
            heading: None,
            period: Some(period_s.clamp(60, 86_400)),
            proximity_notification_radius: None,
        };
        let msg = InputMessage::new().text("").media(media).reply_to(split_portal(remote).1);
        let m = client.send_message(peer, msg).await.map_err(send_err)?;
        Ok(m.id().to_string())
    }

    /// A newer position of a live location shared here, or its end (`stop`).
    pub async fn move_live_location(&self, remote: &str, id: i32, lat: f64, lon: f64, stop: bool) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let media = tl::types::InputMediaGeoLive {
            stopped: stop,
            geo_point: tl::enums::InputGeoPoint::Point(tl::types::InputGeoPoint { lat, long: lon, accuracy_radius: None }),
            heading: None,
            period: None,
            proximity_notification_radius: None,
        };
        client
            .invoke(&tl::functions::messages::EditMessage {
                no_webpage: false,
                invert_media: false,
                peer: (&peer).into(),
                id,
                message: None,
                media: Some(media.into()),
                reply_markup: None,
                entities: None,
                schedule_date: None,
                schedule_repeat_period: None,
                quick_reply_shortcut_id: None,
                rich_message: None,
            })
            .await
            .map_err(send_err)?;
        Ok(())
    }

    /// Tells the chat the user is typing (or stopped).
    pub async fn typing(&self, remote: &str, on: bool) {
        let (Ok(client), Ok(peer)) = (self.client(), self.peer(remote).await) else { return };
        let mut action = client.action(peer);
        if let (_, Some(topic)) = split_portal(remote) {
            action = action.topic_id(topic);
        }
        let res = if on { action.oneshot(tl::types::SendMessageTypingAction {}).await } else { action.cancel().await };
        if let Err(e) = res {
            log::debug!("telegram typing: {e}");
        }
    }

    /// Sends a file: as a photo, a voice note (with its `waveform`, values 0..100), or a
    /// document (video, audio, file); `view_once` makes a photo or a video one that is seen once
    /// (Telegram's self-destructing media). In a forum topic, to the topic. A photo Telegram
    /// can't take as a photo (over 10 MB, odd size or format) goes as a file.
    pub async fn send_file_once(&self, remote: &str, path: &str, caption: &str, kind: &str, duration_ms: i64, view_once: bool, waveform: &[u8]) -> R<String> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let up = client.upload_file(path).await.map_err(err)?;
        let big = std::fs::metadata(path).map(|m| m.len() > send_media::PHOTO_MAX).unwrap_or(false);
        let kind = if kind == "photo" && big && !view_once { "document" } else { kind };
        let message = |kind: &str| {
            let (plain, ents) = tg_format::from_markers(caption);
            let msg = InputMessage::new().text(plain).reply_to(split_portal(remote).1);
            let msg = if ents.is_empty() { msg } else { msg.fmt_entities(tl_ents(&ents)) };
            // Before the media is set (grammers reads it then).
            let msg = if view_once && matches!(kind, "photo" | "video") { msg.media_ttl(VIEW_ONCE_TTL) } else { msg };
            let up = up.clone();
            match kind {
                "photo" => msg.photo(up),
                "voice" => msg.document(up).mime_type("audio/ogg").attribute(Attribute::Voice {
                    duration: Duration::from_millis(duration_ms.max(0) as u64),
                    waveform: (!waveform.is_empty()).then(|| send_media::pack_waveform(waveform)),
                }),
                // Played in the chat (not a file to download), as Telegram's apps send them.
                "video" | "gif" => msg.document(up).mime_type(&crate::engine_send::mime_of(path)).attribute(Attribute::Video {
                    round_message: false, supports_streaming: true, duration: Duration::from_millis(duration_ms.max(0) as u64), w: 0, h: 0,
                }),
                "audio" => msg.document(up).mime_type(&crate::engine_send::mime_of(path)).attribute(Attribute::Audio {
                    duration: Duration::from_millis(duration_ms.max(0) as u64), title: None, performer: None,
                }),
                _ => msg.document(up),
            }
        };
        let m = match client.send_message(peer, message(kind)).await {
            Ok(m) => m,
            Err(e) if kind == "photo" && !view_once && send_media::photo_refused(&e.to_string()) => {
                log::info!("telegram: photo refused ({e}), sending it as a file");
                client.send_message(peer, message("document")).await.map_err(send_err)?
            }
            Err(e) => return Err(send_err(e)),
        };
        Ok(m.id().to_string())
    }

    pub async fn edit(&self, remote: &str, id: &str, text: &str) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let (plain, ents) = tg_format::from_markers(text);
        let msg = InputMessage::new().text(plain);
        let msg = if ents.is_empty() { msg } else { msg.fmt_entities(tl_ents(&ents)) };
        match client.edit_message(peer, id.parse().map_err(err)?, msg).await {
            Err(e) if send_error::not_modified(&e.to_string()) => Ok(()),
            r => r.map_err(send_err),
        }
    }

    pub async fn delete(&self, remote: &str, id: &str) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        client.delete_messages(peer, &[id.parse().map_err(err)?]).await.map(|_| ()).map_err(send_err)
    }

    pub async fn react(&self, remote: &str, id: &str, emoji: &str) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let id: i32 = id.parse().map_err(err)?;
        if emoji.is_empty() {
            client.send_reactions(peer, id, grammers_client::message::InputReactions::remove()).await.map_err(send_err)
        } else {
            client.send_reactions(peer, id, emoji).await.map_err(send_err)
        }
    }

    pub async fn mark_read(&self, remote: &str) {
        let (Ok(client), Ok(peer)) = (self.client(), self.peer(remote).await) else { return };
        // The mentions and reactions of the chat (or topic) are read too, so Telegram's apps
        // drop their "@" and heart badges, as the bridge does with its read receipts.
        let top_msg_id = split_portal(remote).1;
        if let Err(e) = client.invoke(&tl::functions::messages::ReadMentions { peer: (&peer).into(), top_msg_id }).await {
            log::debug!("telegram read mentions: {e}");
        }
        if let Err(e) = client.invoke(&tl::functions::messages::ReadReactions { peer: (&peer).into(), top_msg_id, saved_peer_id: None }).await {
            log::debug!("telegram read reactions: {e}");
        }
        // A forum topic is read on its own (the group's other topics stay unread).
        if let (_, Some(topic)) = split_portal(remote) {
            let latest: i64 = self
                .room_of_remote(remote)
                .and_then(|room| {
                    self.inbox.db().query_row("SELECT MAX(CAST(remote_id AS INTEGER)) FROM rs_message WHERE room_id=?", [room], |r| r.get::<_, Option<i64>>(0)).ok().flatten()
                })
                .unwrap_or(0);
            if latest > 0 {
                let read = tl::functions::messages::ReadDiscussion { peer: (&peer).into(), msg_id: topic, read_max_id: latest.min(i32::MAX as i64) as i32 };
                if let Err(e) = client.invoke(&read).await {
                    log::debug!("telegram topic read: {e}");
                }
            }
            return;
        }
        let _ = client.mark_as_read(peer).await;
    }

    /// Leaves a group or a channel (as Telegram's "Leave group": the others see it).
    pub async fn leave(&self, remote: &str) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        client.delete_dialog(peer).await.map_err(err)
    }

    /// A received file, fetched from Telegram into a temporary file (written part by part,
    /// never held whole in memory); the caller moves it into place.
    pub async fn download(&self, source: &Value) -> R<PathBuf> {
        let client = self.ready_client()?;
        let peer = self.peer(source["peer"].as_str().unwrap_or_default()).await?;
        let id = source["msg"].as_i64().unwrap_or(0) as i32;
        let found = client.get_messages_by_id(peer, &[id]).await.map_err(err)?;
        let m = found.into_iter().flatten().next().ok_or_else(|| err("message not found"))?;
        let media = m.media().ok_or_else(|| err("no file in this message"))?;
        let tmp = self.dir.join(format!("tg-dl-{}-{}", id, now_ms()));
        // The user waits for this one: its DC's wait is waited out, not skipped.
        let dc = media_dc(&media);
        if let Some(dc) = dc {
            self.dials.wait(dc).await;
        }
        let res = client.download_media(&media, &tmp).await;
        if let Some(dc) = dc {
            self.dials.outcome(dc, &res);
        }
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(err(e));
        }
        Ok(tmp)
    }

    /// The client for a call the user waits for: when the account is logged in but its
    /// connection isn't started yet (the app just opened), it is started and the call waits
    /// for it, rather than failing with "not connected" (as the bridge's direct downloads wait
    /// for the login while the client connects).
    fn ready_client(&self) -> R<Client> {
        match self.client() {
            Ok(c) => Ok(c),
            Err(_) if self.me().is_some() => self.start(),
            Err(e) => Err(e),
        }
    }

}

/// The DC a message's file is kept on.
fn media_dc(media: &Media) -> Option<i32> {
    let doc_dc = |d: &grammers_client::media::Document| match &d.raw.document {
        Some(tl::enums::Document::Document(x)) => Some(x.dc_id),
        _ => None,
    };
    match media {
        Media::Photo(p) => match &p.raw.photo {
            Some(tl::enums::Photo::Photo(x)) => Some(x.dc_id),
            _ => None,
        },
        Media::Document(d) => doc_dc(d),
        Media::Sticker(s) => doc_dc(&s.document),
        _ => None,
    }
}

/// Telegram chat IDs: the Bot API form (users positive, groups and channels negative).
fn remote_id(id: PeerId) -> String {
    id.bot_api_dialog_id_unchecked().to_string()
}

impl crate::accounts::Account for Tg {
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

/// A voice note's waveform as Telegram sends it (5-bit values packed in bytes, low bits first),
/// on the 0..1024 scale the app uses for every network.
fn voice_waveform(d: &grammers_client::media::Document) -> Vec<u32> {
    let Some(grammers_client::tl::enums::Document::Document(doc)) = d.raw.document.as_ref() else { return vec![] };
    let bytes = doc.attributes.iter().find_map(|a| match a {
        grammers_client::tl::enums::DocumentAttribute::Audio(a) => a.waveform.clone(),
        _ => None,
    });
    bytes.map(|b| unpack_waveform(&b)).unwrap_or_default()
}

fn unpack_waveform(bytes: &[u8]) -> Vec<u32> {
    (0..bytes.len() * 8 / 5)
        .map(|i| {
            let bit = i * 5;
            let pair = bytes[bit / 8] as u16 | (bytes.get(bit / 8 + 1).copied().unwrap_or(0) as u16) << 8;
            ((pair >> (bit % 8)) & 31) as u32 * 1024 / 31
        })
        .collect()
}

#[cfg(test)]
mod login_err_tests {
    #[test]
    fn rpc_codes_read_as_sentences() {
        let m = |s: &str| super::login_err(s).to_string();
        assert_eq!(m("request error: rpc error 400: PHONE_NUMBER_INVALID caused by auth.sendCode"), "Enter the full number, with its country code.");
        assert_eq!(m("rpc error 420: FLOOD_WAIT (value: 60)"), "Too many tries. Wait a while, then try again.");
        assert_eq!(m("something else"), "something else");
    }

    #[test]
    fn a_revoked_session_stops_the_update_loop() {
        let rpc = |code: i32, name: &str| grammers_client::InvocationError::Rpc(grammers_mtsender::RpcError { code, name: name.into(), value: None, caused_by: None });
        assert!(super::signed_out_already(&rpc(401, "AUTH_KEY_UNREGISTERED")));
        assert!(super::signed_out_already(&rpc(401, "SESSION_REVOKED")));
        assert!(!super::signed_out_already(&rpc(420, "FLOOD_WAIT")));
        assert!(!super::signed_out_already(&grammers_client::InvocationError::Dropped("cut")));
    }
}

#[cfg(test)]
mod ready_tests {
    use super::*;

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    #[tokio::test]
    async fn a_download_waits_for_a_starting_connection_only_when_logged_in() {
        let dir = std::env::temp_dir().join(format!("omni-tg-ready-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let tg = Tg::new(inbox.clone(), dir.clone(), 0);
        // Not logged in: nothing is started.
        assert!(tg.ready_client().is_err());
        assert!(!tg.has_client());
        // Logged in but turned off in Mosaik: still nothing started behind the user's back.
        inbox.set_setting(&tg.skey("me"), "42");
        inbox.set_setting("paused", "[\"telegram\"]");
        assert!(tg.ready_client().is_err());
        assert!(!tg.has_client());
    }
}

#[cfg(test)]
mod waveform_tests {
    use super::unpack_waveform;

    #[test]
    fn telegram_waveform_unpacks_five_bit_values() {
        // 31, 0, 31, 0 packed low bits first: byte 0 = 0b000_11111, byte 1 = 0b0_11111_00.
        let v = unpack_waveform(&[0x1F, 0x7C, 0x00]);
        assert_eq!(v, vec![1024, 0, 1024, 0]);
    }
}
