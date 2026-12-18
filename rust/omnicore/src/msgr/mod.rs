//! Messenger: the non-encrypted half (Lightspeed), as messenger.com runs it.
//!
//! The engine drives it from `messenger.rs` (with the encrypted half). Use:
//!
//! ```ignore
//! let on_event = Arc::new(|e: msgr::Event| { /* store in the inbox, emit changes */ });
//! let m = msgr::Messenger::connect(&cookie_header, msgr::Config::new(device_uuid), on_event).await?;
//! m.threads();                  // every chat known (encrypted ones too: names, pictures, members)
//! m.contacts();                 // people (names, pictures)
//! m.participants(thread_key);   // members of a chat
//! m.messages(thread_key);       // last messages of a non-encrypted chat, oldest first
//! m.send_text(thread_key, "hi").await?;   // non-encrypted chats only; gives the otid
//! m.mark_read(thread_key, ts_ms).await?;
//! m.typing(thread_key, true).await?;
//! m.session().cat               // the CAT for the encrypted half (msgr/e2ee*)
//! m.close();
//! ```
//!
//! - `connect` fetches messenger.com with the cookies ([`session`]), applies the page's
//!   preloaded answers (thread list, contacts…), opens `gateway.messenger.com/ws/lightspeed`
//!   ([`dgw`]) and resumes each database's sync from the page's cursors; it returns once the
//!   sync requests are answered (or after 20 s). Later changes (new messages, receipts, names)
//!   come as [`Event`]s, on the I/O task: the callback must not block.
//! - Threads with `is_e2ee()` get their metadata here but their messages from the encrypted
//!   half (`web-chat-e2ee.facebook.com`); `send_text` refuses them.
//! - The connection is not re-opened by itself: after [`Event::Disconnected`], connect again
//!   (the cookies stay valid; the page gives fresh cursors).
//! - Nothing is persisted here: the state lives as long as the `Messenger`.
//!
//! The Lightspeed "step" programs and the procedures' argument positions are in [`ls`].
//! `e2ee*`: the end-to-end encrypted chats (Meta's WhatsApp-based stack on
//! web-chat-e2ee.facebook.com).

pub mod backup;
pub mod labyrinth;
pub mod dgw;
pub mod e2ee;
pub mod e2ee_proto;
mod e2ee_send;
pub mod e2ee_store;
pub mod ls;
pub mod mw;
mod pb;
pub mod rpsig;
pub mod sdp;
pub mod session;
pub mod thrift;
pub mod upload;
pub mod vesta;
mod wire;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value as Json, json};
use tokio::sync::{mpsc, oneshot};
use tokio_websockets::Message as WsMessage;

pub use ls::{Attachment, Contact, Message, Participant, Proc, Thread};
pub use session::Session;

/// Error of the Messenger client (a sentence for the log or the user).
#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "messenger: {}", self.0)
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(s: String) -> Self {
        Error(s)
    }
}

impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Error(s.to_string())
    }
}

pub type R<T> = Result<T, Error>;

/// What the client changed or learned, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Thread(Thread),
    ThreadDeleted { thread_key: i64 },
    Contact(Contact),
    Participant(Participant),
    ParticipantRemoved { thread_key: i64, contact_id: i64 },
    /// A message of a non-encrypted chat, new or updated (also our own, echoed with our otid).
    Message(Message),
    MessageDeleted { thread_key: i64, message_id: String },
    MessageEdited { message_id: String, text: Option<String> },
    Reaction { thread_key: i64, message_id: String, actor_id: i64, reaction: Option<String> },
    /// A poll, new or changed (answers added, votes).
    Poll(Poll),
    /// The chat became (or stopped being) a message request.
    Request { thread_key: i64, pending: bool },
    /// Someone (maybe us elsewhere) read the chat up to `watermark_ms`.
    Read { thread_key: i64, contact_id: i64, watermark_ms: i64 },
    Typing { thread_key: i64, sender_id: i64, typing: bool },
    /// The initial sync is done (connect returns right after).
    Synced,
    Disconnected(String),
}

/// Client settings.
#[derive(Clone, Debug)]
pub struct Config {
    pub user_agent: String,
    /// A UUID kept for this account (`x-dgw-deviceid`).
    pub device_id: String,
    pub locale: String,
    /// Messages kept in memory per chat.
    pub keep_messages: usize,
}

impl Config {
    pub fn new(device_id: impl Into<String>) -> Self {
        Config { user_agent: session::UA.into(), device_id: device_id.into(), locale: crate::client_id::meta_locale(), keep_messages: 200 }
    }
}

/// The databases synced by messenger.com at start: 1 is the mailbox (threads, messages,
/// participants), 2 contacts, 95 the encrypted chats' metadata; the others are settings and
/// small tables, synced so the server sees the same client.
const SYNC_DATABASES: &[i64] = &[1, 2, 16, 26, 95, 140, 141, 143, 145, 196, 198, 202];

/// The local tables (the subset kept).
#[derive(Default, Debug)]
pub struct State {
    pub threads: HashMap<i64, Thread>,
    pub contacts: HashMap<i64, Contact>,
    pub participants: HashMap<i64, Vec<Participant>>,
    pub messages: HashMap<i64, Vec<Message>>,
    /// Database → cursor to resume from.
    pub cursors: HashMap<i64, String>,
    /// Message ID → chat, for edits.
    message_threads: HashMap<String, i64>,
    /// Attachments whose message isn't known yet (out-of-order answers), by message ID.
    early_attachments: HashMap<String, Vec<Attachment>>,
    pub polls: HashMap<i64, Poll>,
}

/// A poll of a non-encrypted chat, as the procedures build it up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Poll {
    pub poll_id: i64,
    pub thread_key: i64,
    /// The message that made it ("… created a poll: …"), when known.
    pub message_id: Option<String>,
    pub created_ms: i64,
    /// The question, read from the making message (Lightspeed has no question field).
    pub question: Option<String>,
    /// (option ID, text), in the order shown.
    pub options: Vec<(i64, String)>,
    /// Voter → the answers they chose.
    pub votes: std::collections::BTreeMap<i64, std::collections::BTreeSet<i64>>,
    /// Option ID → its place (`addPollOption`'s sort key).
    pub sort_keys: HashMap<i64, i64>,
}

/// Attachments kept for messages not seen yet (beyond this, the oldest are dropped).
const EARLY_ATTACHMENTS: usize = 500;

fn add_attachment(list: &mut Vec<Attachment>, a: Attachment) {
    match list.iter_mut().find(|x| (!a.fbid.is_empty() && x.fbid == a.fbid) || (x.index == a.index && x.fbid.is_empty())) {
        Some(x) => *x = a,
        None => list.push(a),
    }
    list.sort_by_key(|x| x.index);
}

