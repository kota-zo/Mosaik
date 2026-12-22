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
//! - The connection is not re-opened by itself: after [`Event::Disconnected`], [`Messenger::resume`]
//!   opens a new socket for the same page and syncs on from the cursors reached (as the web
//!   client does: nothing between the two connections is lost, and the page isn't loaded
//!   again); connect again when the page is old or the resume fails.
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

pub use ls::{Attachment, Contact, Mention, Message, Participant, Proc, Thread};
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
    /// A message's text changed; `edit_count` is how many times it was edited (0: not said).
    MessageEdited { message_id: String, text: Option<String>, edit_count: i64 },
    Reaction { thread_key: i64, message_id: String, actor_id: i64, reaction: Option<String> },
    /// A poll, new or changed (answers added, votes).
    Poll(Poll),
    /// The chat became (or stopped being) a message request.
    Request { thread_key: i64, pending: bool },
    /// The chat was archived (or brought back to the inbox) on Messenger.
    Archived { thread_key: i64, archived: bool },
    /// Someone (maybe us elsewhere) read the chat up to `watermark_ms`.
    Read { thread_key: i64, contact_id: i64, watermark_ms: i64 },
    Typing { thread_key: i64, sender_id: i64, typing: bool },
    /// A page of a chat's messages was given (`has_more_before`: whether older ones exist), or
    /// a page asked for brought nothing new (None).
    MessageRange { thread_key: i64, min_timestamp_ms: i64, has_more_before: Option<bool> },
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
#[derive(Default, Debug, Clone)]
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
                        mute_until_ms: t.mute_until_ms.or(old.mute_until_ms),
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
                for m in self.messages.remove(&thread_key).unwrap_or_default() {
                    self.message_threads.remove(&m.message_id);
                }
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
                            for old in list.drain(..extra) {
                                self.message_threads.remove(&old.message_id);
                            }
                        }
                    }
                }
                ev.push(Event::Message(m));
            }
            Proc::DeleteMessage { thread_key, message_id } => {
                if let Some(list) = self.messages.get_mut(&thread_key) {
                    list.retain(|x| x.message_id != message_id);
                }
                self.message_threads.remove(&message_id);
                ev.push(Event::MessageDeleted { thread_key, message_id });
            }
            Proc::EditMessage { message_id, text, edit_count } => {
                if let Some(t) = self.message_threads.get(&message_id)
                    && let Some(m) = self.messages.get_mut(t).and_then(|l| l.iter_mut().find(|x| x.message_id == message_id))
                {
                    // The same edit again (a resync, another stream): already applied.
                    if edit_count > 0 && m.edit_count >= edit_count {
                        return ev;
                    }
                    m.text = text.clone();
                    m.edit_count = edit_count;
                }
                ev.push(Event::MessageEdited { message_id, text, edit_count });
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
            Proc::Archived { thread_key, archived } => {
                if let Some(t) = self.threads.get_mut(&thread_key) {
                    t.folder = Some(if archived { "archived" } else { "inbox" }.into());
                }
                ev.push(Event::Archived { thread_key, archived });
            }
            Proc::Typing { thread_key, sender_id, typing } => ev.push(Event::Typing { thread_key, sender_id, typing }),
            Proc::SyncCursor { database, cursor } => {
                if let Some(c) = cursor {
                    self.cursors.insert(database, c);
                }
            }
            Proc::TaskDone { .. } => {}
            Proc::MessageRange { thread_key, min_timestamp_ms, has_more_before } => ev.push(Event::MessageRange { thread_key, min_timestamp_ms, has_more_before }),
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

    /// Applies a mailbox snapshot taken mid-session (`Messenger::resnapshot_mailbox`): only what
    /// concerns the chats whose last activity moved on since we knew them (the others are
    /// already up to date here, and applying them again would replay old rows); rows of no
    /// chat (people) as they are. A chat whose activity didn't move but whose own row did (read,
    /// muted, renamed, archived elsewhere meanwhile) gets that row alone, none of its messages.
    /// The sync bookkeeping not at all (the cursor is the caller's).
    /// Gives the events and how many chats changed.
    pub fn apply_snapshot(&mut self, calls: &[ls::Call], keep: usize) -> (Vec<Event>, usize) {
        let changed: std::collections::HashSet<i64> = calls
            .iter()
            .filter(|c| c.name == "deleteThenInsertThread")
            .filter_map(|c| match ls::typed(c) {
                Some(Proc::Thread(t)) if self.threads.get(&t.thread_key).is_none_or(|old| t.last_activity_ms > old.last_activity_ms) => Some(t.thread_key),
                _ => None,
            })
            .collect();
        let mut ev = Vec::new();
        for c in calls {
            let Some(Proc::Thread(t)) = (if c.name == "deleteThenInsertThread" { ls::typed(c) } else { None }) else { continue };
            let moved = self.threads.get(&t.thread_key).is_some_and(|old| {
                t.last_activity_ms == old.last_activity_ms
                    && (t.last_read_watermark_ms > old.last_read_watermark_ms
                        || t.mute_until_ms != old.mute_until_ms
                        || (t.folder.is_some() && t.folder != old.folder)
                        || (t.name.is_some() && t.name != old.name))
            });
            if moved && !changed.contains(&t.thread_key) {
                ev.extend(self.apply(Proc::Thread(t), keep));
            }
        }
        if changed.is_empty() {
            return (ev, 0);
        }
        for c in calls {
            let Some(p) = ls::typed(c) else { continue };
            if matches!(p, Proc::SyncCursor { .. } | Proc::TaskDone { .. }) || p.thread_key().is_some_and(|k| !changed.contains(&k)) {
                continue;
            }
            ev.extend(self.apply(p, keep));
        }
        self.keep_rewritten(calls, &mut ev);
        (ev, changed.len())
    }

    /// Drops the deletions of chats the same answer writes again (delete then insert), gives
    /// messages of, or moves to an encrypted chat: only the others are chats deleted elsewhere.
    fn keep_rewritten(&self, calls: &[ls::Call], ev: &mut Vec<Event>) {
        if !ev.iter().any(|e| matches!(e, Event::ThreadDeleted { .. })) {
            return;
        }
        let active: std::collections::HashSet<i64> = calls
            .iter()
            .flat_map(|c| match c.name.as_str() {
                "updateOrInsertThread" | "deleteThenInsertThread" | "insertNewMessageRange" => [ls::typed(c).and_then(|p| p.thread_key()), None],
                "verifyThreadExists" => [c.i64(0), None],
                // The two keys of a chat that became encrypted.
                "verifyHybridThreadExists" | "updateThreadAuthorityAndMappingWithOTIDFromJID" => [c.i64(0), c.i64(1)],
                _ => [None, None],
            })
            .flatten()
            .collect();
        ev.retain(|e| !matches!(e, Event::ThreadDeleted { thread_key } if active.contains(thread_key) || self.threads.contains_key(thread_key)));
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
        self.keep_rewritten(&calls, &mut ev);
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

/// The payload of task 46 (send): a text (send type 1), or uploaded files (3) with a caption,
/// with the people it mentions (`mention_data`).
fn send_payload(thread_key: i64, otid: &str, sync_group: i64, text: &str, reply_to: Option<&str>, attachment_fbids: &[i64], mentions: &[Mention]) -> Json {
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
    if !mentions.is_empty() && !text.is_empty() {
        p["mention_data"] = ls::mention_data(mentions);
    }
    p
}

/// The GraphQL query that runs one Lightspeed request over HTTP (messenger.com's
/// `LSPlatformGraphQLLightspeedRequestQuery`).
const LS_QUERY: (&str, &str) = ("LSPlatformGraphQLLightspeedRequestQuery", "9697184873702141");

/// The variables of a mailbox snapshot (database 1, no cursor: taken whole, with the
/// mailbox's sync parameters), as a sync request of type 1 sent over GraphQL.
fn snapshot_variables(session: &Session, device_id: &str, request_id: i64, locale: &str) -> Json {
    let sync_params = session.mailbox_sync_params.clone().unwrap_or_else(|| json!({ "locale": locale }).to_string());
    let request = json!({ "database": 1, "epoch_id": 0, "sync_params": sync_params, "last_applied_cursor": null, "version": session.version });
    json!({ "deviceId": device_id, "includeChatVisibility": false, "requestId": request_id, "requestPayload": request.to_string(), "requestType": 1 })
}

/// The Lightspeed answer inside the GraphQL answer (`viewer.lightspeed_web_request.payload`).
fn snapshot_payload(answer: &Json) -> Result<Json, String> {
    let payload = answer.pointer("/data/viewer/lightspeed_web_request/payload").and_then(Json::as_str);
    match payload {
        Some(p) => serde_json::from_str(p).map_err(|e| format!("snapshot: {e}")),
        None => Err(format!("snapshot: no Lightspeed answer (error {})", answer["error"])),
    }
}

/// Rounds of a database's catch-up at most (each answer is a page of what changed).
const CATCH_UP_ROUNDS: usize = 20;
/// How long a sync answer is waited for.
const SYNC_ANSWER: Duration = Duration::from_secs(30);

/// The cursor to sync a database on from, when its answer (to a request sent from `sent`)
/// leaves more to take: only for the databases followed to their end, and only by cursor
/// (an answer that asks for the sync parameters again ends the catch-up).
fn next_sync_cursor(database: i64, sent: Option<&str>, answer: &Json) -> Option<String> {
    if !ls::CATCH_UP_DATABASES.contains(&database) {
        return None;
    }
    let calls = ls::decode_payload(answer).ok()?;
    let block = ls::sync_blocks(&calls).into_iter().find(|b| b.database == database)?;
    if block.send_sync_params {
        return None;
    }
    block.more_after(sent).map(str::to_string)
}

/// How long after a sequence bump the mailbox is taken again, at least, and how often at most
/// (several bumps in a row make one snapshot).
const RESNAPSHOT_DELAY: Duration = Duration::from_secs(3);
const RESNAPSHOT_MIN_INTERVAL: Duration = Duration::from_secs(30);
/// Resubscribing makes the socket send a bump of its own: ignored for this long.
const RESUBSCRIBE_ECHO: Duration = Duration::from_secs(5);

/// The mailbox snapshots of the "open write" experiment.
#[derive(Default)]
struct Resnapshot {
    pending: bool,
    last: Option<std::time::Instant>,
    /// The cursor the resubscribe's own bump starts from, until when.
    echo: Option<(String, std::time::Instant)>,
}

impl Resnapshot {
    /// When the next snapshot may be taken, or None when one is already on its way.
    fn schedule(&mut self, now: std::time::Instant) -> Option<Duration> {
        if self.pending {
            return None;
        }
        self.pending = true;
        let since = self.last.map(|l| now.saturating_duration_since(l)).unwrap_or(RESNAPSHOT_MIN_INTERVAL);
        Some(RESNAPSHOT_DELAY.max(RESNAPSHOT_MIN_INTERVAL.saturating_sub(since)))
    }

    /// Whether a bump is the echo of our own resubscribe (the echo is looked for once).
    fn is_echo(&mut self, current_cursor: Option<&str>, now: std::time::Instant) -> bool {
        match self.echo.take() {
            Some((cursor, until)) => current_cursor == Some(cursor.as_str()) && now < until,
            None => false,
        }
    }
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
    resnapshot: Mutex<Resnapshot>,
    /// Databases being synced again after a live sync reset.
    resyncing: Mutex<std::collections::HashSet<i64>>,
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
        Self::open(session, config, state, on_event, Resnapshot::default()).await
    }

    /// A new socket for the same page, resuming each database from the cursor this connection
    /// reached, as the web client does after a dropped connection: what came meanwhile is
    /// synced (nothing is lost between the two sockets), the chats, people and messages known
    /// stay, and messenger.com isn't loaded again.
    pub async fn resume(&self, on_event: Callback) -> R<Messenger> {
        let state = self.inner.state.lock().unwrap().clone();
        let resnapshot = Resnapshot { last: self.inner.resnapshot.lock().unwrap().last, ..Default::default() };
        let m = Self::open(self.inner.session.clone(), self.inner.config.clone(), state, on_event, resnapshot).await?;
        if m.inner.session.open_write {
            // The new messages of the gap may have been left out of the socket's pushes: the
            // mailbox is taken again once (no more often than usual).
            m.on_sequence_bump(None);
        }
        Ok(m)
    }

    /// Opens the gateway socket and syncs every database from the state's cursors.
    async fn open(session: Session, config: Config, state: State, on_event: Callback, resnapshot: Resnapshot) -> R<Messenger> {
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
            resnapshot: Mutex::new(resnapshot),
            resyncing: Mutex::new(Default::default()),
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
        let mut syncs = Vec::new();
        for &db in SYNC_DATABASES {
            let cursor = self.inner.state.lock().unwrap().cursors.get(&db).cloned();
            // Sent here, in the databases' order as before; the rest of each catch-up in a
            // task, which goes on if it outlasts the wait below.
            let Ok(first) = self.sync_request(db, cursor.clone()) else { continue };
            let me = self.clone();
            syncs.push(tokio::spawn(async move {
                if let Err(e) = me.follow_sync(db, cursor, first).await {
                    log::info!("messenger: database {db} not synced: {e}");
                }
            }));
        }
        let all = futures_util::future::join_all(syncs);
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

    /// Syncs a database from a cursor (None: whole, with the sync parameters) and, for the
    /// databases followed to their end, again from each answer's next cursor while it moves
    /// on, as the web client does. Without that, a connection that started behind (a page
    /// read a while ago, a resumed socket, a sync reset) stays behind: what came in between
    /// never shows.
    async fn sync_database(&self, database: i64, cursor: Option<String>) -> R<()> {
        let first = self.sync_request(database, cursor.clone())?;
        self.follow_sync(database, cursor, first).await
    }

    /// [`Self::sync_database`] once its first request (from `cursor`) was sent.
    async fn follow_sync(&self, database: i64, cursor: Option<String>, first: oneshot::Receiver<Json>) -> R<()> {
        let mut cursor = cursor;
        let mut rx = Some(first);
        for _ in 0..CATCH_UP_ROUNDS {
            let rx = match rx.take() {
                Some(r) => r,
                None => self.sync_request(database, cursor.clone())?,
            };
            let answer = match tokio::time::timeout(SYNC_ANSWER, rx).await {
                Ok(Ok(a)) => a,
                Ok(Err(_)) => return Err("disconnected before the answer".into()),
                Err(_) => return Err(format!("no answer in {} s", SYNC_ANSWER.as_secs()).into()),
            };
            match next_sync_cursor(database, cursor.as_deref(), &answer) {
                Some(next) => {
                    log::info!("messenger: database {database} has more, syncing on");
                    cursor = Some(next);
                }
                None => return Ok(()),
            }
        }
        log::warn!("messenger: database {database} still had more after {CATCH_UP_ROUNDS} rounds");
        Ok(())
    }

    /// The server reset a database's sync on the live socket: it is synced again from the
    /// cursor the reset gives (once at a time per database). Ignored, the database's pushes
    /// stopped until the next connection.
    fn on_sync_reset(&self, block: &ls::SyncBlock) {
        if !ls::CATCH_UP_DATABASES.contains(&block.database) || !self.inner.resyncing.lock().unwrap().insert(block.database) {
            return;
        }
        log::info!("messenger: sync reset of database {} on the socket, syncing it again", block.database);
        let cursor = if block.send_sync_params { None } else { block.next.clone().filter(|c| c != "dummy_cursor") };
        let (me, db) = (self.clone(), block.database);
        tokio::spawn(async move {
            if let Err(e) = me.sync_database(db, cursor).await {
                log::warn!("messenger: database {db} not synced again after a reset: {e}");
            }
            me.inner.resyncing.lock().unwrap().remove(&db);
        });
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

    /// A chat's sync group: its own when the thread row gave it, else 95 for the encrypted
    /// chats (whose Lightspeed rows live there: accepting or deleting one goes to 95) and 1
    /// for the others.
    fn sync_group(&self, thread_key: i64) -> i64 {
        let t = self.thread(thread_key);
        let default = if t.as_ref().is_some_and(Thread::is_e2ee) { 95 } else { 1 };
        t.and_then(|t| t.sync_group).filter(|g| *g > 0).unwrap_or(default)
    }

    /// The socket sent a mailbox transaction with only a sequence bump: with the "open write"
    /// experiment, a new message it doesn't carry. The mailbox is taken again a little later
    /// (once for several bumps), unless the bump is the echo of our own resubscribe.
    fn on_sequence_bump(&self, current_cursor: Option<&str>) {
        let now = std::time::Instant::now();
        let delay = {
            let mut r = self.inner.resnapshot.lock().unwrap();
            if r.is_echo(current_cursor, now) {
                log::debug!("messenger: mailbox bump from our resubscribe, ignored");
                return;
            }
            r.schedule(now)
        };
        let Some(delay) = delay else { return };
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            if let Err(e) = me.resnapshot_mailbox().await {
                log::info!("messenger: mailbox snapshot failed: {e}");
            }
        });
    }

    /// Takes the mailbox again over GraphQL and applies what changed, then resubscribes the
    /// socket from the snapshot's cursor: Meta stops pushing a database on the socket after a
    /// snapshot of it is taken over HTTP, until it is asked for again.
    async fn resnapshot_mailbox(&self) -> R<()> {
        {
            let mut r = self.inner.resnapshot.lock().unwrap();
            r.pending = false;
            r.last = Some(std::time::Instant::now());
        }
        if self.inner.closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let http = crate::chrome_net::client_for(&self.inner.config.user_agent).timeout(Duration::from_secs(40)).build().map_err(|e| Error(e.to_string()))?;
        let request_id = self.inner.next_request.fetch_add(1, Ordering::SeqCst);
        let vars = snapshot_variables(&self.inner.session, &self.inner.config.device_id, request_id, &self.inner.config.locale);
        let answer = backup::graphql(&http, &self.inner.session, LS_QUERY, &vars).await?;
        let calls = ls::decode_payload(&snapshot_payload(&answer)?).map_err(|e| Error(e.to_string()))?;
        let next = ls::first_blocks(&calls).into_iter().find(|b| b.0 == 1).and_then(|b| b.2).filter(|c| c != "dummy_cursor");
        let (events, changed, cursor) = {
            let mut s = self.inner.state.lock().unwrap();
            let (events, changed) = s.apply_snapshot(&calls, self.inner.config.keep_messages);
            if let Some(c) = &next {
                s.cursors.insert(1, c.clone());
            }
            (events, changed, s.cursors.get(&1).cloned())
        };
        log::info!("messenger: mailbox taken again, {changed} chats changed");
        for e in events {
            (self.inner.on_event)(e);
        }
        let cursor = cursor.ok_or("no cursor to resubscribe the mailbox from")?;
        if changed == 0 {
            self.inner.resnapshot.lock().unwrap().echo = Some((cursor.clone(), std::time::Instant::now() + RESUBSCRIBE_ECHO));
        }
        self.sync_request(1, Some(cursor))?;
        Ok(())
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
        self.send_mentioning(thread_key, text, reply_to, attachment_fbids, &[]).await
    }

    /// [`Self::send`] with the people the text mentions ("@Name" at UTF-16 offsets).
    pub async fn send_mentioning(&self, thread_key: i64, text: &str, reply_to: Option<&str>, attachment_fbids: &[i64], mentions: &[Mention]) -> R<String> {
        self.plain_thread(thread_key)?;
        if text.is_empty() && attachment_fbids.is_empty() {
            return Err("empty message".into());
        }
        let otid = new_epoch_id().to_string();
        let p = send_payload(thread_key, &otid, self.sync_group(thread_key), text, reply_to, attachment_fbids, mentions);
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
/// How often the socket is pinged.
const PING_EVERY: Duration = Duration::from_secs(25);
/// After the phone slept, how long the socket has to answer a ping.
const WAKE_PROBE: Duration = Duration::from_secs(15);

/// Whether the gateway socket is still alive. The runtime's clock stops while the phone
/// sleeps, so a socket that died meanwhile (its NAT mapping dropped, the server gone) would
/// need 90 s of the phone being awake to be found dead, and the phone wakes only for moments:
/// messages came late, or not until the app was reconnected by hand. A sleep is seen by the
/// wall clock between two pings; after one, the socket must answer within [`WAKE_PROBE`].
struct Liveness {
    last_rx: std::time::Instant,
    last_tick_wall_ms: i64,
    probe_until: Option<std::time::Instant>,
}

impl Liveness {
    fn new(now: std::time::Instant, wall_ms: i64) -> Self {
        Self { last_rx: now, last_tick_wall_ms: wall_ms, probe_until: None }
    }

    /// Something came from the gateway.
    fn received(&mut self, now: std::time::Instant) {
        self.last_rx = now;
        self.probe_until = None;
    }

    /// At a ping: an error when the socket counts as dead; else a ping goes out, and after a
    /// sleep its answer is awaited until [`Self::deadline`].
    fn tick(&mut self, now: std::time::Instant, wall_ms: i64) -> Result<(), String> {
        let slept = wall_ms - self.last_tick_wall_ms > 2 * PING_EVERY.as_millis() as i64;
        self.last_tick_wall_ms = wall_ms;
        if now.saturating_duration_since(self.last_rx) > SILENCE {
            return Err("no answer from the gateway".into());
        }
        if slept && self.probe_until.is_none() {
            self.probe_until = Some(now + WAKE_PROBE);
        }
        Ok(())
    }

    /// When the socket counts as dead if nothing comes before.
    fn deadline(&self) -> Option<std::time::Instant> {
        self.probe_until
    }
}

/// How long the rest of a cut frame is waited for (looked at on each ping).
const REST_WAIT: Duration = Duration::from_secs(10);

/// Reads and writes the WebSocket until it closes.
async fn io_loop(inner: &Arc<Inner>, mut ws: dgw::Ws, mut rx: mpsc::UnboundedReceiver<Vec<u8>>) -> Result<(), String> {
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    // Nothing received (not even a pong) for this long: the socket is dead. Checked on
    // each ping, since a read timeout restarted by every ping would never fire.
    let mut live = Liveness::new(std::time::Instant::now(), now_ms());
    let mut unknown_logged = 0usize;
    // The end of a message that stops inside a frame: read with the next one, never taken for
    // a whole frame. If the rest doesn't come, reconnecting resumes from the cursor.
    let mut rest: Vec<u8> = Vec::new();
    let mut rest_since = std::time::Instant::now();
    loop {
        let probe = live.deadline();
        tokio::select! {
            _ = async move {
                match probe {
                    Some(d) => tokio::time::sleep_until(tokio::time::Instant::from_std(d)).await,
                    None => std::future::pending().await,
                }
            } => return Err("no answer from the gateway after the phone slept".into()),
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
                live.tick(std::time::Instant::now(), now_ms())?;
                if !rest.is_empty() && rest_since.elapsed() >= REST_WAIT {
                    return Err("a frame came cut short".into());
                }
                ws.send(WsMessage::binary(vec![dgw::T_PING])).await.map_err(|e| e.to_string())?;
            }
            msg = ws.next() => {
                live.received(std::time::Instant::now());
                let Some(msg) = msg else { return Ok(()) };
                let msg = msg.map_err(|e| e.to_string())?;
                if msg.is_close() {
                    return Err(format!("closed by the gateway {:?}", msg.as_close()));
                }
                if !msg.is_binary() {
                    continue;
                }
                rest.extend_from_slice(&msg.as_payload()[..]);
                let buf = std::mem::take(&mut rest);
                let mut replies = Vec::new();
                let mut answers = Vec::new();
                let (frames, whole) = dgw::complete_frames(&buf);
                if whole < buf.len() {
                    log::info!("messenger: {} bytes of a frame wait for the rest", buf.len() - whole);
                    rest = buf[whole..].to_vec();
                    rest_since = std::time::Instant::now();
                }
                for f in frames {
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
                    // "Open write": a mailbox push with only a sequence bump means a message
                    // the socket left out (an answer to our own request is never one).
                    let waited = v["request_id"].as_i64().is_some_and(|id| inner.waiting.lock().unwrap().contains_key(&id));
                    if !waited && let Ok(calls) = ls::decode_payload(&v["payload"]) {
                        let me = Messenger { inner: inner.clone() };
                        if inner.session.open_write && let Some(current) = ls::sequence_bump(&calls) {
                            me.on_sequence_bump(current.as_deref());
                        }
                        // The cursor the reset gives is stored by the payload's own apply
                        // below; the resync starts from it.
                        for b in ls::sync_blocks(&calls).iter().filter(|b| b.is_reset()) {
                            me.on_sync_reset(b);
                        }
                    }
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
        let p = send_payload(5, "123", 1, "hi", Some("mid.$a"), &[], &[]);
        assert_eq!((p["send_type"].as_i64(), p["text"].as_str(), p["otid"].as_str()), (Some(1), Some("hi"), Some("123")));
        assert_eq!(p["reply_metadata"]["reply_source_id"], "mid.$a");
        assert!(p.get("attachment_fbids").is_none());
        let p = send_payload(5, "123", 1, "", None, &[99], &[Mention { id: 1, offset: 0, length: 2, kind: "p".into() }]);
        assert_eq!((p["send_type"].as_i64(), p["attachment_fbids"][0].as_i64()), (Some(3), Some(99)));
        assert!(p.get("text").is_none() && p.get("reply_metadata").is_none());
        // Mentions go with a text only.
        assert!(p.get("mention_data").is_none());
        let p = send_payload(5, "123", 1, "@Ann hi", None, &[], &[Mention { id: 7, offset: 0, length: 4, kind: "p".into() }]);
        assert_eq!(p["mention_data"]["mention_ids"], "7");
        assert_eq!(p["mention_data"]["mention_lengths"], "4");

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
    fn repeated_edits_are_applied_once() {
        let mut s = State::default();
        s.apply(Proc::Message(Message { thread_key: 1, message_id: "m".into(), text: Some("a".into()), ..Default::default() }), 10);
        let edit = |n: i64, t: &str| Proc::EditMessage { message_id: "m".into(), text: Some(t.into()), edit_count: n };
        assert_eq!(s.apply(edit(1, "b"), 10), vec![Event::MessageEdited { message_id: "m".into(), text: Some("b".into()), edit_count: 1 }]);
        assert!(s.apply(edit(1, "b"), 10).is_empty());
        assert_eq!(s.apply(edit(2, "c"), 10).len(), 1);
        // An edit of a message not kept here still goes out (the app has it).
        assert_eq!(s.apply(Proc::EditMessage { message_id: "x".into(), text: None, edit_count: 1 }, 10).len(), 1);
    }

    #[test]
    fn only_chats_not_written_again_are_deleted() {
        let deleted = |others: Vec<Json>| {
            let mut s = State::default();
            for key in [5, 6] {
                s.apply(Proc::Thread(Thread { thread_key: key, thread_type: 1, ..Default::default() }), 10);
            }
            let mut step = vec![json!(1), json!([5, "deleteThread", [19, "5"], false])];
            step.extend(others);
            let (ev, _) = s.apply_payload(&json!({ "name": null, "step": step }), 10);
            assert!(s.threads.contains_key(&6));
            ev.contains(&Event::ThreadDeleted { thread_key: 5 })
        };
        assert!(deleted(vec![]), "deleted on another device");
        // Another chat's row says nothing of this one.
        assert!(deleted(vec![json!([5, "verifyThreadExists", [19, "6"], [19, "1"]])]));
        // Written again, before or after, or its messages given.
        assert!(!deleted(vec![json!([5, "deleteThenInsertThread", [19, "9"], [19, "0"], "s", [9], [9], [9], [9], [19, "5"], [9], [19, "1"]])]));
        assert!(!deleted(vec![json!([5, "verifyThreadExists", [19, "5"], [19, "1"]])]));
        assert!(!deleted(vec![json!([5, "insertNewMessageRange", [19, "5"]])]));
        // Now an encrypted chat: its history stays.
        assert!(!deleted(vec![json!([5, "updateThreadAuthorityAndMappingWithOTIDFromJID", [19, "77"], [19, "5"]])]));
    }

    #[test]
    fn snapshots_apply_only_what_moved_on() {
        let thread = |key: i64, last: i64| {
            json!([5, "deleteThenInsertThread", [19, last.to_string()], [19, "0"], "snippet", [9], [9], [9], [9], [19, key.to_string()], [9], [19, "1"]])
        };
        let message = |key: i64, id: &str| {
            let mut a: Vec<Json> = vec![json!([9]); 12];
            a[0] = json!("hello");
            a[3] = json!([19, key.to_string()]);
            a[8] = json!(id);
            let mut call = vec![json!(5), json!("insertMessage")];
            call.extend(a);
            Json::Array(call)
        };
        let step = |items: Vec<Json>| {
            let mut v = vec![json!(1), json!([5, "executeFirstBlockForSyncTransactionV4", [19, "1"], [19, "0"], "OLD", "NEW"])];
            v.extend(items);
            json!({ "name": null, "step": Json::Array(v) })
        };
        let mut s = State::default();
        s.apply_payload(&step(vec![thread(10, 1000), thread(20, 2000)]), 10);
        // Thread 20 moved on (and a new thread 30 came); 10 didn't.
        let snap = step(vec![thread(10, 1000), thread(20, 2500), thread(30, 100), message(10, "old"), message(20, "new"), json!([5, "verifyContactRowExists", [19, "77"], [9], [9], "Ann"])]);
        let calls = ls::decode_payload(&snap).unwrap();
        let (events, changed) = s.apply_snapshot(&calls, 10);
        assert_eq!(changed, 2);
        let ids: Vec<String> = events.iter().filter_map(|e| if let Event::Message(m) = e { Some(m.message_id.clone()) } else { None }).collect();
        assert_eq!(ids, ["new"]);
        assert!(events.iter().any(|e| matches!(e, Event::Contact(c) if c.id == 77)));
        assert_eq!(s.threads[&20].last_activity_ms, 2500);
        // The cursor is the caller's to set, after the resubscribe is ready.
        assert_eq!(s.cursors.get(&1).map(String::as_str), Some("NEW"));
        // Nothing moved on: nothing applied.
        let (events, changed) = s.apply_snapshot(&calls, 10);
        assert_eq!((events.len(), changed), (0, 0));
    }

    #[test]
    fn snapshot_request_and_answer() {
        let mut session = session::parse_page(r#"["DTSGInitialData",[],{"token":"t"},1]"#, "c_user=4; xs=1".into(), session::UA.into()).unwrap();
        let v = snapshot_variables(&session, "dev-1", 7, "fr_FR");
        assert_eq!((v["deviceId"].as_str(), v["requestId"].as_i64(), v["requestType"].as_i64()), (Some("dev-1"), Some(7), Some(1)));
        let inner: Json = serde_json::from_str(v["requestPayload"].as_str().unwrap()).unwrap();
        assert_eq!((inner["database"].as_i64(), inner["last_applied_cursor"].is_null()), (Some(1), true));
        assert_eq!(inner["sync_params"], r#"{"locale":"fr_FR"}"#);
        session.mailbox_sync_params = Some(r#"{"locale":"de_DE"}"#.into());
        let inner: Json = serde_json::from_str(snapshot_variables(&session, "d", 1, "fr_FR")["requestPayload"].as_str().unwrap()).unwrap();
        assert_eq!(inner["sync_params"], r#"{"locale":"de_DE"}"#);
        let answer = json!({ "data": { "viewer": { "lightspeed_web_request": { "payload": "{\"name\":null,\"step\":[1]}", "dependencies": [] } } } });
        assert_eq!(snapshot_payload(&answer).unwrap()["step"], json!([1]));
        assert!(snapshot_payload(&json!({ "error": 1357004 })).is_err());
    }

    /// A sync answer whose first block is for `db`, from `current` to `next`, with a status.
    fn sync_answer(db: i64, current: Option<&str>, next: &str, status: i64, send_params: bool) -> Json {
        let cur = current.map(Json::from).unwrap_or(json!([9]));
        let step = json!([1, [4, 0, 1, [5, "executeFirstBlockForSyncTransactionV4", [19, db.to_string()], [19, "0"], cur, next, [19, "53"], [19, status.to_string()], send_params, [19, "0"], false, [19, "1"], [9]]],
            [1, [5, "executeFinallyBlockForSyncTransaction", true, [19, db.to_string()], [19, "0"]]]]);
        Json::from(json!({ "name": null, "step": step }).to_string())
    }

    #[test]
    fn sync_catches_up_to_the_end() {
        // The mailbox answer moved on: asked again from its next cursor.
        assert_eq!(next_sync_cursor(1, Some("A"), &sync_answer(1, Some("A"), "B", 2, false)).as_deref(), Some("B"));
        assert_eq!(next_sync_cursor(95, None, &sync_answer(95, None, "E1", 2, false)).as_deref(), Some("E1"));
        // Caught up: the next cursor is the current one, the one sent, or none.
        assert_eq!(next_sync_cursor(1, Some("B"), &sync_answer(1, Some("B"), "B", 2, false)), None);
        assert_eq!(next_sync_cursor(1, Some("B"), &sync_answer(1, Some("A"), "B", 2, false)), None);
        assert_eq!(next_sync_cursor(1, Some("B"), &sync_answer(1, Some("B"), "dummy_cursor", 2, false)), None);
        // Settings databases are taken once, and an answer asking for the sync parameters
        // again ends the catch-up (no loop of whole syncs).
        assert_eq!(next_sync_cursor(16, Some("A"), &sync_answer(16, Some("A"), "B", 2, false)), None);
        assert_eq!(next_sync_cursor(2, Some("A"), &sync_answer(2, Some("A"), "B", 2, true)), None);
        // Another database's block, or no block: nothing to follow.
        assert_eq!(next_sync_cursor(1, Some("A"), &sync_answer(95, Some("A"), "B", 2, false)), None);
        assert_eq!(next_sync_cursor(1, Some("A"), &Json::from(r#"{"name":null,"step":[1]}"#)), None);
    }

    #[test]
    fn live_sync_resets_are_seen_and_store_their_cursor() {
        let answer = sync_answer(1, Some("OLD"), "NEW", ls::SYNC_STATUS_RESYNC, false);
        let calls = ls::decode_payload(&answer).unwrap();
        let blocks = ls::sync_blocks(&calls);
        assert_eq!(blocks.len(), 1);
        assert!(blocks[0].is_reset());
        assert_eq!(blocks[0].next.as_deref(), Some("NEW"));
        // An ordinary push is no reset.
        assert!(!ls::sync_blocks(&ls::decode_payload(&sync_answer(1, Some("A"), "B", 2, false)).unwrap())[0].is_reset());
        // The push's own apply keeps the cursor the resync starts from.
        let mut s = State::default();
        s.apply_payload(&answer, 10);
        assert_eq!(s.cursors.get(&1).map(String::as_str), Some("NEW"));
    }

    #[test]
    fn a_resumed_state_keeps_the_cursors_reached() {
        let mut s = State::default();
        s.apply_payload(&sync_answer(1, Some("A"), "B", 2, false), 10);
        s.apply_payload(&sync_answer(95, None, "E", 2, false), 10);
        let resumed = s.clone();
        assert_eq!(resumed.cursors.get(&1).map(String::as_str), Some("B"));
        assert_eq!(resumed.cursors.get(&95).map(String::as_str), Some("E"));
    }

    #[test]
    fn a_dead_socket_is_found_soon_after_the_phone_slept() {
        let t0 = std::time::Instant::now();
        let w0 = 1_000_000;
        let mut l = Liveness::new(t0, w0);
        // Awake, pongs coming: alive, no probe.
        let t1 = t0 + PING_EVERY;
        l.received(t1);
        assert!(l.tick(t1, w0 + 25_000).is_ok());
        assert_eq!(l.deadline(), None);
        // The phone slept 10 minutes: the runtime's clock barely moved, the wall clock did.
        // The ping that follows must be answered within the probe time.
        let t2 = t1 + PING_EVERY;
        assert!(l.tick(t2, w0 + 25_000 + 600_000).is_ok());
        assert_eq!(l.deadline(), Some(t2 + WAKE_PROBE));
        // An answer came: alive again.
        l.received(t2 + Duration::from_secs(1));
        assert_eq!(l.deadline(), None);
        // Silent for longer than SILENCE while awake: dead, as before.
        let mut l = Liveness::new(t0, w0);
        assert!(l.tick(t0 + SILENCE + Duration::from_secs(1), w0 + 30_000).is_err());
    }

    #[test]
    fn bumps_are_grouped_and_echoes_ignored() {
        let t0 = std::time::Instant::now();
        let mut r = Resnapshot::default();
        assert_eq!(r.schedule(t0), Some(RESNAPSHOT_DELAY));
        // Already on its way: one snapshot for several bumps.
        assert_eq!(r.schedule(t0), None);
        r.pending = false;
        r.last = Some(t0);
        // Right after a snapshot: not before the minimum interval.
        assert_eq!(r.schedule(t0 + Duration::from_secs(10)), Some(Duration::from_secs(20)));
        r.echo = Some(("C".into(), t0 + RESUBSCRIBE_ECHO));
        assert!(!r.is_echo(Some("D"), t0));
        // Looked for once.
        assert!(r.echo.is_none());
        r.echo = Some(("C".into(), t0 + RESUBSCRIBE_ECHO));
        assert!(r.is_echo(Some("C"), t0));
        r.echo = Some(("C".into(), t0 + RESUBSCRIBE_ECHO));
        assert!(!r.is_echo(Some("C"), t0 + Duration::from_secs(6)));
    }

    #[test]
    fn epoch_ids_look_like_the_browsers() {
        let id = new_epoch_id();
        // 7531489183046228266 >> 22 is in Nov 2026, in ms.
        assert!((id >> 22) > 1_700_000_000_000);
        assert_eq!(uuid4().len(), 36);
    }
}