impl State {
    /// Applies a typed procedure; gives the events it makes.
    pub fn apply(&mut self, p: Proc, keep: usize) -> Vec<Event> {
        let mut ev = Vec::new();
        match p {
            Proc::Thread(t) => {
                let merged = match self.threads.get(&t.thread_key) {
                    // A partial update (e.g. an encrypted thread's metadata) keeps known fields.
                    Some(old) => Thread {
                        name: t.name.clone().or_else(|| old.name.clone()),
                        picture_url: t.picture_url.clone().or_else(|| old.picture_url.clone()),
                        snippet: t.snippet.clone().or_else(|| old.snippet.clone()),
                        sync_group: t.sync_group.or(old.sync_group),
                        ..t
                    },
                    None => t,
                };
                self.threads.insert(merged.thread_key, merged.clone());
                ev.push(Event::Thread(merged));
            }
            Proc::DeleteThread { thread_key } => {
                self.threads.remove(&thread_key);
                self.participants.remove(&thread_key);
                self.messages.remove(&thread_key);
                ev.push(Event::ThreadDeleted { thread_key });
            }
            Proc::ThreadName { thread_key, name } => {
                if let Some(t) = self.threads.get_mut(&thread_key) {
                    t.name = name;
                    ev.push(Event::Thread(t.clone()));
                }
            }
            Proc::ThreadSnippet { thread_key, snippet, sender } => {
                if let Some(t) = self.threads.get_mut(&thread_key) {
                    t.snippet = snippet;
                    t.snippet_sender = sender;
                    ev.push(Event::Thread(t.clone()));
                }
            }
            Proc::ThreadRead { thread_key, watermark_ms } => {
                if let Some(t) = self.threads.get_mut(&thread_key)
                    && watermark_ms > t.last_read_watermark_ms
                {
                    t.last_read_watermark_ms = watermark_ms;
                    ev.push(Event::Thread(t.clone()));
                }
            }
            Proc::Contact(c) => {
                // A complete row is never replaced by a partial one's empty fields.
                let merged = match self.contacts.get(&c.id) {
                    Some(old) if old.complete && !c.complete => Contact {
                        name: c.name.clone().or_else(|| old.name.clone()),
                        picture_url: c.picture_url.clone().or_else(|| old.picture_url.clone()),
                        ..old.clone()
                    },
                    Some(old) => Contact {
                        username: c.username.clone().or_else(|| old.username.clone()),
                        first_name: c.first_name.clone().or_else(|| old.first_name.clone()),
                        ..c
                    },
                    None => c,
                };
                if self.contacts.get(&merged.id) != Some(&merged) {
                    self.contacts.insert(merged.id, merged.clone());
                    ev.push(Event::Contact(merged));
                }
            }
            Proc::Participant(p) => {
                let list = self.participants.entry(p.thread_key).or_default();
                match list.iter_mut().find(|x| x.contact_id == p.contact_id) {
                    Some(x) => *x = p.clone(),
                    None => list.push(p.clone()),
                }
                ev.push(Event::Participant(p));
            }
            Proc::RemoveParticipant { thread_key, contact_id } => {
                if let Some(list) = self.participants.get_mut(&thread_key) {
                    list.retain(|x| x.contact_id != contact_id);
                }
                ev.push(Event::ParticipantRemoved { thread_key, contact_id });
            }
            Proc::ReadReceipt { thread_key, contact_id, watermark_ms } => {
                if let Some(x) = self.participants.get_mut(&thread_key).and_then(|l| l.iter_mut().find(|x| x.contact_id == contact_id)) {
                    x.read_watermark_ms = x.read_watermark_ms.max(watermark_ms);
                }
                ev.push(Event::Read { thread_key, contact_id, watermark_ms });
            }
            Proc::Message(mut m) => {
                self.message_threads.insert(m.message_id.clone(), m.thread_key);
                if let Some(early) = self.early_attachments.remove(&m.message_id) {
                    for a in early {
                        add_attachment(&mut m.attachments, a);
                    }
                }
                let list = self.messages.entry(m.thread_key).or_default();
                // Our own message comes back under its server ID with our otid.
                let at = list.iter().position(|x| {
                    x.message_id == m.message_id || (m.offline_threading_id.is_some() && x.offline_threading_id == m.offline_threading_id)
                });
                match at {
                    Some(i) => {
                        // An update of the row keeps the attachments already joined to it.
                        if m.attachments.is_empty() && list[i].message_id == m.message_id {
                            m.attachments = std::mem::take(&mut list[i].attachments);
                        }
                        list[i] = m.clone()
                    }
                    None => {
                        let i = list.partition_point(|x| x.timestamp_ms <= m.timestamp_ms);
                        list.insert(i, m.clone());
                        if list.len() > keep {
                            let extra = list.len() - keep;
                            list.drain(..extra);
                        }
                    }
                }
                ev.push(Event::Message(m));
            }
            Proc::DeleteMessage { thread_key, message_id } => {
                if let Some(list) = self.messages.get_mut(&thread_key) {
                    list.retain(|x| x.message_id != message_id);
                }
                ev.push(Event::MessageDeleted { thread_key, message_id });
            }
            Proc::EditMessage { message_id, text, edit_count } => {
                if let Some(t) = self.message_threads.get(&message_id)
                    && let Some(m) = self.messages.get_mut(t).and_then(|l| l.iter_mut().find(|x| x.message_id == message_id))
                {
                    m.text = text.clone();
                    m.edit_count = edit_count;
                }
                ev.push(Event::MessageEdited { message_id, text });
            }
            Proc::Reaction { thread_key, message_id, actor_id, reaction, .. } => {
                ev.push(Event::Reaction { thread_key, message_id, actor_id, reaction });
            }
            Proc::RemoveReaction { thread_key, message_id, actor_id } => {
                ev.push(Event::Reaction { thread_key, message_id, actor_id, reaction: None });
            }
            Proc::Attachment(a) => {
                // A poll's card (its ID is the poll's) carries the question.
                let poll = a.fbid.parse::<i64>().ok().filter(|id| self.polls.contains_key(id));
                let found = self
                    .message_threads
                    .get(&a.message_id)
                    .and_then(|t| self.messages.get_mut(t))
                    .and_then(|l| l.iter_mut().find(|x| x.message_id == a.message_id));
                match found {
                    Some(m) => {
                        add_attachment(&mut m.attachments, a);
                        ev.push(Event::Message(m.clone()));
                        if let Some(id) = poll {
                            ev.push(self.poll_event(id));
                        }
                    }
                    None => {
                        if self.early_attachments.len() >= EARLY_ATTACHMENTS
                            && let Some(k) = self.early_attachments.keys().next().cloned()
                        {
                            self.early_attachments.remove(&k);
                        }
                        add_attachment(self.early_attachments.entry(a.message_id.clone()).or_default(), a);
                    }
                }
            }
            Proc::Poll { poll_id, thread_key, message_id, timestamp_ms, event_type } => {
                let p = self.polls.entry(poll_id).or_insert_with(|| Poll { poll_id, thread_key, ..Default::default() });
                p.thread_key = thread_key;
                // The first message (event type 1) is the one that made it.
                if event_type == 1 || p.message_id.is_none() {
                    if message_id.is_some() {
                        p.message_id = message_id;
                    }
                    if p.created_ms == 0 || event_type == 1 {
                        p.created_ms = timestamp_ms;
                    }
                }
                ev.push(self.poll_event(poll_id));
            }
            Proc::PollOption { poll_id, option_id, text, sort_key, thread_key } => {
                let p = self.polls.entry(poll_id).or_insert_with(|| Poll { poll_id, thread_key: thread_key.unwrap_or(0), ..Default::default() });
                if p.thread_key == 0 {
                    p.thread_key = thread_key.unwrap_or(0);
                }
                p.sort_keys.insert(option_id, sort_key);
                match p.options.iter_mut().find(|o| o.0 == option_id) {
                    Some(o) => o.1 = text,
                    None => p.options.push((option_id, text)),
                }
                let keys = p.sort_keys.clone();
                p.options.sort_by_key(|o| (keys.get(&o.0).copied().unwrap_or(0), o.0));
                ev.push(self.poll_event(poll_id));
            }
            Proc::PollVote { poll_id, option_id, contact_id, add, thread_key, .. } => {
                let p = self.polls.entry(poll_id).or_insert_with(|| Poll { poll_id, thread_key: thread_key.unwrap_or(0), ..Default::default() });
                let mine = p.votes.entry(contact_id).or_default();
                if add {
                    mine.insert(option_id);
                } else {
                    mine.remove(&option_id);
                }
                ev.push(self.poll_event(poll_id));
            }
            Proc::ThreadImage { thread_key, url } => {
                if let Some(t) = self.threads.get_mut(&thread_key) {
                    t.picture_url = url;
                    ev.push(Event::Thread(t.clone()));
                }
            }
            Proc::MessageRequest { thread_key, pending } => ev.push(Event::Request { thread_key, pending }),
            Proc::Typing { thread_key, sender_id, typing } => ev.push(Event::Typing { thread_key, sender_id, typing }),
            Proc::SyncCursor { database, cursor } => {
                if let Some(c) = cursor {
                    self.cursors.insert(database, c);
                }
            }
            Proc::TaskDone { .. } => {}
        }
        ev
    }

    /// A poll as it stands, its question looked up in its card when not known yet.
    fn poll_event(&mut self, poll_id: i64) -> Event {
        let Some(p) = self.polls.get(&poll_id) else { return Event::Poll(Poll { poll_id, ..Default::default() }) };
        if p.question.is_none() {
            let key = poll_id.to_string();
            let q = self
                .messages
                .get(&p.thread_key)
                .into_iter()
                .flatten()
                .flat_map(|m| m.attachments.iter())
                .find(|a| a.fbid == key)
                .and_then(|a| a.list_description.clone().or_else(|| a.title.clone()));
            if q.is_some()
                && let Some(p) = self.polls.get_mut(&poll_id)
            {
                p.question = q;
            }
        }
        Event::Poll(self.polls[&poll_id].clone())
    }

    /// Applies a whole answer payload; gives its events and the names of procedures not used.
    pub fn apply_payload(&mut self, payload: &Json, keep: usize) -> (Vec<Event>, Vec<String>) {
        let calls = match ls::decode_payload(payload) {
            Ok(c) => c,
            Err(e) => {
                log::warn!("messenger: {e}");
                return (Vec::new(), Vec::new());
            }
        };
        let mut ev = Vec::new();
        let mut other = Vec::new();
        for c in &calls {
            match ls::typed(c) {
                Some(p) => ev.extend(self.apply(p, keep)),
                None => other.push(c.name.clone()),
            }
        }
        (ev, other)
    }
}

/// What a task's answer says went wrong (`issueNewError`, `handleFailedTask`,
/// `markOptimisticMessageFailed`, a refused block), if anything.
pub fn task_error(answer: &Json) -> Option<String> {
    let calls = ls::decode_payload(answer).ok()?;
    calls.iter().find_map(|c| match c.name.as_str() {
        // taskId 0, code 1, title 2, message 3.
        "issueNewError" => Some(c.string(3).or_else(|| c.string(2)).unwrap_or_else(|| "Messenger refused it".into())),
        // taskId 0, otid 1, message 2.
        "handleFailedTask" => Some(c.string(2).unwrap_or_else(|| "Messenger refused it".into())),
        // otid 0, message 1.
        "markOptimisticMessageFailed" => Some(c.string(1).unwrap_or_else(|| "Messenger didn't send it".into())),
        // contactId 0, action 1, success 2.
        "resetUserBlockStatus" if !c.bool(2) => Some("Messenger refused to change the block".into()),
        _ => None,
    })
}

/// The payload of task 46 (send): a text (send type 1), or uploaded files (3) with a caption.
fn send_payload(thread_key: i64, otid: &str, sync_group: i64, text: &str, reply_to: Option<&str>, attachment_fbids: &[i64]) -> Json {
    let mut p = json!({
        "thread_id": thread_key,
        "otid": otid,
        "source": 0,
        "send_type": if attachment_fbids.is_empty() { 1 } else { 3 },
        "sync_group": sync_group,
        "mark_thread_read": 1,
        "skip_url_preview_gen": 0,
        "text_has_links": 0,
        "multitab_env": 0,
    });
    if !text.is_empty() {
        p["text"] = json!(text);
    }
    if !attachment_fbids.is_empty() {
        p["attachment_fbids"] = json!(attachment_fbids);
    }
    if let Some(r) = reply_to.filter(|r| !r.is_empty()) {
        p["reply_metadata"] = json!({ "reply_source_id": r, "reply_source_type": 1, "reply_type": 0 });
    }
    p
}

/// Milliseconds since 1970.
fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// `send_attribution` of what is done from a chat's own page.
const FROM_THREAD: i64 = 65537;

type Callback = Arc<dyn Fn(Event) + Send + Sync>;

struct Inner {
    session: Session,
    config: Config,
    state: Mutex<State>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    next_stream: AtomicU16,
    next_request: AtomicI64,
    next_task: AtomicI64,
    /// Request ID → who waits for its answer (the answer's program).
    waiting: Mutex<HashMap<i64, oneshot::Sender<Json>>>,
    closed: AtomicBool,
    on_event: Callback,
}

/// A connected Messenger account (non-encrypted half).
#[derive(Clone)]
pub struct Messenger {
    inner: Arc<Inner>,
}

/// An ID like the web client's `epoch_id` / offline threading IDs: milliseconds << 22 | random.
pub fn new_epoch_id() -> i64 {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let mut r = [0u8; 4];
    let _ = getrandom::getrandom(&mut r);
    (ms << 22) | (u32::from_le_bytes(r) as i64 & 0x3f_ffff)
}

fn uuid4() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::getrandom(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

impl Messenger {
    /// Connects with messenger.com cookies (a Cookie header, or a JSON object of cookies).
    pub async fn connect(cookies: &str, config: Config, on_event: Arc<dyn Fn(Event) + Send + Sync>) -> R<Messenger> {
        let http = crate::chrome_net::client_for(&config.user_agent).timeout(Duration::from_secs(40)).build().map_err(|e| Error(e.to_string()))?;
        let session = session::fetch(&http, cookies, &config.user_agent).await?;
        log::info!("messenger: page read ({session:?})");
        Self::connect_with(session, config, on_event).await
    }

    /// Connects from a page already read.
    pub async fn connect_with(session: Session, config: Config, on_event: Callback) -> R<Messenger> {
        let mut state = State::default();
        let mut events = Vec::new();
        for p in &session.preloaded {
            let (ev, _) = state.apply_payload(p, config.keep_messages);
            events.extend(ev);
        }
        log::info!(
            "messenger: page gave {} threads, {} contacts, cursors for {:?}",
            state.threads.len(),
            state.contacts.len(),
            state.cursors.keys().collect::<Vec<_>>()
        );
        for e in events {
            on_event(e);
        }

        let device = if config.device_id.len() == 36 { config.device_id.clone() } else { uuid4() };
        let mut path = format!(
            "/ws/lightspeed?x-dgw-appid={}&x-dgw-appversion=0&x-dgw-authtype=1:0&x-dgw-version=5&x-dgw-uuid={}&x-dgw-tier=prod&x-dgw-loggingid={}",
            session::APP_ID,
            session.fbid,
            uuid4()
        );
        if let Some(h) = &session.region_hint {
            path.push_str(&format!("&x-dgw-regionhint={h}"));
        }
        path.push_str(&format!("&x-dgw-deviceid={device}"));
        let ws = dgw::connect("gateway.messenger.com", &path, "https://www.messenger.com", &session.cookies, &config.user_agent).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            session,
            config,
            state: Mutex::new(state),
            out: tx,
            next_stream: AtomicU16::new(0),
            next_request: AtomicI64::new(1),
            next_task: AtomicI64::new(1),
            waiting: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            on_event,
        });
        let io = inner.clone();
        tokio::spawn(async move {
            let reason = match io_loop(&io, ws, rx).await {
                Ok(()) => "closed".to_string(),
                Err(e) => e,
            };
            io.closed.store(true, Ordering::SeqCst);
            io.waiting.lock().unwrap().clear();
            log::info!("messenger: lightspeed {reason}");
            (io.on_event)(Event::Disconnected(reason));
        });
        let m = Messenger { inner };
        m.initial_sync().await;
        Ok(m)
    }

    async fn initial_sync(&self) {
        let mut answers = Vec::new();
        for &db in SYNC_DATABASES {
            let cursor = self.inner.state.lock().unwrap().cursors.get(&db).cloned();
            if let Ok(rx) = self.sync_request(db, cursor) {
                answers.push(rx);
            }
        }
        let all = futures_util::future::join_all(answers);
        if tokio::time::timeout(Duration::from_secs(20), all).await.is_err() {
            log::warn!("messenger: some sync requests got no answer in 20 s");
        }
        // People named in chats but not known yet: ask for them, as the web client does.
        let missing: Vec<i64> = {
            let s = self.inner.state.lock().unwrap();
            let mut ids: Vec<i64> = s.participants.values().flatten().map(|p| p.contact_id).filter(|id| !s.contacts.get(id).is_some_and(|c| c.name.is_some())).collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        if !missing.is_empty() {
            let _ = self.fetch_contacts(&missing).await;
        }
        (self.inner.on_event)(Event::Synced);
    }

    pub fn session(&self) -> &Session {
        &self.inner.session
    }

    pub fn is_connected(&self) -> bool {
        !self.inner.closed.load(Ordering::SeqCst)
    }

    /// Every chat known, most recent first.
    pub fn threads(&self) -> Vec<Thread> {
        let mut v: Vec<Thread> = self.inner.state.lock().unwrap().threads.values().cloned().collect();
        v.sort_by(|a, b| b.last_activity_ms.cmp(&a.last_activity_ms));
        v
    }

    pub fn thread(&self, thread_key: i64) -> Option<Thread> {
        self.inner.state.lock().unwrap().threads.get(&thread_key).cloned()
    }

    pub fn contacts(&self) -> Vec<Contact> {
        self.inner.state.lock().unwrap().contacts.values().cloned().collect()
    }

    pub fn contact(&self, id: i64) -> Option<Contact> {
        self.inner.state.lock().unwrap().contacts.get(&id).cloned()
    }

    pub fn participants(&self, thread_key: i64) -> Vec<Participant> {
        self.inner.state.lock().unwrap().participants.get(&thread_key).cloned().unwrap_or_default()
    }

    /// The messages kept of a non-encrypted chat, oldest first.
    pub fn messages(&self, thread_key: i64) -> Vec<Message> {
        self.inner.state.lock().unwrap().messages.get(&thread_key).cloned().unwrap_or_default()
    }

    /// A chat's display name: its own, else its members' names (without us).
    pub fn display_name(&self, thread_key: i64) -> Option<String> {
        let s = self.inner.state.lock().unwrap();
        if let Some(n) = s.threads.get(&thread_key).and_then(|t| t.name.clone()) {
            return Some(n);
        }
        let me = self.inner.session.fbid;
        let names: Vec<String> = s
            .participants
            .get(&thread_key)?
            .iter()
            .filter(|p| p.contact_id != me)
            .filter_map(|p| s.contacts.get(&p.contact_id).and_then(|c| c.name.clone()))
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    }

    /// Closes the connection.
    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        let _ = self.inner.out.send(Vec::new());
    }

    // -- requests -----------------------------------------------------------------------------

    /// Opens a stream and sends one request on it; gives the request ID.
    fn send_request(&self, kind: i64, payload: String, wait: bool) -> R<(i64, Option<oneshot::Receiver<Json>>)> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err("not connected".into());
        }
        let request_id = self.inner.next_request.fetch_add(1, Ordering::SeqCst);
        let rx = wait.then(|| {
            let (t, r) = oneshot::channel();
            self.inner.waiting.lock().unwrap().insert(request_id, t);
            r
        });
        let body = json!({ "app_id": session::APP_ID, "payload": payload, "request_id": request_id, "type": kind }).to_string();
        let stream = self.inner.next_stream.fetch_add(1, Ordering::SeqCst);
        let mut bytes = dgw::frame(dgw::T_OPEN, stream, b"{}");
        bytes.extend(dgw::data_json(stream, 0, &body));
        self.inner.out.send(bytes).map_err(|_| Error::from("not connected"))?;
        Ok((request_id, rx))
    }

    /// A sync request: resume a database from its cursor (type 2), or take it whole (type 1).
    fn sync_request(&self, database: i64, cursor: Option<String>) -> R<oneshot::Receiver<Json>> {
        let kind = if cursor.is_some() { 2 } else { 1 };
        let sync_params = if cursor.is_some() { Json::Null } else { json!(json!({ "locale": self.inner.config.locale }).to_string()) };
        let payload = json!({
            "database": database,
            "epoch_id": new_epoch_id(),
            "failure_count": null,
            "last_applied_cursor": cursor,
            "sync_params": sync_params,
            "version": self.inner.session.version,
        })
        .to_string();
        let (_, rx) = self.send_request(kind, payload, true)?;
        Ok(rx.expect("waited"))
    }

    /// Sends tasks (type 3) and waits for the answer (10 s at most); an error when the answer
    /// says a task failed.
    async fn tasks(&self, tasks: Vec<(&str, String, Json)>) -> R<()> {
        let answer = self.tasks_answer(tasks).await?;
        match task_error(&answer) {
            Some(e) => Err(Error(e)),
            None => Ok(()),
        }
    }

    /// Sends tasks (type 3); the answer's program (10 s at most).
    async fn tasks_answer(&self, tasks: Vec<(&str, String, Json)>) -> R<Json> {
        let list: Vec<Json> = tasks
            .into_iter()
            .map(|(label, queue, payload)| {
                json!({
                    "failure_count": null,
                    "label": label,
                    "payload": payload.to_string(),
                    "queue_name": queue,
                    "task_id": self.inner.next_task.fetch_add(1, Ordering::SeqCst),
                })
            })
            .collect();
        let payload = json!({ "epoch_id": new_epoch_id(), "tasks": list, "version_id": self.inner.session.version.to_string() }).to_string();
        let (_, rx) = self.send_request(3, payload, true)?;
        match tokio::time::timeout(Duration::from_secs(10), rx.expect("waited")).await {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(_)) => Err("disconnected before the answer".into()),
            Err(_) => Err("no answer in 10 s".into()),
        }
    }

    fn sync_group(&self, thread_key: i64) -> i64 {
        self.thread(thread_key).and_then(|t| t.sync_group).filter(|g| *g > 0).unwrap_or(1)
    }

    /// Asks for people's rows (`deleteThenInsertContact` comes back): task 207.
    pub async fn fetch_contacts(&self, ids: &[i64]) -> R<()> {
        for chunk in ids.chunks(20) {
            let tasks = chunk.iter().map(|id| ("207", "cpq_v2".to_string(), json!({ "contact_id": id }))).collect();
            self.tasks(tasks).await?;
        }
        Ok(())
    }

    /// Asks for more of the thread list (older than the oldest known): task 145.
    pub async fn fetch_more_threads(&self) -> R<()> {
        let (ts, key) = {
            let s = self.inner.state.lock().unwrap();
            s.threads.values().filter(|t| t.parent_thread_key.is_none()).map(|t| (t.last_activity_ms, t.thread_key)).min().unwrap_or((9_999_999_999_999, 0))
        };
        let cursor = self.inner.state.lock().unwrap().cursors.get(&1).cloned();
        let p = json!({
            "is_after": 0, "parent_thread_key": -1, "reference_thread_key": key, "reference_activity_timestamp": ts,
            "additional_pages_to_fetch": 0, "cursor": cursor, "messaging_tag": null, "sync_group": 1,
        });
        self.tasks(vec![("145", "trq".to_string(), p)]).await
    }

    /// Asks for older messages of a non-encrypted chat (task 228, queue `mrq.<thread>`), before
    /// the oldest one kept; they come back as `Event::Message`s.
    pub async fn fetch_messages(&self, thread_key: i64) -> R<()> {
        let (ts, mid) = {
            let s = self.inner.state.lock().unwrap();
            s.messages
                .get(&thread_key)
                .and_then(|l| l.first())
                .map(|m| (m.timestamp_ms, Json::from(m.message_id.clone())))
                .unwrap_or((s.threads.get(&thread_key).map(|t| t.last_activity_ms + 1).unwrap_or(9_999_999_999_999), Json::Null))
        };
        let group = self.sync_group(thread_key);
        let cursor = self.inner.state.lock().unwrap().cursors.get(&group).cloned();
        let p = json!({
            "thread_key": thread_key, "direction": 0, "reference_timestamp_ms": ts,
            "reference_message_id": mid, "sync_group": group, "cursor": cursor,
        });
        self.tasks(vec![("228", format!("mrq.{thread_key}"), p)]).await
    }

    /// Older messages of a non-encrypted chat before a given one (its time and message ID, as
    /// the app keeps them): the same task 228, anchored on the oldest message the app has
    /// rather than on the few this connection holds (which start again after each restart).
    pub async fn fetch_messages_before(&self, thread_key: i64, ts: i64, message_id: &str) -> R<()> {
        let group = self.sync_group(thread_key);
        let cursor = self.inner.state.lock().unwrap().cursors.get(&group).cloned();
        let mid = if message_id.is_empty() { Json::Null } else { Json::from(message_id.to_string()) };
        let p = json!({
            "thread_key": thread_key, "direction": 0, "reference_timestamp_ms": ts,
            "reference_message_id": mid, "sync_group": group, "cursor": cursor,
        });
        self.tasks(vec![("228", format!("mrq.{thread_key}"), p)]).await
    }

    /// Sends a text in a non-encrypted chat (task 46); gives the offline threading ID, which the
    /// echoed `Event::Message` carries.
    pub async fn send_text(&self, thread_key: i64, text: &str) -> R<String> {
        self.send(thread_key, text, None, &[]).await
    }

    /// A non-encrypted chat (the encrypted ones are the other half's).
    fn plain_thread(&self, thread_key: i64) -> R<Thread> {
        let t = self.thread(thread_key).ok_or("unknown chat")?;
        if t.is_e2ee() {
            return Err("an encrypted chat: its messages go through the encrypted half".into());
        }
        Ok(t)
    }

    /// Sends a message (task 46): a text, or files already uploaded ([`Self::upload`]) with
    /// an optional caption, maybe answering `reply_to` (a message ID); gives the otid.
    pub async fn send(&self, thread_key: i64, text: &str, reply_to: Option<&str>, attachment_fbids: &[i64]) -> R<String> {
        self.plain_thread(thread_key)?;
        if text.is_empty() && attachment_fbids.is_empty() {
            return Err("empty message".into());
        }
        let otid = new_epoch_id().to_string();
        let p = send_payload(thread_key, &otid, self.sync_group(thread_key), text, reply_to, attachment_fbids);
        self.tasks(vec![("46", thread_key.to_string(), p)]).await?;
        Ok(otid)
    }

    /// Uploads a file for a non-encrypted chat (with the page's tokens); gives its ID for
    /// [`Self::send`] or [`Self::set_thread_image`].
    pub async fn upload(&self, http: &wreq::Client, thread_key: i64, u: &upload::Upload<'_>) -> R<i64> {
        upload::upload(http, &self.inner.session, thread_key, u).await.map_err(Error)
    }

    /// Our reaction on a message (empty: removed): task 29, one reaction per person.
    pub async fn react(&self, thread_key: i64, message_id: &str, reaction: &str) -> R<()> {
        self.plain_thread(thread_key)?;
        let me = self.inner.session.fbid;
        let p = json!({
            "thread_key": thread_key,
            "timestamp_ms": now_ms(),
            "message_id": message_id,
            "actor_id": me,
            "reaction": reaction,
            "reaction_style": null,
            "sync_group": 1,
            "send_attribution": FROM_THREAD,
        });
        self.tasks(vec![("29", json!(["reaction", message_id]).to_string(), p)]).await
    }

    /// Unsends a message of ours for everyone (task 33); `deleteMessage` comes back.
    pub async fn unsend(&self, message_id: &str) -> R<()> {
        self.tasks(vec![("33", "unsend_message".into(), json!({ "message_id": message_id }))]).await
    }

    /// Removes a message from our own view only (task 155).
    pub async fn delete_for_me(&self, thread_key: i64, message_id: &str) -> R<()> {
        self.tasks(vec![("155", "155".into(), json!({ "thread_key": thread_key, "message_id": message_id }))]).await
    }

    /// Changes the text of a message of ours (task 742); `editMessage` comes back.
    pub async fn edit(&self, message_id: &str, text: &str) -> R<()> {
        if text.is_empty() {
            return Err("empty message".into());
        }
        self.tasks(vec![("742", "edit_message".into(), json!({ "message_id": message_id, "text": text }))]).await
    }

    /// Starts a poll in a chat (task 163); it comes back as a message and `Event::Poll`s.
    pub async fn create_poll(&self, thread_key: i64, question: &str, options: &[String]) -> R<()> {
        self.plain_thread(thread_key)?;
        if question.trim().is_empty() || options.len() < 2 {
            return Err("a poll needs a question and at least two answers".into());
        }
        let p = json!({ "question_text": question, "thread_key": thread_key, "options": options, "sync_group": 1 });
        self.tasks(vec![("163", "poll_creation".into(), p)]).await
    }

    /// Our answers to a poll (task 164): the options chosen; the others are taken back.
    pub async fn vote_poll(&self, thread_key: i64, poll_id: i64, selected: &[i64]) -> R<()> {
        let mut sel = selected.to_vec();
        sel.sort_unstable();
        sel.dedup();
        let p = json!({ "thread_key": thread_key, "poll_id": poll_id, "added_options": [], "selected_options": sel, "sync_group": 1 });
        self.tasks(vec![("164", "poll_update".into(), p)]).await
    }

    /// Asks for a poll in full (task 170): all its answers and everyone's votes come back as
    /// `Event::Poll`s. Lightspeed sends a poll's answers a few at a time (an answer only once
    /// someone chose it, for example), so a poll is asked for before voting and when shown.
    pub async fn fetch_poll(&self, thread_key: i64, poll_id: i64) -> R<()> {
        let p = json!({ "thread_key": thread_key, "poll_id": poll_id, "sync_group": 1, "is_cm_poll": 0 });
        self.tasks(vec![("170", "poll_point_query".into(), p)]).await
    }

    /// A poll known here.
    pub fn poll(&self, poll_id: i64) -> Option<Poll> {
        self.inner.state.lock().unwrap().polls.get(&poll_id).cloned()
    }

    /// The polls started by a message.
    pub fn polls_of_message(&self, message_id: &str) -> Vec<Poll> {
        self.inner.state.lock().unwrap().polls.values().filter(|p| p.message_id.as_deref() == Some(message_id)).cloned().collect()
    }

    /// Renames a group (task 32).
    pub async fn rename_thread(&self, thread_key: i64, name: &str) -> R<()> {
        let p = json!({ "thread_key": thread_key, "thread_name": name, "sync_group": 1 });
        self.tasks(vec![("32", thread_key.to_string(), p)]).await
    }

    /// Sets a group's picture to an uploaded image (task 37); `setThreadImageURL` comes back.
    pub async fn set_thread_image(&self, thread_key: i64, image_id: i64) -> R<()> {
        let p = json!({ "thread_key": thread_key, "image_id": image_id, "sync_group": 1 });
        self.tasks(vec![("37", "thread_image".into(), p)]).await
    }

    /// Adds people to a group (task 23).
    pub async fn add_participants(&self, thread_key: i64, contact_ids: &[i64]) -> R<()> {
        let p = json!({ "thread_key": thread_key, "contact_ids": contact_ids, "sync_group": 1 });
        self.tasks(vec![("23", thread_key.to_string(), p)]).await
    }

    /// Removes someone from a group, or us (leaving it): task 140.
    pub async fn remove_participant(&self, thread_key: i64, contact_id: i64) -> R<()> {
        self.tasks(vec![("140", "remove_participant_v2".into(), json!({ "thread_id": thread_key, "contact_id": contact_id }))]).await
    }

    /// Accepts a message request (task 66): the chat moves to the inbox.
    pub async fn accept_request(&self, thread_key: i64) -> R<()> {
        let p = json!({ "thread_key": thread_key, "sync_group": self.sync_group(thread_key), "ig_folder": null });
        self.tasks(vec![("66", "message_request".into(), p)]).await
    }

    /// Deletes a chat from the account (task 146, remove type 0); also how a message request
    /// is declined here.
    pub async fn delete_thread(&self, thread_key: i64) -> R<()> {
        let p = json!({ "thread_key": thread_key, "remove_type": 0, "sync_group": self.sync_group(thread_key) });
        self.tasks(vec![("146", thread_key.to_string(), p)]).await
    }

    /// Mutes a chat (task 144, as messenger.com sends it): `until_ms` 0 unmutes, -1 mutes for
    /// good, else when the mute ends.
    pub async fn mute_thread(&self, thread_key: i64, until_ms: i64) -> R<()> {
        let p = json!({ "thread_key": thread_key, "mailbox_type": 0, "mute_expire_time_ms": until_ms, "sync_group": self.sync_group(thread_key) });
        self.tasks(vec![("144", thread_key.to_string(), p)]).await
    }

    /// Archives a chat (task 146, remove type 1) or brings it back (task 242, queue
    /// `unarchive_thread`), as messenger.com does (captured 9 Dec. 2026).
    pub async fn archive_thread(&self, thread_key: i64, on: bool, known_group: Option<i64>) -> R<()> {
        // An archived chat leaves the list loaded here: its sync group as it was kept.
        let group = self.thread(thread_key).and_then(|t| t.sync_group).filter(|g| *g > 0).or(known_group).unwrap_or(1);
        if on {
            let p = json!({ "thread_key": thread_key, "remove_type": 1, "sync_group": group, "offline_threading_id": "" });
            self.tasks(vec![("146", thread_key.to_string(), p)]).await
        } else {
            let p = json!({ "thread_id": thread_key, "sync_group": group });
            self.tasks(vec![("242", "unarchive_thread".into(), p)]).await
        }
    }

    /// "Mark as unread" (task 49): the chat's read mark moved just before its last message.
    pub async fn mark_unread(&self, thread_key: i64) -> R<()> {
        let last = self.thread(thread_key).map(|t| t.last_activity_ms).unwrap_or(0);
        if last <= 0 {
            return Err("unknown chat".into());
        }
        let p = json!({ "thread_key": thread_key, "last_read_watermark_timestamp_ms": last - 1, "sync_group": self.sync_group(thread_key), "offline_threading_id": null });
        self.tasks(vec![("49", thread_key.to_string(), p)]).await
    }

    /// Blocks or unblocks someone on Messenger (task 334; action 1 blocks, 0 unblocks).
    pub async fn set_blocked(&self, contact_id: i64, block: bool) -> R<()> {
        let p = json!({ "blockee_id": contact_id, "request_id": uuid4(), "is_messenger_note_block": false, "user_block_action": i64::from(block) });
        self.tasks(vec![("334", "native_sync_block".into(), p)]).await
    }

    /// Marks a chat read up to `watermark_ms` (task 21).
    pub async fn mark_read(&self, thread_key: i64, watermark_ms: i64) -> R<()> {
        let p = json!({ "thread_id": thread_key, "last_read_watermark_ts": watermark_ms, "sync_group": self.sync_group(thread_key) });
        self.tasks(vec![("21", thread_key.to_string(), p)]).await?;
        let ev = self.inner.state.lock().unwrap().apply(Proc::ThreadRead { thread_key, watermark_ms }, self.inner.config.keep_messages);
        for e in ev {
            (self.inner.on_event)(e);
        }
        Ok(())
    }

    /// Typing on/off in a non-encrypted chat: a fire-and-forget task (type 4, label 3, queue
    /// `typing_<thread>`), as `LSSendTypingIndicator` issues it.
    pub async fn typing(&self, thread_key: i64, typing: bool) -> R<()> {
        let t = self.thread(thread_key).ok_or("unknown chat")?;
        let p = json!({
            "thread_key": thread_key,
            "is_group_thread": t.is_group(),
            "is_typing": typing,
            "attribution": 0,
            "sync_group": self.sync_group(thread_key),
            "thread_type": t.thread_type,
        });
        let task = json!({
            "failure_count": null, "label": "3", "payload": p.to_string(),
            "queue_name": format!("typing_{thread_key}"), "task_id": self.inner.next_task.fetch_add(1, Ordering::SeqCst),
        });
        let payload = json!({ "epoch_id": new_epoch_id(), "tasks": [task], "version_id": self.inner.session.version.to_string() }).to_string();
        self.send_request(4, payload, false)?;
        Ok(())
    }
}

/// How long a gateway socket may stay silent (its pongs included) before it counts as dead.
const SILENCE: Duration = Duration::from_secs(90);

/// Reads and writes the WebSocket until it closes.
async fn io_loop(inner: &Arc<Inner>, mut ws: dgw::Ws, mut rx: mpsc::UnboundedReceiver<Vec<u8>>) -> Result<(), String> {
    let mut ping = tokio::time::interval(Duration::from_secs(25));
    ping.tick().await;
    // Nothing received (not even a pong) for this long: the socket is dead. Checked on
    // each ping, since a read timeout restarted by every ping would never fire.
    let mut last_rx = tokio::time::Instant::now();
    let mut unknown_logged = 0usize;
    loop {
        tokio::select! {
            out = rx.recv() => {
                match out {
                    Some(b) if !b.is_empty() => ws.send(WsMessage::binary(b)).await.map_err(|e| e.to_string())?,
                    _ => {
                        let _ = ws.close().await;
                        return Ok(());
                    }
                }
            }
            _ = ping.tick() => {
                if inner.closed.load(Ordering::SeqCst) {
                    let _ = ws.close().await;
                    return Ok(());
                }
                if last_rx.elapsed() > SILENCE {
                    return Err("no answer from the gateway".into());
                }
                ws.send(WsMessage::binary(vec![dgw::T_PING])).await.map_err(|e| e.to_string())?;
            }
            msg = ws.next() => {
                last_rx = tokio::time::Instant::now();
                let Some(msg) = msg else { return Ok(()) };
                let msg = msg.map_err(|e| e.to_string())?;
                if msg.is_close() {
                    return Err(format!("closed by the gateway {:?}", msg.as_close()));
                }
                if !msg.is_binary() {
                    continue;
                }
                let buf: &[u8] = &msg.as_payload()[..];
                let mut replies = Vec::new();
                let mut answers = Vec::new();
                for f in dgw::frames(buf) {
                    match f.kind {
                        dgw::T_PING => replies.push(vec![dgw::T_PONG]),
                        dgw::T_DATA => {
                            let Some((seq, want_ack, body)) = f.data() else { continue };
                            if want_ack {
                                replies.push(dgw::ack(f.stream, seq));
                            }
                            match serde_json::from_slice::<Json>(body) {
                                Ok(v) => answers.push(v),
                                Err(_) => log::info!("messenger: data frame of {} bytes on stream {} is not JSON", body.len(), f.stream),
                            }
                        }
                        dgw::T_OPEN => {
                            let v: Json = serde_json::from_slice(f.body).unwrap_or(Json::Null);
                            if v["code"].as_i64() != Some(200) {
                                log::warn!("messenger: stream {} refused (code {})", f.stream, v["code"]);
                            }
                        }
                        // The gateway is about to close this connection: reconnect now rather
                        // than wait for the close.
                        dgw::T_DRAIN => return Err(format!("the gateway asked to reconnect (drain {:?})", f.body.first())),
                        dgw::T_DEAUTH => log::info!("messenger: deauth frame from the gateway"),
                        _ => {}
                    }
                }
                for r in replies {
                    ws.send(WsMessage::binary(r)).await.map_err(|e| e.to_string())?;
                }
                for v in answers {
                    let (events, other) = {
                        let mut s = inner.state.lock().unwrap();
                        s.apply_payload(&v["payload"], inner.config.keep_messages)
                    };
                    log::debug!("messenger: answer to request {:?}: {} events, {} other calls", v["request_id"].as_i64(), events.len(), other.len());
                    if unknown_logged < 40 && !other.is_empty() {
                        unknown_logged += 1;
                        let mut o = other;
                        o.sort();
                        o.dedup();
                        log::debug!("messenger: procedures not used: {o:?}");
                    }
                    for e in events {
                        (inner.on_event)(e);
                    }
                    if let Some(id) = v["request_id"].as_i64()
                        && let Some(t) = inner.waiting.lock().unwrap().remove(&id)
                    {
                        let _ = t.send(v["payload"].clone());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_merges() {
        let mut s = State::default();
        let t = Thread { thread_key: 5, thread_type: 15, name: Some("A".into()), last_activity_ms: 10, ..Default::default() };
        s.apply(Proc::Thread(t), 3);
        // An update without a name keeps the name.
        s.apply(Proc::Thread(Thread { thread_key: 5, thread_type: 15, last_activity_ms: 20, ..Default::default() }), 3);
        assert_eq!(s.threads[&5].name.as_deref(), Some("A"));
        assert_eq!(s.threads[&5].last_activity_ms, 20);

        let full = Contact { id: 9, name: Some("N".into()), username: Some("u".into()), complete: true, ..Default::default() };
        assert_eq!(s.apply(Proc::Contact(full), 3).len(), 1);
        let partial = Contact { id: 9, name: None, picture_url: Some("p".into()), ..Default::default() };
        s.apply(Proc::Contact(partial), 3);
        assert_eq!((s.contacts[&9].name.as_deref(), s.contacts[&9].username.as_deref(), s.contacts[&9].complete), (Some("N"), Some("u"), true));

        for i in 0..5 {
            let m = Message { thread_key: 1, message_id: format!("m{i}"), timestamp_ms: i, ..Default::default() };
            s.apply(Proc::Message(m), 3);
        }
        let ids: Vec<_> = s.messages[&1].iter().map(|m| m.message_id.as_str()).collect();
        assert_eq!(ids, ["m2", "m3", "m4"]);
        // Our own message, echoed under its server ID, replaces the one found by otid.
        s.apply(Proc::Message(Message { thread_key: 1, message_id: "local".into(), offline_threading_id: Some("o".into()), timestamp_ms: 9, ..Default::default() }), 3);
        s.apply(Proc::Message(Message { thread_key: 1, message_id: "mid.x".into(), offline_threading_id: Some("o".into()), timestamp_ms: 9, ..Default::default() }), 3);
        assert_eq!(s.messages[&1].last().unwrap().message_id, "mid.x");
        assert_eq!(s.messages[&1].len(), 3);
        s.apply(Proc::EditMessage { message_id: "mid.x".into(), text: Some("e".into()), edit_count: 1 }, 3);
        assert_eq!(s.messages[&1].last().unwrap().text.as_deref(), Some("e"));
    }

    #[test]
    fn attachments_join_their_message() {
        let mut s = State::default();
        let a = |i: i64, fbid: &str| Attachment { thread_key: 1, message_id: "m".into(), fbid: fbid.into(), index: i, kind: ls::kind::IMAGE, ..Default::default() };
        // Before its message: kept, then joined.
        assert!(s.apply(Proc::Attachment(a(1, "b")), 10).is_empty());
        s.apply(Proc::Message(Message { thread_key: 1, message_id: "m".into(), timestamp_ms: 1, ..Default::default() }), 10);
        let ev = s.apply(Proc::Attachment(a(0, "a")), 10);
        let Some(Event::Message(m)) = ev.first() else { panic!("{ev:?}") };
        assert_eq!(m.attachments.iter().map(|x| x.fbid.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        // The same attachment again replaces it; an update of the row keeps them.
        s.apply(Proc::Attachment(a(0, "a")), 10);
        s.apply(Proc::Message(Message { thread_key: 1, message_id: "m".into(), timestamp_ms: 1, text: Some("t".into()), ..Default::default() }), 10);
        assert_eq!(s.messages[&1][0].attachments.len(), 2);
    }

    #[test]
    fn polls_build_up() {
        let mut s = State::default();
        // Votes may come first.
        s.apply(Proc::PollVote { poll_id: 7, option_id: 12, contact_id: 5, timestamp_ms: 1, add: true, thread_key: Some(1) }, 10);
        s.apply(Proc::Message(Message { thread_key: 1, message_id: "mp".into(), timestamp_ms: 1, is_admin_message: true, ..Default::default() }), 10);
        s.apply(Proc::Poll { poll_id: 7, thread_key: 1, message_id: Some("mp".into()), timestamp_ms: 1, event_type: 1 }, 10);
        s.apply(Proc::PollOption { poll_id: 7, option_id: 12, text: "b".into(), sort_key: 2, thread_key: None }, 10);
        s.apply(Proc::PollOption { poll_id: 7, option_id: 11, text: "a".into(), sort_key: 1, thread_key: None }, 10);
        // A later vote's message doesn't move the poll.
        s.apply(Proc::Poll { poll_id: 7, thread_key: 1, message_id: Some("mv".into()), timestamp_ms: 2, event_type: 4 }, 10);
        // The card gives the question.
        let card = Attachment { thread_key: 1, message_id: "mp".into(), fbid: "7".into(), kind: ls::kind::XMA, list_description: Some("Q?".into()), ..Default::default() };
        let ev = s.apply(Proc::Attachment(card), 10);
        let Some(Event::Poll(p)) = ev.last() else { panic!("{ev:?}") };
        assert_eq!((p.message_id.as_deref(), p.question.as_deref()), (Some("mp"), Some("Q?")));
        assert_eq!(p.options, vec![(11, "a".to_string()), (12, "b".to_string())]);
        assert!(p.votes[&5].contains(&12));
        s.apply(Proc::PollVote { poll_id: 7, option_id: 12, contact_id: 5, timestamp_ms: 3, add: false, thread_key: Some(1) }, 10);
        assert!(s.polls[&7].votes[&5].is_empty());
    }

    #[test]
    fn task_payloads_and_errors() {
        let p = send_payload(5, "123", 1, "hi", Some("mid.$a"), &[]);
        assert_eq!((p["send_type"].as_i64(), p["text"].as_str(), p["otid"].as_str()), (Some(1), Some("hi"), Some("123")));
        assert_eq!(p["reply_metadata"]["reply_source_id"], "mid.$a");
        assert!(p.get("attachment_fbids").is_none());
        let p = send_payload(5, "123", 1, "", None, &[99]);
        assert_eq!((p["send_type"].as_i64(), p["attachment_fbids"][0].as_i64()), (Some(3), Some(99)));
        assert!(p.get("text").is_none() && p.get("reply_metadata").is_none());

        let answer = |steps: Json| Json::from(json!({ "name": null, "step": steps }).to_string());
        let ok = answer(json!([1, [5, "removeTask", [19, "1"]]]));
        assert_eq!(task_error(&ok), None);
        let bad = answer(json!([1, [5, "issueNewError", [19, "1"], [19, "1545012"], "Title", "Not allowed"]]));
        assert_eq!(task_error(&bad).as_deref(), Some("Not allowed"));
        let refused = answer(json!([1, [5, "resetUserBlockStatus", [19, "9"], [19, "1"], false]]));
        assert!(task_error(&refused).is_some());
        let blocked = answer(json!([1, [5, "resetUserBlockStatus", [19, "9"], [19, "1"], true]]));
        assert_eq!(task_error(&blocked), None);
    }

    #[test]
    fn epoch_ids_look_like_the_browsers() {
        let id = new_epoch_id();
        // 7531489183046228266 >> 22 is in Nov 2026, in ms.
        assert!((id >> 22) > 1_700_000_000_000);
        assert_eq!(uuid4().len(), 36);
    }
}
